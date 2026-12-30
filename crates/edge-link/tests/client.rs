//! The device's side against a gateway of the test, over a network that
//! loses, repeats and changes what it carries, and with restarts. The
//! signatures are stand-ins, as nothing here makes or checks one: the
//! example `device` has real ones, against the real gateway.

use std::collections::BTreeMap;

use edge_core::Errno;
use edge_core::cbor::Value;
use edge_core::store::digest;
use edge_link::{
    Answer, BLOCK, Error, Link, Marks, Pace, QUEUE_BYTES, QUEUE_MESSAGES, REQUEST, REQUEST_BYTES,
    RESPONSE, Request, Response, Sent, Status, open, seal,
};

const DEVICE: [u8; 16] = *b"\x01\x93\x6f\x8e\x2c\x00\x7a\xbc\x8d\xef\x01\x23\x45\x67\x89\xab";
const TOPIC: &str = "telemetry/env";
const STATUS: Status<'_> = Status {
    firmware: "0.1.0",
    wake: "interval",
};

/// A key of the test: whoever has its public half can sign with it too.
struct Key([u8; 32]);

const OF_DEVICE: Key = Key([1; 32]);
const OF_SERVER: Key = Key([2; 32]);

impl Key {
    fn sign(&self, bytes: &[u8]) -> [u8; 64] {
        let half = digest(&[self.0.as_slice(), bytes].concat());
        *[half, half].concat().first_chunk().expect("64 bytes")
    }
}

/// The next request, its marks written to `flash` first.
fn send(link: &mut Link, flash: &mut Marks) -> Sent {
    if let Some(marks) = link.wants() {
        *flash = marks;
        link.reserved(marks);
    }
    let unsent = link.request(STATUS).expect("numbers are reserved");
    let signature = OF_DEVICE.sign(unsent.signed());
    unsent.sign(&signature)
}

fn answer(sent: &Sent, response: &[u8]) -> Result<Answer, Error> {
    let verify = |signed: &[u8], signature: &[u8; 64]| OF_SERVER.sign(signed) == *signature;
    sent.answer(response, &OF_SERVER.0, verify)
}

fn signed(response: &Response, key: &Key) -> Vec<u8> {
    let kid = *digest(&key.0).first_chunk().expect("8 bytes");
    let mut unsigned = seal(RESPONSE, kid, response.encode());
    let room = unsigned.envelope.len() - 64;
    unsigned.envelope[room..].copy_from_slice(&key.sign(&unsigned.signed));
    unsigned.envelope
}

/// What the gateway keeps, and the twin will: each message by its number.
#[derive(Default)]
struct Gateway {
    stored: BTreeMap<u64, Vec<u8>>,
    ctr: Option<i64>,
    now: i64,
}

impl Gateway {
    fn link(&mut self, body: &[u8], again: bool) -> Vec<u8> {
        let envelope = open(body, REQUEST).expect("an envelope");
        assert_eq!(OF_DEVICE.sign(&envelope.signed), envelope.signature);
        let document = edge_core::cbor::decode(&envelope.payload, true)
            .expect("one form")
            .0;
        let Some(&Value::Int(ctr)) = document.get("ctr") else {
            panic!("no ctr")
        };
        assert!(again || self.ctr < Some(ctr), "{ctr} comes twice");
        self.ctr = self.ctr.max(Some(ctr));
        let request = Request::decode(&envelope.payload).expect("a request");
        assert_eq!(request.device, DEVICE);
        for message in &request.up {
            let before = self.stored.insert(message.seq, message.payload.clone());
            // A number never means another message, not after a restart.
            assert!(before.is_none_or(|before| before == message.payload));
        }
        self.now += 1000;
        let response = Response {
            req_hash: digest(body),
            now_ms: self.now,
            up_ack: request.up.last().map(|message| message.seq.cast_signed()),
            error: None,
        };
        signed(&response, &OF_SERVER)
    }
}

