//! Both layouts give what arrived, before anything is timed.

use crate::layout::{Layout, Packed, Rows};
use crate::load::{DAY, HOUR, LOADS, Random, START};
use std::path::Path;

const DAYS: i64 = 3;

#[test]
fn both_layouts_give_what_arrived() {
    for load in &LOADS {
        let all = load.readings(DAYS);
        let memory = Path::new(":memory:");
        let mut rows = Rows::new(memory, 2000).expect("a database");
        let mut packed =
            Packed::new(memory, 2000, 128, load.devices, load.sensors.len()).expect("a database");
        crate::fill(load, &all, DAYS, &mut rows).expect("rows");
        crate::fill(load, &all, DAYS, &mut packed).expect("packed");
        let total: usize = all.iter().map(Vec::len).sum();
        assert_eq!(rows.written(), total);

        let end = START + DAYS * DAY;
        let mut random = Random(1);
        let holds = |layout: &dyn Layout, series: usize, from, to, since| {
            let mut out = Vec::new();
            layout.range(series, from, to, &mut out).expect("a range");
            let asked = all[series].iter().filter(|r| from <= r.t && r.t <= to);
            let asked: Vec<_> = asked.filter(|r| since <= r.t).copied().collect();
            out.retain(|r| since <= r.t);
            assert_eq!(out, asked, "{} {series} {from}..={to}", load.name);
        };
        for since in [START, START + DAY] {
            if since > START {
                assert!(packed.delete_before(since).expect("a delete") > 0);
                rows.delete_before(since).expect("a delete");
            }
            for i in 0..600 {
                let series = random.below(all.len() as i64) as usize;
                let length = [HOUR / 6, HOUR, DAY, DAYS * DAY][i % 4];
                // Also from before the first reading and past the last.
                let mut from = START - HOUR + random.below(DAYS * DAY);
                if i % 3 == 0 {
                    from = end - length;
                }
                // Also ends that are a reading's own time.
                if i % 5 == 0 {
                    from = all[series][random.below(all[series].len() as i64) as usize].t;
                }
                let to = from + length - 1;
                holds(&rows, series, from, to, since);
                for awake in [true, false] {
                    packed.awake = awake;
                    holds(&packed, series, from, to, since);
                }
            }
        }
    }
}
