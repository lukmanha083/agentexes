//! What is packed comes back to the bit, and wrong bytes are refused.

use timeseries_core::{
    Corrupt, Reading, decode_range, decode_summaries, encode, encode_summaries, summarize,
};

fn readings(values: &[f64], times: impl Fn(i64) -> i64) -> Vec<Reading> {
    let of = |(i, &v): (usize, &f64)| Reading {
        t: times(i as i64),
        v,
    };
    values.iter().enumerate().map(of).collect()
}

/// Holds every range of a block against the readings it was made of.
fn holds(readings: &[Reading]) {
    let block = encode(readings);
    let times: Vec<i64> = readings.iter().map(|r| r.t).collect();
    let ends = || {
        times
            .iter()
            .flat_map(|&t| [t.saturating_sub(1), t, t.saturating_add(1)])
    };
    for from in ends() {
        for to in ends() {
            let mut out = Vec::new();
            let past = decode_range(&block, from, to, &mut out).expect("a block");
            let bits = |r: &Reading| (r.t, r.v.to_bits());
            let asked = readings.iter().filter(|r| from <= r.t && r.t <= to);
            assert!(out.iter().map(bits).eq(asked.map(bits)), "{from}..={to}");
            assert_eq!(past, times.last().is_some_and(|&last| to <= last));
        }
    }
}

#[test]
fn every_value_comes_back_to_the_bit() {
    let whole = [0.0, 1.0, -1.0, 300.0, -8e15, 8e15];
    let decimal = [21.37, 21.38, -0.01, 0.1, 1e3, 0.3];
    let odd = [
        0.1 + 0.2,
        -0.0,
        0.0,
        f64::NAN,
        f64::INFINITY,
        f64::MIN_POSITIVE,
        f64::MAX,
        f64::MAX,
        1.0,
        f64::from_bits(0x7ff8_dead_beef_0001),
    ];
    for values in [&whole[..], &decimal, &odd, &[5.5]] {
        holds(&readings(values, |i| 1_700_000_000_000 + i * 1000));
        holds(&readings(values, |i| i * i * 977 - 50_000));
    }
    holds(&[
        Reading {
            t: i64::MIN,
            v: 1.0,
        },
        Reading {
            t: i64::MAX,
            v: 2.0,
        },
    ]);
    assert_eq!(decode_range(&encode(&[]), 0, 1, &mut Vec::new()), Ok(false));
}

#[test]
fn even_steps_of_time_take_no_bytes() {
    let readings = readings(&[20.0; 500], |i| i * 10_000);
    assert!(encode(&readings).len() < 520);
}

#[test]
fn wrong_bytes_give_no_panic() {
    let decimal = readings(&[21.37, 21.4, 21.5, 19.0], |i| i * i * 1000);
    let odd = readings(&[0.1 + 0.2, 1.0 / 3.0, 7.0, 7.0], |i| i * 1000);
    let summaries = encode_summaries(&summarize(&odd, 2000));
    for (packed, summary) in [
        (encode(&decimal), false),
        (encode(&odd), false),
        (summaries, true),
    ] {
        let read = |bytes: &[u8]| {
            if summary {
                decode_summaries(bytes, i64::MIN, i64::MAX, &mut Vec::new())
            } else {
                decode_range(bytes, i64::MIN, i64::MAX, &mut Vec::new()).map(|_| ())
            }
        };
        assert_eq!(read(&packed), Ok(()));
        for cut in 0..packed.len() {
            assert_eq!(read(&packed[..cut]), Err(Corrupt), "cut at {cut}");
        }
        for at in 0..packed.len() {
            for byte in 0..=255 {
                let mut wrong = packed.clone();
                wrong[at] = byte;
                let _ = read(&wrong);
            }
        }
    }
}

#[test]
fn summaries_are_of_their_step() {
    let readings = readings(&[3.0, 1.0, 2.5, 7.0], |i| i * 700 - 700);
    let summaries = summarize(&readings, 1000);
    let told: Vec<_> = summaries
        .iter()
        .map(|s| (s.t, s.count, s.min, s.max, s.sum))
        .collect();
    assert_eq!(
        told,
        [
            (-1000, 1, 3.0, 3.0, 3.0),
            (0, 2, 1.0, 2.5, 3.5),
            (1000, 1, 7.0, 7.0, 7.0)
        ]
    );
    let packed = encode_summaries(&summaries);
    let mut out = Vec::new();
    decode_summaries(&packed, i64::MIN, i64::MAX, &mut out).expect("summaries");
    assert_eq!(out, summaries);
    out.clear();
    decode_summaries(&packed, 0, 0, &mut out).expect("summaries");
    assert_eq!(out, summaries[1..2]);
}