#[test]
fn a_request_is_what_the_gateway_reads_whatever_its_size() {
    for sizes in [
        vec![],
        vec![0],
        vec![23, 24],
        vec![255, 256],
        vec![8000, 62],
        vec![70; 16],
    ] {
        let mut link = Link::new(
            DEVICE,
            Marks {
                ctr: 300,
                seq: 70_000,
            },
        );
        let payload = |size: usize| vec![size as u8; size];
        for &size in &sizes {
            link.publish(TOPIC, &payload(size)).expect("room");
        }
        let mut flash = Marks::default();
        let mut unsent = None;
        if let Some(marks) = link.wants() {
            flash = marks;
            link.reserved(marks);
            unsent = link.request(STATUS);
        }
        let unsent = unsent.expect("a first request reserves");
        assert_eq!((flash.ctr, flash.seq), (300 + BLOCK, 70_000 + BLOCK));

        // The same, by the code that makes a tree of it.
        let messages = sizes.iter().enumerate().map(|(at, &size)| {
            let seq = Value::Int(70_000 + at as i64);
            let payload = Value::Bytes(payload(size));
            Value::Array(vec![seq, Value::text(TOPIC), payload, Value::Int(0)])
        });
        let firmware = [
            ("version", Value::text("0.1.0")),
            ("seq", Value::Int(0)),
            ("pending", Value::Bool(false)),
        ];
        let document = Value::map([
            ("v", Value::Int(1)),
            ("device", Value::Bytes(DEVICE.to_vec())),
            ("ctr", Value::Int(300)),
            ("fw", Value::map(firmware)),
            ("state_hash", Value::Bytes(vec![0; 32])),
            ("events", Value::Array(vec![])),
            ("up", Value::Array(messages.collect())),
            ("down_ack", Value::Int(0)),
            ("wake", Value::text("interval")),
        ]);
        let kid = *DEVICE.first_chunk().expect("8 bytes");
        let mut right = seal(REQUEST, kid, document.encode());
        assert_eq!(unsent.signed(), right.signed);
        let room = right.envelope.len() - 64;
        right.envelope[room..].fill(7);
        assert_eq!(unsent.sign(&[7; 64]).body(), right.envelope);
    }
}

#[test]
fn a_response_that_is_not_the_one_is_refused() {
    let (mut link, mut flash) = (Link::new(DEVICE, Marks::default()), Marks::default());
    link.publish(TOPIC, b"a batch").expect("room");
    let mut gateway = Gateway::default();
    let old = send(&mut link, &mut flash);
    let old_response = gateway.link(old.body(), false);
    let sent = send(&mut link, &mut flash);
    let right = gateway.link(sent.body(), false);

    assert_eq!(answer(&sent, &old_response), Err(Error::Other));
    for at in 0..right.len() {
        for bit in 0..8 {
            let mut wrong = right.clone();
            wrong[at] ^= 1 << bit;
            assert!(answer(&sent, &wrong).is_err(), "bit {bit} of byte {at}");
        }
    }
    for length in 0..right.len() {
        assert!(answer(&sent, &right[..length]).is_err());
    }
    let told = Response {
        req_hash: digest(sent.body()),
        now_ms: 5,
        up_ack: Some(1000),
        error: Some((2, "why".to_owned())),
    };
    assert_eq!(
        answer(&sent, &signed(&told, &OF_DEVICE)),
        Err(Error::Signature)
    );
    // Its own key under the name of the server's.
    let mut forged = signed(&told, &OF_SERVER);
    let at = forged.len() - 64;
    let envelope = open(&forged, RESPONSE).expect("an envelope");
    forged[at..].copy_from_slice(&OF_DEVICE.sign(&envelope.signed));
    assert_eq!(answer(&sent, &forged), Err(Error::Signature));
    // A request the device sent, for a response.
    assert_eq!(answer(&sent, sent.body()), Err(Error::Envelope));
    assert_eq!(link.waiting(), 1);

    // Signed by the server, under the name of another key.
    let mut unsigned = seal(RESPONSE, [0; 8], told.encode());
    let room = unsigned.envelope.len() - 64;
    unsigned.envelope[room..].copy_from_slice(&OF_SERVER.sign(&unsigned.signed));
    assert_eq!(answer(&sent, &unsigned.envelope), Err(Error::Signature));

    // An answer for more than its request had is one for what it had, also
    // when the rest was sent since.
    link.publish(TOPIC, b"after the request").expect("room");
    send(&mut link, &mut flash);
    let answer = answer(&sent, &signed(&told, &OF_SERVER)).expect("the server's");
    assert_eq!((answer.now_ms, &answer.error), (5, &told.error));
    assert_eq!((link.take(&answer), link.waiting()), (1, 1));
}

