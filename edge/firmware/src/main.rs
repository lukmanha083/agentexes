//! Edge runtime firmware: joins Wi-Fi, runs the Wasm containers installed
//! in the image store (system.rs) in WAMR (container.rs), and serves the
//! development agent (dev.rs), through which the `edge` command line runs
//! and installs containers over Wi-Fi.
//! Logs a heartbeat with heap and link state every 10 s. It drives no pin:
//! the pins are the containers' (pins.rs), the on-board LED among them.

mod container;
mod dev;
mod flash;
mod host;
mod ipc;
mod kv;
mod link;
mod logbuf;
mod manager;
mod pins;
mod system;

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use esp_idf_svc::eventloop::EspSystemEventLoop;
use esp_idf_svc::hal::delay::FreeRtos;
use esp_idf_svc::hal::peripherals::Peripherals;
use esp_idf_svc::nvs::EspDefaultNvsPartition;
use esp_idf_svc::sys::{self, EspError};
use esp_idf_svc::wifi::{AuthMethod, BlockingWifi, ClientConfiguration, Configuration, EspWifi};

// `SSID`, `PASSWORD`, `TOKEN` and `GATEWAY`, from the git-ignored dev.local.toml through
// build.rs. An empty SSID means no Wi-Fi, an empty token no development agent, no gateway no link.
include!(concat!(env!("OUT_DIR"), "/local.rs"));

/// The container run at boot, built by `cargo build --release` in
/// guests/hello (see build.rs).
static HELLO_WASM: &[u8] = include_bytes!(env!("EDGE_HELLO_WASM"));

/// Locks `mutex`, also after a thread panicked while holding it: what the
/// firmware keeps under a lock stays usable, and a panic is logged where it
/// happens.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn main() -> Result<(), EspError> {
    // Needed once: links ESP-IDF patches the Rust std runtime depends on.
    sys::link_patches();
    esp_idf_svc::log::EspLogger::initialize_default();

    log::info!("edge-firmware {} starting", env!("CARGO_PKG_VERSION"));
    log_memory("boot");

    let peripherals = Peripherals::take()?;

    let sys_loop = EspSystemEventLoop::take()?;
    let nvs = EspDefaultNvsPartition::take()?;
    let mut wifi = BlockingWifi::wrap(
        EspWifi::new(peripherals.modem, sys_loop.clone(), Some(nvs.clone()))?,
        sys_loop,
    )?;

    if SSID.is_empty() {
        log::warn!("no ssid in dev.local.toml: running without Wi-Fi");
    } else if let Err(e) = connect(&mut wifi) {
        // Keep running: the heartbeat loop retries, so a bad router day is not a boot loop.
        log::error!("Wi-Fi connect to {SSID:?} failed: {e}");
    }

    // Only with the radio on, also if it did not connect: without it what
    // the key is made of would not be random.
    let radio = wifi.is_started().unwrap_or(false);
    let link_key = GATEWAY.filter(|_| radio).and_then(|gateway| {
        link::start(gateway, nvs.clone())
            .map_err(|e| log::error!("the link to the cloud did not start: {e}"))
            .ok()
    });

    // Kept to the end of `main`, which never ends: dropping it stops the agent.
    let _agent = container::Runner::start().and_then(|runner| {
        let mut system = system::System::boot(runner);
        // As a push would carry it: the least manifest, then the module.
        let id = edge_proto::dev_id("hello");
        let mut hello = edge_core::manifest::minimal("hello", id, HELLO_WASM).encode();
        hello.extend(HELLO_WASM);
        if let Err((_, why)) = system.run(hello) {
            log::error!("the boot container did not start: {why}");
        }
        let system = Arc::new(Mutex::new(system));
        manager::start(system.clone());
        let Some(token) = edge_proto::parse_token(TOKEN) else {
            log::warn!("no token in dev.local.toml: no development agent");
            return None;
        };
        dev::start(system, token, nvs, identity(), link_key)
            .map_err(|e| log::error!("the development agent did not start: {e}"))
            .ok()
    });

    let mut beat = 0u32;
    loop {
        if beat % 20 == 0 {
            let up = wifi.is_connected().unwrap_or(false);
            // SAFETY: FFI queries; a null handle is the calling task.
            let (free, min_free, stack) = unsafe {
                (
                    sys::esp_get_free_heap_size(),
                    sys::esp_get_minimum_free_heap_size(),
                    sys::uxTaskGetStackHighWaterMark(core::ptr::null_mut()),
                )
            };
            log::info!(
                "heartbeat {} | wifi {} | free heap {free} B | min free {min_free} B | main stack never used {stack} B",
                beat / 20,
                if up { "up" } else { "down" },
            );
            // Retried at every heartbeat while the link is down.
            if !up && !SSID.is_empty() {
                if let Err(e) = connect(&mut wifi) {
                    log::warn!("Wi-Fi reconnect failed: {e}");
                }
            }
        }
        beat = beat.wrapping_add(1);
        FreeRtos::delay_ms(500);
    }
}

fn connect(wifi: &mut BlockingWifi<EspWifi<'static>>) -> Result<(), EspError> {
    if !wifi.is_started()? {
        wifi.set_configuration(&Configuration::Client(ClientConfiguration {
            ssid: SSID.try_into().expect("checked by build.rs"),
            password: PASSWORD.try_into().expect("checked by build.rs"),
            // Minimum accepted: WPA2 also joins WPA2/WPA3 mixed-mode routers.
            auth_method: AuthMethod::WPA2Personal,
            ..Default::default()
        }))?;
        wifi.start()?;
        log_memory("wifi started");
    }
    log::info!("joining {SSID:?}");
    wifi.connect()?;
    wifi.wait_netif_up()?;
    let ip = wifi.wifi().sta_netif().get_ip_info()?;
    log::info!("Wi-Fi up: ip {} gateway {}", ip.ip, ip.subnet.gateway);
    log_memory("wifi connected");
    Ok(())
}

/// The device's identity until provisioning gives it one (C5 §2): the
/// factory MAC address.
fn identity() -> dev::Identity {
    let mut mac = [0u8; 6];
    // SAFETY: the buffer is the 6 bytes the function writes.
    unsafe { sys::esp_efuse_mac_get_default(mac.as_mut_ptr()) };
    dev::Identity {
        id: edge_proto::hex(&mac),
        name: format!("edge-{}", edge_proto::hex(&mac[3..])),
    }
}

fn log_memory(stage: &str) {
    // SAFETY: FFI queries; the version string is static and NUL-terminated.
    let (idf, internal, largest, psram) = unsafe {
        (
            core::ffi::CStr::from_ptr(sys::esp_get_idf_version()),
            sys::heap_caps_get_free_size(sys::MALLOC_CAP_INTERNAL),
            sys::heap_caps_get_largest_free_block(sys::MALLOC_CAP_INTERNAL),
            sys::heap_caps_get_free_size(sys::MALLOC_CAP_SPIRAM),
        )
    };
    log::info!(
        "[mem {stage}] ESP-IDF {} | free internal {internal} B | largest block {largest} B | PSRAM {psram} B",
        idf.to_string_lossy(),
    );
}
