//! A batch as a device sends it (contract C6 §6.5.1): what is stored of
//! it, and what is refused.

use edge_core::cbor::Value::{Array, Float, Int, Null};
use edge_core::cbor::{Value, decode};
use timeseries_cf::{Calls, Refusal};
use timeseries_sqlite::SqliteStore;

const T: i64 = 1_793_491_200_000;
const WEEK: i64 = 7 * 86_400_000;
const NOW: f64 = (T + WEEK) as f64;
const CONTRACT: &str = include_str!("../../../../docs/edge/contracts/06-cloud-link.md");

fn calls() -> Calls<SqliteStore> {
    let mut calls = Calls::new();
    let store = SqliteStore::open(":memory:").expect("a store");
    calls.open(store).expect("open");
    calls
}

/// What a channel has, as `(t, v)`.
fn read(calls: &mut Calls<SqliteStore>, channel: u8) -> Vec<(i64, f64)> {
    let all = [3.0, channel.into(), 0.0, 4e12, 1e5];
    let out = calls.read(&all).expect("read");
    let pairs = out[1..].as_chunks().0.iter();
    pairs.map(|&[t, v]| (t as i64, v)).collect()
}

fn ints(all: impl IntoIterator<Item = i64>) -> Value {
    Array(all.into_iter().map(Int).collect())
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

/// Three rows of one series.
fn one(series: Value) -> Value {
    Value::map([
        ("v", Int(1)),
        ("t", Int(T)),
        ("n", Int(3)),
        ("dt", Int(1000)),
        ("s", Array(vec![series])),
    ])
}

fn plain() -> Value {
    Value::map([("c", Int(0)), ("d", ints([5, 1, -2]))])
}

fn refused(batch: &Value) -> Refusal {
    let mut calls = calls();
    let refusal = calls.batch(&[NOW, 3.0], &batch.encode());
    assert_eq!(calls.series(&[]), Ok(vec![]), "{batch:?}");
    refusal.expect_err(&format!("{batch:?}"))
}

#[test]
fn the_example_of_the_contract_is_what_the_contract_says() {
    let from = CONTRACT.find("\na5616e").expect("the example") + 1;
    let hex = CONTRACT[from..].split("```").next().expect("its end");
    let hex: Vec<u8> = hex.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    let byte = |pair: &[u8; 2]| {
        let pair = std::str::from_utf8(pair).expect("hex");
        u8::from_str_radix(pair, 16).expect("hex")
    };
    let bytes: Vec<u8> = hex.as_chunks().0.iter().map(byte).collect();
    assert_eq!(bytes.len(), 62);
    // The bytes are the deterministic form.
    assert_eq!(decode(&bytes, true).expect("a value").0.encode(), bytes);

    let mut calls = calls();
    let sent = calls.batch(&[NOW, 3.0], &bytes);
    assert_eq!(sent, Ok(vec![7.0, 0.0, 0.0, 0.0]));
    let first = [(0, 21.37), (1, 21.38), (2, 21.38), (3, 21.35)];
    let second = [(0, 412.0), (1, 420.0), (3, 415.0)];
    assert_eq!(read(&mut calls, 0), first.map(|(i, v)| (T + i * 10_000, v)));
    assert_eq!(
        read(&mut calls, 1),
        second.map(|(i, v)| (T + i * 10_000, v))
    );
}

#[test]
fn a_decimal_is_the_float_of_its_text() {
    let mut calls = calls();
    for decimals in 0..=6 {
        let whole = (0..4096).map(|i| (i * 7_919_993) % 40_000_003 - 20_000_000);
        let whole: Vec<i64> = whole.collect();
        let mut last = 0;
        let deltas = whole.iter().map(|n| n - std::mem::replace(&mut last, *n));
        let series = Value::map([
            ("c", Int(decimals)),
            ("e", Int(decimals)),
            ("d", ints(deltas)),
        ]);
        let batch = with(&one(series), "n", Some(Int(4096)));
        let sent = calls.batch(&[NOW, 3.0], &batch.encode());
        assert_eq!(sent, Ok(vec![4096.0, 0.0, 0.0, 0.0]));
        let of_text = |n: &i64| {
            let text = format!("{n}e-{decimals}");
            text.parse::<f64>().expect("a number").to_bits()
        };
        let got = read(&mut calls, decimals as u8);
        let got = got.iter().map(|(_, v)| v.to_bits());
        assert!(got.eq(whole.iter().map(of_text)), "{decimals}");
    }
}

#[test]
fn every_form_of_a_batch_is_taken() {
    const MOST: i64 = 1 << 53;
    let rows = |rows: &[(i64, f64)]| -> Vec<(i64, f64)> {
        rows.iter().map(|&(t, v)| (T + t, v)).collect()
    };
    let batch = one(plain());
    let all = rows(&[(0, 5.0), (1000, 6.0), (2000, 4.0)]);
    let floats = Value::map([
        ("c", Int(0)),
        ("f", Array(vec![Float(0.1), Float(1e300)])),
        ("skip", ints([0])),
    ]);
    let single = one(with(&plain(), "d", Some(ints([7]))));
    let single = with(&with(&single, "n", Some(Int(1))), "dt", None);
    let most = MOST as f64;
    let cases = [
        (batch.clone(), all.clone()),
        (
            with(&batch, "dt", Some(ints([1, 499]))),
            rows(&[(0, 5.0), (1, 6.0), (500, 4.0)]),
        ),
        (
            with(&batch, "dt", Some(ints([1, WEEK - 1]))),
            rows(&[(0, 5.0), (1, 6.0), (WEEK, 4.0)]),
        ),
        // Keys of a later version.
        (with(&batch, "later", Some(Null)), all.clone()),
        (one(with(&plain(), "later", Some(Int(1)))), all.clone()),
        (one(with(&plain(), "skip", Some(ints([])))), all),
        (one(floats), rows(&[(1000, 0.1), (2000, 1e300)])),
        (
            one(with(&plain(), "d", Some(ints([MOST, 0, -2 * MOST])))),
            rows(&[(0, most), (1000, most), (2000, -most)]),
        ),
        (single.clone(), rows(&[(0, 7.0)])),
        (with(&single, "dt", Some(Int(9))), rows(&[(0, 7.0)])),
        (with(&single, "dt", Some(ints([]))), rows(&[(0, 7.0)])),
    ];
    for (batch, readings) in cases {
        let mut calls = calls();
        let sent = calls.batch(&[NOW, 3.0], &batch.encode());
        let kept = readings.len() as f64;
        assert_eq!(sent, Ok(vec![kept, 0.0, 0.0, 0.0]), "{batch:?}");
        assert_eq!(read(&mut calls, 0), readings, "{batch:?}");
    }
}

#[test]
fn times_of_another_age_are_left_out_and_counted() {
    let cases = [
        (-1000, 2.0, 1.0),
        (NOW as i64 + 599_000, 2.0, 1.0),
        (1 << 60, 0.0, 3.0),
    ];
    for (t, kept, wrong) in cases {
        let batch = with(&one(plain()), "t", Some(Int(t)));
        let sent = calls().batch(&[NOW, 3.0], &batch.encode());
        assert_eq!(sent, Ok(vec![kept, 0.0, wrong, 0.0]), "{t}");
    }
}

#[test]
fn what_is_no_batch_is_refused_whole() {
    let batch = one(plain());
    let set = |key, value| with(&batch, key, Some(value));
    let series = |key, value| one(with(&plain(), key, value));
    let floats = |value| with(&with(&plain(), "d", None), "f", Some(value));
    let skips = |values, skip| {
        let series = with(&plain(), "d", Some(values));
        one(with(&series, "skip", Some(skip)))
    };
    let many = |count| {
        let channel = |c| with(&plain(), "c", Some(Int(c)));
        Array((0..count).map(channel).collect())
    };
    let first = one(with(&plain(), "d", Some(ints([1]))));
    let two = one(with(&plain(), "d", Some(ints([1, 2]))));
    let most = with(&plain(), "d", Some(ints([0; 4096])));
    let most = one(with(&most, "skip", Some(ints([0]))));
    let cases = [
        // As many values as there are times, and not as there are rows.
        with(&first, "dt", None),
        with(&two, "dt", Some(ints([1]))),
        with(&most, "n", Some(Int(4097))),
        // A step of none, also where no row takes it.
        with(&with(&first, "n", Some(Int(1))), "dt", Some(Int(0))),
        // A millisecond more than a week.
        set("dt", ints([WEEK, 1])),
        set("dt", Int(WEEK)),
        Int(1),
        with(&batch, "v", None),
        with(&batch, "t", None),
        with(&batch, "n", None),
        with(&batch, "s", None),
        with(&batch, "dt", None),
        set("v", Value::text("1")),
        set("t", Float(1.0)),
        set("t", Int(i64::MAX)),
        set("n", Int(0)),
        set("n", Int(-1)),
        set("n", Int(2)),
        set("n", Int(4)),
        set("n", Int(4097)),
        set("n", Int(i64::MAX)),
        set("dt", Int(0)),
        set("dt", Int(-1000)),
        set("dt", ints([1])),
        set("dt", ints([1, 0])),
        set("dt", ints([1, 2, 3])),
        set("dt", Array(vec![Int(1), Null])),
        set("s", Array(vec![])),
        set("s", Array(vec![plain(), plain()])),
        set("s", Array(vec![plain(), Int(1)])),
        set("s", many(65)),
        series("c", None),
        series("c", Some(Int(-1))),
        series("c", Some(Int(64))),
        series("c", Some(Int(256))),
        series("d", None),
        series("d", Some(ints([]))),
        series("d", Some(Array(vec![Int(1), Int(1), Float(1.0)]))),
        series("d", Some(ints([(1 << 53) + 1, -9, 0]))),
        series("d", Some(ints([-(1 << 53), -1, 1]))),
        series("d", Some(ints([1, i64::MAX, 0]))),
        series("e", Some(Int(-1))),
        series("e", Some(Int(7))),
        series("e", Some(Null)),
        // Both forms of the values, whole numbers as floats, and decimals
        // of floats.
        series("f", Some(Array(vec![Float(1.0); 3]))),
        one(floats(Array(vec![Int(1); 3]))),
        one(with(&floats(Array(vec![Float(1.0); 3])), "e", Some(Int(1)))),
        // More values than rows; rows there are not; no row left; and rows
        // that do not rise.
        series("skip", Some(ints([0]))),
        series("skip", Some(Int(0))),
        skips(ints([1, 2]), ints([3])),
        skips(ints([1, 2]), ints([-1])),
        skips(ints([]), ints([0, 1, 2])),
        skips(ints([1]), ints([1, 0])),
        skips(ints([1, 2]), ints([1, 1])),
    ];
    for batch in cases {
        assert_eq!(refused(&batch), Refusal::Layout, "{batch:?}");
    }
    // All the channels there are.
    let sent = calls().batch(&[NOW, 3.0], &set("s", many(64)).encode());
    assert_eq!(sent, Ok(vec![192.0, 0.0, 0.0, 0.0]));

    // One of a later version is told so, whatever else it is.
    let later = Value::map([("v", Int(2))]);
    assert_eq!(refused(&later), Refusal::Version);
}

#[test]
fn bytes_that_are_not_one_value_are_refused() {
    let batch = one(plain()).encode();
    let twice = [batch.as_slice(), &batch].concat();
    let nan = [&b"\xa1\x61f\xfb"[..], &f64::NAN.to_be_bytes()].concat();
    let wrong = [&twice, &nan, &b"{\"v\":1}"[..], b"\xbf\xff"];
    for bytes in wrong
        .into_iter()
        .chain((0..batch.len()).map(|n| &batch[..n]))
    {
        let sent = calls().batch(&[NOW, 3.0], bytes);
        assert_eq!(sent, Err(Refusal::Cbor), "{bytes:x?}");
    }
    // The numbers beside the batch are the caller's.
    for input in [&[][..], &[NOW], &[NOW, 32_768.0], &[NOW, 0.5]] {
        assert_eq!(calls().batch(input, &batch), Err(Refusal::Input));
    }
}

#[test]
fn a_batch_with_any_byte_changed_is_taken_or_refused() {
    let skip = Value::map([
        ("c", Int(1)),
        ("e", Int(2)),
        ("d", ints([900, 1])),
        ("skip", ints([1])),
    ]);
    let batch = with(&one(plain()), "s", Some(Array(vec![plain(), skip]))).encode();
    let mut calls = calls();
    let (mut taken, mut refused) = (0, 0);
    for at in 0..batch.len() {
        for byte in 0..=255 {
            let mut batch = batch.clone();
            batch[at] = byte;
            match calls.batch(&[NOW, 3.0], &batch) {
                Ok(told) => {
                    assert_eq!(told.iter().sum::<f64>(), 5.0, "{told:?}");
                    taken += 1;
                }
                Err(Refusal::Cbor | Refusal::Version | Refusal::Layout) => refused += 1,
                Err(refusal) => panic!("{refusal:?}: byte {at} is {byte}"),
            }
        }
    }
    assert!(taken > batch.len() && refused > taken, "{taken} {refused}");
}
