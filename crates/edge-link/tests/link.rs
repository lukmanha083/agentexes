//! The link against the example of contract C6 §2.4, and what is refused.

use edge_core::cbor::Value::{Array, Bytes, Int};
use edge_core::cbor::{Value, decode};
use edge_link::{Error, Message, REQUEST, RESPONSE, Request, Response, device, open, seal};

const CONTRACT: &str = include_str!("../../../docs/edge/contracts/06-cloud-link.md");
const DEVICE: [u8; 16] = *b"\x01\x93\x6f\x8e\x2c\x00\x7a\xbc\x8d\xef\x01\x23\x45\x67\x89\xab";

/// The bytes in the block after `heading`.
fn example(heading: &str) -> Vec<u8> {
    let from = CONTRACT.find(heading).expect(heading);
    let block = CONTRACT[from..].split("```").nth(1).expect("a block");
    let hex: Vec<u8> = block.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    let byte = |pair: &[u8; 2]| {
        let pair = std::str::from_utf8(pair).expect("hex");
        u8::from_str_radix(pair, 16).expect("hex")
    };
    hex.as_chunks().0.iter().map(byte).collect()
}

fn request() -> Vec<u8> {
    example("The request, 328 bytes")
}

/// `map` with `key` set to `value`, or taken out.
fn with(map: &Value, key: &str, value: Option<Value>) -> Value {
    let Value::Map(entries) = map else {
        panic!("no map")
    };
    let mut entries = entries.clone();
    entries.retain(|(k, _)| *k != Value::text(key));
    entries.extend(value.map(|value| (Value::text(key), value)));
    Value::Map(entries)
}

#[test]
fn the_request_of_the_contract_is_read() {
    let bytes = request();
    assert_eq!(bytes.len(), 328);
    let envelope = open(&bytes, REQUEST).expect("an envelope");
    assert_eq!(envelope.kid, DEVICE[..8]);
    assert!(bytes.ends_with(&envelope.signature));
    assert_eq!(device(&envelope.payload), Ok(DEVICE));
    let request = Request::decode(&envelope.payload).expect("a request");
    assert_eq!(request.device, DEVICE);
    let [
        Message {
            seq,
            topic,
            payload,
        },
    ] = request.up.as_slice()
    else {
        panic!("one message")
    };
    assert_eq!(
        (*seq, topic.as_str(), payload.len()),
        (7, "telemetry/env", 62)
    );
}

#[test]
fn the_response_of_the_contract_is_written() {
    let bytes = example("The response, 189 bytes");
    let envelope = open(&bytes, RESPONSE).expect("an envelope");
    let sent = decode(&envelope.payload, true).expect("a response").0;
    let Some(Bytes(req_hash)) = sent.get("req_hash") else {
        panic!("no hash")
    };
    let response = Response {
        req_hash: req_hash.as_slice().try_into().expect("a hash"),
        now_ms: 1_793_491_260_000,
        up_ack: Some(7),
        error: None,
    };
    let unsigned = seal(RESPONSE, envelope.kid, response.encode());
    assert_eq!(unsigned.signed, envelope.signed);
    let (body, room) = unsigned.envelope.split_at(bytes.len() - 64);
    assert_eq!(body, &bytes[..bytes.len() - 64]);
    assert_eq!(room, [0; 64]);
}

#[test]
fn a_response_says_no_more_than_there_is() {
    let response = Response {
        req_hash: [1; 32],
        now_ms: 5,
        up_ack: None,
        error: Some((9, "why".to_owned())),
    };
    let (sent, _) = decode(&response.encode(), true).expect("a response");
    assert_eq!(sent.get("up_ack"), None);
    assert_eq!(
        sent.get("error"),
        Some(&Array(vec![Int(9), Value::text("why")]))
    );
}