#[test]
fn a_payload_that_is_no_response_is_refused() {
    let good = Response {
        req_hash: [3; 32],
        now_ms: 7,
        up_ack: Some(1),
        error: Some((9, "why".to_owned())),
    };
    assert_eq!(Response::decode(&good.encode()), Ok(good.clone()));
    let bare = Response {
        up_ack: None,
        error: None,
        ..good.clone()
    };
    assert_eq!(Response::decode(&bare.encode()), Ok(bare));
    let Ok((Value::Map(entries), _)) = edge_core::cbor::decode(&good.encode(), true) else {
        panic!("a map")
    };
    let wrong = [
        ("v", Value::Int(2)),
        ("req_hash", Value::Bytes(vec![3; 31])),
        ("req_hash", Value::Null),
        ("now_ms", Value::Int(-1)),
        ("now_ms", Value::text("7")),
        ("up_ack", Value::Int(-1)),
        ("up_ack", Value::Null),
        ("error", Value::Int(9)),
        ("error", Value::Array(vec![Value::Int(9)])),
        (
            "error",
            Value::Array(vec![Value::Int(70_000), Value::text("")]),
        ),
    ];
    for (key, value) in wrong {
        let mut entries = entries.clone();
        let at = entries.iter().position(|(k, _)| *k == Value::text(key));
        entries[at.expect("a key")].1 = value;
        let payload = Value::Map(entries).encode();
        assert_eq!(Response::decode(&payload), Err(Error::Response), "{key}");
    }
}

#[test]
fn what_may_wait_is_bounded() {
    let mut link = Link::new(DEVICE, Marks::default());
    let long = format!("telemetry/{}", "a".repeat(119));
    for topic in ["", &long, "telemetry/2/3/4/5/6/7/8/9"] {
        assert_eq!(link.publish(topic, b""), Err(Errno::InvalidArgument));
    }
    for topic in ["alarm/door", "telemetry2", "/telemetry"] {
        assert_eq!(link.publish(topic, b""), Err(Errno::NotSupported));
    }
    let most = REQUEST_BYTES - "telemetry".len();
    let large = vec![0; most + 1];
    let refused = Err(Errno::InvalidArgument);
    assert_eq!(link.publish("telemetry", &large), refused);
    assert!(!link.is_half_full());
    assert_eq!(link.publish("telemetry", &large[..most]), Ok(()));
    assert!(link.is_half_full());
    assert_eq!(link.publish("telemetry", &large[..most]), Err(Errno::Busy));
    let rest = QUEUE_BYTES - REQUEST_BYTES - "telemetry".len();
    assert_eq!(link.publish("telemetry", &large[..rest]), Ok(()));
    assert_eq!(link.publish("telemetry", b""), Err(Errno::Busy));

    // Together they are too much for one request.
    let (mut flash, mut gateway) = (Marks::default(), Gateway::default());
    for left in [1, 0] {
        let sent = send(&mut link, &mut flash);
        assert!(sent.body().len() < REQUEST_BYTES + 512);
        let response = gateway.link(sent.body(), false);
        link.take(&answer(&sent, &response).expect("right"));
        assert_eq!(link.waiting(), left);
    }

    let mut link = Link::new(DEVICE, Marks::default());
    for n in 0..QUEUE_MESSAGES {
        assert_eq!(link.is_half_full(), n >= QUEUE_MESSAGES / 2);
        assert_eq!(link.publish("telemetry", b""), Ok(()));
    }
    assert_eq!(link.publish("telemetry", b""), Err(Errno::Busy));
}

#[test]
fn no_number_is_used_that_flash_does_not_have() {
    let mut link = Link::new(DEVICE, Marks::default());
    assert!(link.request(STATUS).is_none());
    let (mut flash, mut writes) = (Marks::default(), 0);
    for _ in 0..1000 {
        link.publish(TOPIC, b"").expect("room");
        let before = flash;
        let sent = send(&mut link, &mut flash);
        writes += usize::from(flash != before);
        let response = Gateway::default().link(sent.body(), false);
        link.take(&answer(&sent, &response).expect("right"));
    }
    assert!(
        writes <= 1000 / (BLOCK as usize - QUEUE_MESSAGES) * 2,
        "{writes}"
    );
}

/// Numbers that look random, the same for each seed.
struct Dice(u64);

impl Dice {
    fn below(&mut self, n: u64) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) % n
    }
}

