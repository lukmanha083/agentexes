//! The link to the cloud (contract C6 §2, §3; docs/edge/device-link.md):
//! what containers publish waits in RAM, goes to the gateway in signed
//! requests over HTTPS, and is dropped when a signed answer says that it is
//! stored. The answers bring the time of day. The rules are those of the
//! crate `edge-link`; here are the key, the flash, the clock and the
//! network they need.

use core::ffi::CStr;
use std::sync::Mutex;
use std::time::Duration;

use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use edge_core::Errno;
use edge_link::{Answer, Link, Marks, Pace, Sent, Status};
use embedded_svc::http::client::Client;
use embedded_svc::io::Write;
use esp_idf_svc::hal::delay::FreeRtos;
use esp_idf_svc::http::client::{Configuration, EspHttpConnection};
use esp_idf_svc::nvs::{EspDefaultNvsPartition, EspNvs, NvsDefault};
use esp_idf_svc::sys;
use esp_idf_svc::tls::X509;

use crate::{container, host, lock};

/// Where the gateway is and who it and the device are, from
/// `dev.local.toml`, until the provisioning of C5 §2.
pub struct Gateway {
    /// The address of a sync, `https://…/v1/link`.
    pub url: &'static str,
    /// The server's public key.
    pub key: [u8; 32],
    pub device: [u8; 16],
    /// The certificate to trust, or none for the public ones.
    pub certificate: Option<&'static CStr>,
}

/// NVS namespace, and in it the seed of the device's key and the marks.
const NVS_NAMESPACE: &str = "edge-link";
const NVS_KEY: &str = "key";
const NVS_CTR: &str = "ctr";
const NVS_SEQ: &str = "seq";

/// TLS and the signatures take some 10 KB of it (measured).
const STACK: usize = 13 * 1024;
/// Not the core of the containers: there a signature took turns of 10 ms
/// with them, and a `publish` waited for one (measured).
const CORE: i32 = 0;
/// A sync is not begun with less free heap: TLS and a request take 22 KB,
/// and 30 are to stay (docs/edge/device-link.md §6).
pub const SYNC_HEAP: u32 = 52 * 1024;
const INTERVAL_MS: u64 = 5 * 60 * 1000;
const TIMEOUT: Duration = Duration::from_secs(15);
/// The largest answer that is read: without a twin it has some 200 bytes.
const MAX_ANSWER: usize = 4 * 1024;
/// Bytes the heap must have for a message beside its own.
const MESSAGE_RECORD: usize = 256;

/// None without a gateway.
static LINK: Mutex<Option<Link>> = Mutex::new(None);
/// The time of day at which the device started, once a gateway said the
/// time, in Unix milliseconds.
static STARTED: Mutex<Option<i64>> = Mutex::new(None);

fn uptime_ms() -> u64 {
    host::now() / 1000
}

/// The time of day in Unix milliseconds, once it is known.
pub fn wall_ms() -> Option<i64> {
    lock(&STARTED).map(|started| started + uptime_ms() as i64)
}

/// Queues a message of a container whose topic is granted.
pub fn publish(topic: &str, payload: &[u8]) -> Result<(), Errno> {
    let mut link = lock(&LINK);
    let link = link.as_mut().ok_or(Errno::NotSupported)?;
    if (container::budget() as usize) < topic.len() + payload.len() + MESSAGE_RECORD {
        return Err(Errno::Busy);
    }
    link.publish(topic, payload)
}

/// The device's key: made at the first start, and never given out.
fn key(nvs: &EspNvs<NvsDefault>) -> Result<SigningKey, sys::EspError> {
    let mut seed = [0u8; 32];
    if nvs
        .get_blob(NVS_KEY, &mut seed)?
        .is_none_or(|seed| seed.len() != 32)
    {
        // SAFETY: fills the 32 bytes. The numbers are random because the
        // radio is on, which `start` asks for.
        unsafe { sys::esp_fill_random(seed.as_mut_ptr().cast(), seed.len()) };
        nvs.set_blob(NVS_KEY, &seed)?;
        log::info!("[link] made the key of this device");
    }
    Ok(SigningKey::from_bytes(&seed))
}

/// Starts the link, with Wi-Fi started before. Gives the public key of the
/// device, which the gateway has to be told.
pub fn start(gateway: Gateway, nvs: EspDefaultNvsPartition) -> Result<[u8; 32], sys::EspError> {
    let nvs = EspNvs::new(nvs, NVS_NAMESPACE, true)?;
    let key = key(&nvs)?;
    let public = key.verifying_key().to_bytes();
    let marks = Marks {
        ctr: nvs.get_u64(NVS_CTR)?.unwrap_or(0),
        seq: nvs.get_u64(NVS_SEQ)?.unwrap_or(0),
    };
    *lock(&LINK) = Some(Link::new(gateway.device, marks));
    if container::spawn_detached(STACK, CORE, move || run(&gateway, &key, &nvs)).is_err() {
        // Nothing would send what is queued.
        *lock(&LINK) = None;
        return Err(sys::EspError::from_infallible::<{ sys::ESP_ERR_NO_MEM }>());
    }
    log::info!("[link] public key {}", edge_proto::hex(&public));
    Ok(public)
}