#[test]
fn an_envelope_that_is_not_the_one_of_the_contract_is_refused() {
    let bytes = request();
    let Ok((Array(parts), _)) = decode(&bytes, true) else {
        panic!("an array")
    };
    let header = |entries: &[(i64, Value)]| {
        let entries = entries.iter().map(|(k, v)| (Int(*k), v.clone()));
        Bytes(Value::Map(entries.collect()).encode())
    };
    let kid = || Bytes(DEVICE[..8].to_vec());
    let kind = || Value::text(REQUEST);
    let but = |at: usize, part: Value| {
        let mut parts = parts.clone();
        parts[at] = part;
        Array(parts).encode()
    };
    // So that the cases below fail by what they say.
    let same = header(&[(1, Int(-8)), (3, kind()), (4, kid())]);
    assert_eq!(but(0, same), bytes);
    let cases = [
        but(0, header(&[(1, Int(-7)), (3, kind()), (4, kid())])),
        but(0, header(&[(3, kind()), (4, kid())])),
        but(0, header(&[(1, Int(-8)), (4, kid())])),
        but(0, header(&[(1, Int(-8)), (3, kind())])),
        but(
            0,
            header(&[(1, Int(-8)), (3, kind()), (4, Bytes(vec![1; 9]))]),
        ),
        but(
            0,
            header(&[(1, Int(-8)), (3, Value::text(RESPONSE)), (4, kid())]),
        ),
        but(
            0,
            header(&[(1, Int(-8)), (3, kind()), (4, kid()), (5, Int(1))]),
        ),
        but(0, Bytes(Vec::new())),
        but(1, Value::Map(vec![(Int(4), kid())])),
        but(1, Array(Vec::new())),
        but(2, Value::text("payload")),
        but(3, Bytes(vec![0; 63])),
        but(3, Bytes(vec![0; 65])),
        Array(parts[..3].to_vec()).encode(),
        Array([parts.as_slice(), &[Int(0)]].concat()).encode(),
        [bytes.as_slice(), &[0]].concat(),
        [&[0xd2], bytes.as_slice()].concat(),
        Vec::new(),
    ];
    for (nth, case) in cases.iter().enumerate() {
        assert_eq!(open(case, REQUEST), Err(Error::Envelope), "{nth}");
    }
    assert_eq!(open(&bytes, RESPONSE), Err(Error::Envelope));
    for length in 0..bytes.len() {
        assert_eq!(open(&bytes[..length], REQUEST), Err(Error::Envelope));
    }
}

#[test]
fn every_byte_is_under_the_signature_or_is_it() {
    let bytes = request();
    let whole = open(&bytes, REQUEST).expect("an envelope");
    for at in 0..bytes.len() {
        for bit in 0..8 {
            let mut bytes = bytes.clone();
            bytes[at] ^= 1 << bit;
            if let Ok(other) = open(&bytes, REQUEST) {
                let same = other.signed == whole.signed && other.signature == whole.signature;
                assert!(!same, "{at}");
            }
        }
    }
}

#[test]
fn what_is_no_request_is_refused() {
    let payload = open(&request(), REQUEST).expect("an envelope").payload;
    let (good, _) = decode(&payload, true).expect("a request");
    let message = |seq, topic: &str, flags| {
        let payload = Bytes(vec![1]);
        Array(vec![Int(seq), Value::text(topic), payload, flags])
    };
    let up = |up: Vec<Value>| with(&good, "up", Some(Array(up)));
    let decoded = |request: &Value| Request::decode(&request.encode());
    let cases = [
        Int(1),
        with(&good, "v", None),
        with(&good, "v", Some(Int(2))),
        with(&good, "device", None),
        with(&good, "device", Some(Bytes(vec![1; 15]))),
        with(&good, "device", Some(Value::text("0123456789abcdef"))),
        with(&good, "ctr", None),
        with(&good, "ctr", Some(Int(-1))),
        with(&good, "up", None),
        with(&good, "up", Some(Int(1))),
        up(vec![Int(1)]),
        up(vec![Array(vec![Int(1), Value::text("a"), Bytes(vec![])])]),
        up(vec![message(-1, "a", Int(0))]),
        up(vec![message(1, "", Int(0))]),
        up(vec![message(1, &"a".repeat(129), Int(0))]),
        up(vec![message(1, "1/2/3/4/5/6/7/8/9", Int(0))]),
        up(vec![message(1, "a", Value::Null)]),
        up(vec![message(2, "a", Int(0)), message(2, "b", Int(0))]),
        up(vec![message(2, "a", Int(0)), message(1, "b", Int(0))]),
    ];
    for case in cases {
        assert_eq!(decoded(&case), Err(Error::Request), "{case:?}");
    }
    let many = up(vec![
        message(0, &"a".repeat(128), Int(1)),
        message(9, "1/2/3/4/5/6/7/8", Int(0)),
    ]);
    assert_eq!(decoded(&many).expect("a request").up.len(), 2);
    assert_eq!(decoded(&up(vec![])).expect("a request").up, []);

    // Not in the one form that is signed, and with something after it.
    let long = [&[0xb8, payload[0] & 0x1f], &payload[1..]].concat();
    assert_eq!(decode(&long, false).expect("a request").0, good);
    assert_eq!(Request::decode(&long), Err(Error::Request));
    assert_eq!(
        device(&[payload.as_slice(), &[0]].concat()),
        Err(Error::Request)
    );
}