#[test]
fn what_is_dropped_is_stored_and_nothing_twice() {
    let (mut restarts, mut refused, mut repeated) = (0, 0, 0);
    for seed in 0..300 {
        let mut dice = Dice(seed);
        let mut gateway = Gateway::default();
        let mut flash = Marks::default();
        let mut link = Link::new(DEVICE, flash);
        // What was published and not dropped, and what was dropped.
        let mut waiting: Vec<Vec<u8>> = Vec::new();
        let mut dropped: Vec<Vec<u8>> = Vec::new();
        let mut lost: Vec<Vec<u8>> = Vec::new();
        let mut clock = 0;
        let mut last_response = Vec::new();
        for step in 0..60u32 {
            for _ in 0..dice.below(4) {
                let payload = [seed as u32, step, dice.below(1 << 30) as u32]
                    .map(u32::to_be_bytes)
                    .concat();
                match link.publish(TOPIC, &payload) {
                    Ok(()) => waiting.push(payload),
                    Err(errno) => assert_eq!((errno, waiting.len()), (Errno::Busy, QUEUE_MESSAGES)),
                }
            }
            // The board is reset: before its marks are written, after, after
            // the request arrived, or not at all.
            let reset = dice.below(24);
            if let (0, Some(marks)) = (reset, link.wants()) {
                flash = marks;
            }
            if reset > 1 {
                let sent = send(&mut link, &mut flash);
                let outcome = dice.below(6);
                if outcome != 0 {
                    let mut response = gateway.link(sent.body(), false);
                    if outcome == 1 {
                        repeated += 1;
                        response = gateway.link(sent.body(), true);
                    }
                    let real = response.clone();
                    match outcome {
                        2 => response.clear(),
                        3 => {
                            let at = dice.below(response.len() as u64) as usize;
                            response[at] ^= 1 << dice.below(8);
                        }
                        4 => response.clone_from(&last_response),
                        _ => {}
                    }
                    last_response = real;
                    if reset != 2 {
                        match answer(&sent, &response) {
                            Ok(answer) => {
                                assert!(matches!(outcome, 1 | 5), "{outcome}");
                                assert!(answer.now_ms > clock);
                                clock = answer.now_ms;
                                let count = link.take(&answer);
                                dropped.extend(waiting.drain(..count));
                                assert!(waiting.is_empty(), "all was sent");
                            }
                            Err(_) => refused += 1,
                        }
                    }
                }
            }
            if reset <= 2 {
                restarts += 1;
                lost.append(&mut waiting);
                link = Link::new(DEVICE, flash);
            }
            assert_eq!(link.waiting(), waiting.len());
        }
        let sent = send(&mut link, &mut flash);
        let response = gateway.link(sent.body(), false);
        let count = link.take(&answer(&sent, &response).expect("right"));
        dropped.extend(waiting.drain(..count));
        assert_eq!((waiting.len(), link.waiting()), (0, 0));

        // Stored: all that was dropped, in its order, once, and beside it
        // only what a reset took from memory after it had arrived.
        let mut stored: Vec<_> = gateway.stored.into_values().collect();
        stored.retain(|payload| !lost.contains(payload));
        assert_eq!(stored, dropped, "seed {seed}");
    }
    assert!(
        restarts > 750 && refused > 3000 && repeated > 1500,
        "{restarts} {refused} {repeated}"
    );
}

#[test]
fn a_sync_comes_by_the_interval_the_queue_and_after_failures() {
    let mut pace = Pace::new(300_000);
    assert!(pace.is_due(0, false));
    pace.done(1000, true);
    assert!(!pace.is_due(20_999, true));
    assert!(pace.is_due(21_000, true));
    assert!(!pace.is_due(300_999, false));
    assert!(pace.is_due(301_000, false));
    let mut now = 301_000;
    for pause in [20_000, 40_000, 80_000, 160_000, 300_000, 300_000] {
        pace.done(now, false);
        assert!(!pace.is_due(now + pause - 1, true));
        now += pause;
        assert!(pace.is_due(now, false));
    }
    pace.done(now, true);
    assert!(pace.is_due(now + 20_000, true) && !pace.is_due(now + 299_999, false));
    for _ in 0..100 {
        pace.done(now, false);
    }
    assert!(pace.is_due(now + 300_000, false));
    // Never more often than the contract has it.
    let mut pace = Pace::new(1);
    pace.done(0, true);
    assert!(!pace.is_due(19_999, true));
}