fn run(gateway: &Gateway, key: &SigningKey, nvs: &EspNvs<NvsDefault>) {
    let mut pace = Pace::new(INTERVAL_MS);
    let mut short = false;
    loop {
        FreeRtos::delay_ms(500);
        let half_full = lock(&LINK).as_ref().is_some_and(Link::is_half_full);
        if !pace.is_due(uptime_ms(), half_full) {
            continue;
        }
        // As when the containers start, at boot.
        let free = container::free_heap();
        if free < SYNC_HEAP {
            if !short {
                log::warn!("[link] a sync waits for memory: {free} B are free");
            }
            short = true;
            continue;
        }
        short = false;
        let from = uptime_ms();
        // SAFETY: follows the least free heap from here.
        unsafe { sys::heap_caps_monitor_local_minimum_free_size_start() };
        let outcome = sync(gateway, key, nvs);
        // SAFETY: a query, and the end of what was begun above.
        let least = unsafe {
            let least = sys::esp_get_minimum_free_heap_size();
            sys::heap_caps_monitor_local_minimum_free_size_stop();
            least
        };
        let now = uptime_ms();
        pace.done(now, outcome.is_ok());
        // SAFETY: a query; a null handle is the calling task.
        let stack = unsafe { sys::uxTaskGetStackHighWaterMark(core::ptr::null_mut()) };
        let ms = now - from;
        match outcome {
            Ok((stored, waiting)) => log::info!(
                "[link] {stored} messages stored, {waiting} wait | {ms} ms | least free heap {least} B | stack never used {stack} B"
            ),
            Err(why) => log::warn!("[link] no sync: {why} | {ms} ms | least free heap {least} B"),
        }
    }
}

/// One sync. Gives how many messages are stored with it, and how many wait.
fn sync(
    gateway: &Gateway,
    key: &SigningKey,
    nvs: &EspNvs<NvsDefault>,
) -> Result<(usize, usize), String> {
    let wants = lock(&LINK).as_ref().and_then(Link::wants);
    if let Some(marks) = wants {
        // Written before a number is used, and not while a container waits
        // for the lock.
        nvs.set_u64(NVS_CTR, marks.ctr)
            .and_then(|()| nvs.set_u64(NVS_SEQ, marks.seq))
            .map_err(|e| format!("the numbers were not saved: {e}"))?;
        if let Some(link) = lock(&LINK).as_mut() {
            link.reserved(marks);
        }
    }
    let status = Status {
        firmware: env!("CARGO_PKG_VERSION"),
        wake: if wall_ms().is_some() {
            "interval"
        } else {
            "boot"
        },
    };
    let unsent = lock(&LINK)
        .as_mut()
        .and_then(|link| link.request(status))
        .ok_or("no numbers")?;
    let signature = key.sign(unsent.signed()).to_bytes();
    let sent = unsent.sign(&signature);

    let (response, at) = post(gateway, sent.body())?;
    let answer = check(gateway, &sent, &response)?;
    *lock(&STARTED) = Some(answer.now_ms - at as i64);
    if let Some((code, why)) = &answer.error {
        log::warn!("[link] the gateway says {code}: {why}");
    }
    let mut link = lock(&LINK);
    let link = link.as_mut().ok_or("no link")?;
    Ok((link.take(&answer), link.waiting()))
}

fn check(gateway: &Gateway, sent: &Sent, response: &[u8]) -> Result<Answer, String> {
    let verify = |signed: &[u8], signature: &[u8; 64]| {
        VerifyingKey::from_bytes(&gateway.key).is_ok_and(|key| {
            key.verify_strict(signed, &Signature::from_bytes(signature))
                .is_ok()
        })
    };
    sent.answer(response, &gateway.key, verify)
        .map_err(|e| format!("the answer is refused: {e:?}"))
}

/// Posts `body` over a connection of its own. Gives the answer, and when it
/// came.
fn post(gateway: &Gateway, body: &[u8]) -> Result<(Vec<u8>, u64), String> {
    let config = Configuration {
        timeout: Some(TIMEOUT),
        server_certificate: gateway.certificate.map(X509::pem),
        crt_bundle_attach: match gateway.certificate {
            None => Some(sys::esp_crt_bundle_attach),
            Some(_) => None,
        },
        ..Default::default()
    };
    let failed = |e: &dyn core::fmt::Display| format!("the gateway is not reached: {e}");
    let connection = EspHttpConnection::new(&config).map_err(|e| failed(&e))?;
    let mut client = Client::wrap(connection);
    let length = body.len().to_string();
    let headers = [
        ("Content-Type", "application/cose"),
        ("Content-Length", length.as_str()),
    ];
    let mut request = client
        .post(gateway.url, &headers)
        .map_err(|e| failed(&e.0))?;
    request.write_all(body).map_err(|e| failed(&e.0))?;
    let mut response = request.submit().map_err(|e| failed(&e.0))?;
    let at = uptime_ms();
    if response.status() != 200 {
        return Err(format!("the gateway answers {}", response.status()));
    }
    let mut answer = Vec::new();
    let mut part = [0u8; 256];
    loop {
        match response.read(&mut part).map_err(|e| failed(&e.0))? {
            0 => return Ok((answer, at)),
            n if answer.len() + n > MAX_ANSWER => return Err("the answer is too long".into()),
            n => answer.extend_from_slice(&part[..n]),
        }
    }
}
