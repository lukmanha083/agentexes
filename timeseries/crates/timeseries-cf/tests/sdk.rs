//! The batch that a container writes with `edge/sdk`, read by what the
//! database reads it with (contract C6 §6.5.1).

#[allow(dead_code)]
#[path = "../../../../edge/sdk/src/batch.rs"]
mod batch;
#[allow(dead_code)]
#[path = "../../../../edge/sdk/src/cbor.rs"]
mod cbor;

use batch::{Batch, Channel};
use timeseries_cf::Calls;
use timeseries_sqlite::SqliteStore;

const START: i64 = 1_793_491_200_000;
const CHANNELS: [Channel; 2] = [
    Channel {
        number: 0,
        decimals: 2,
    },
    Channel {
        number: 63,
        decimals: 0,
    },
];

type Rows = Vec<(i64, [f64; 2])>;

fn write<const ROWS: usize>(batch: &Batch<2, ROWS>, start: i64) -> (Rows, usize) {
    let mut buf = [0; 4096];
    let length = batch.write(start, &mut buf).expect("room");
    let short = &mut [0; 4096][..length - 1];
    assert_eq!(batch.write(start, short), None);
    let encoded = &buf[..length];
    let tree = edge_core::cbor::decode(encoded, true)
        .expect("the one form")
        .0;
    assert_eq!(tree.encode(), encoded);
    let mut calls = Calls::new();
    let store = SqliteStore::open(":memory:").expect("a store");
    calls.open(store).expect("open");
    calls
        .batch(&[(START + 86_400_000) as f64, 3.0], encoded)
        .expect("a batch");
    let mut read = |channel| {
        let all = [3.0, channel, 0.0, 4e12, 1e5];
        calls.read(&all).expect("read")[1..].to_vec()
    };
    let (first, second) = (read(0.0), read(63.0));
    assert_eq!(first.len(), second.len());
    let pairs = first.as_chunks().0.iter().zip(second.as_chunks().0);
    let rows = pairs.map(|(&[t, a], &[also, b])| {
        assert_eq!(t, also);
        (t as i64, [a, b])
    });
    (rows.collect(), length)
}

#[test]
fn a_batch_is_what_the_database_reads() {
    let mut batch: Batch<2, 40> = Batch::new(CHANNELS);
    assert_eq!(batch.write(START, &mut [0; 99]), None);
    let mut right = Rows::new();
    let extremes = [i32::MAX, i32::MIN, 0, -1, 2137];
    for n in 0..40u64 {
        // Even steps up to the tenth row, and then uneven ones.
        let at = n * 1000 + n.saturating_sub(10) * n;
        let value = extremes[n as usize % 5];
        assert!(batch.add(at, [value, n as i32]));
        assert!(!batch.add(at, [0, 0]), "a time twice");
        right.push((START + at as i64, [f64::from(value) / 100.0, n as f64]));
        assert_eq!(write(&batch, START).0, right);
    }
    assert!(!batch.add(1_000_000, [0, 0]), "full");
    assert_eq!(batch.rows(), 40);
}

#[test]
fn even_rows_have_one_step() {
    let length = |late: u64| {
        let mut batch: Batch<2, 30> = Batch::new(CHANNELS);
        for n in 0..30 {
            batch.add(n * 10_000 + late * (n / 29), [2100 + n as i32, 55]);
        }
        write(&batch, START).1
    };
    // A step takes 3 bytes, and the array of 29 a head of 2.
    assert_eq!(length(1), length(0) + 28 * 3 + 2);
}

#[test]
fn no_time_comes_twice_when_the_clock_is_set_back() {
    let mut batch: Batch<2, 4> = Batch::new(CHANNELS);
    let mut last = 0;
    let mut start = START;
    for turn in 0..100u64 {
        for row in 0..3 {
            assert!(batch.add(turn * 3000 + row * 1000, [row as i32, 0]));
        }
        // Back by some seconds, and forward again.
        start += [0, -5000, 7000, -900][turn as usize % 4];
        let (rows, _) = write(&batch, start);
        // Written again, it is the same.
        assert_eq!(write(&batch, start).0, rows);
        for (t, _) in rows {
            assert!(t > last, "{t} after {last}");
            last = t;
        }
        batch.clear(start);
        assert_eq!(batch.rows(), 0);
    }
}
