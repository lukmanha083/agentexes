//! The made-up readings, and the order they arrive in.

use timeseries_core::Reading;

pub const MINUTE: i64 = 60_000;
pub const HOUR: i64 = 60 * MINUTE;
pub const DAY: i64 = 24 * HOUR;
/// Midnight, 1 November 2026.
pub const START: i64 = 1_793_491_200_000;
pub const DAYS: i64 = 30;
pub const END: i64 = START + DAYS * DAY;

/// Random numbers from a seed (SplitMix64).
pub struct Random(pub u64);

impl Random {
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    pub fn below(&mut self, n: i64) -> i64 {
        (self.next() % n as u64) as i64
    }

    fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }

    /// Noise around 0 with a deviation of `d`, near to a normal one.
    fn noise(&mut self, d: f64) -> f64 {
        ((0..12).map(|_| self.unit()).sum::<f64>() - 6.0) * d
    }
}

#[derive(Clone, Copy)]
pub enum Sensor {
    Temperature,
    Humidity,
    Pressure,
    Co2,
    Light,
    Battery,
    Signal,
    DewPoint,
    Weight,
}

/// Devices that are read and that sync on a beat.
pub struct Load {
    pub name: &'static str,
    /// Whether the pass mark is asked of it.
    pub counts: bool,
    pub devices: usize,
    pub sensors: &'static [Sensor],
    pub every: i64,
    pub sync: i64,
}

pub const LOADS: [Load; 3] = [
    Load {
        name: "Device",
        counts: true,
        devices: 1,
        sensors: &[
            Sensor::Temperature,
            Sensor::Humidity,
            Sensor::Pressure,
            Sensor::Co2,
            Sensor::Light,
            Sensor::Battery,
            Sensor::Signal,
            Sensor::DewPoint,
        ],
        every: 10_000,
        sync: 5 * MINUTE,
    },
    Load {
        name: "Site",
        counts: true,
        devices: 50,
        sensors: &[
            Sensor::Temperature,
            Sensor::Humidity,
            Sensor::Weight,
            Sensor::Battery,
        ],
        every: MINUTE,
        sync: 5 * MINUTE,
    },
    Load {
        name: "Awake",
        counts: false,
        devices: 1,
        sensors: &[
            Sensor::Temperature,
            Sensor::Humidity,
            Sensor::Pressure,
            Sensor::Co2,
        ],
        every: 10_000,
        sync: 10_000,
    },
];

fn in_steps(v: f64, per_unit: f64) -> f64 {
    (v * per_unit).round() / per_unit
}

/// What a sensor says over the whole time. The times of a device are
/// the same for all of its sensors: a beat, some milliseconds late.
/// One reading in 200 is missing.
fn series(sensor: Sensor, times: &[i64], random: &mut Random) -> Vec<Reading> {
    let (mut walk, mut load) = (0.0, 5000.0);
    let mut out = Vec::with_capacity(times.len());
    for &t in times {
        let day = (t - START) as f64 / DAY as f64;
        let sun = (day * std::f64::consts::TAU).sin();
        walk = walk * 0.9995 + random.noise(0.01);
        let warm = 21.0 + 4.0 * sun + walk;
        let damp = 55.0 - 10.0 * sun + 3.0 * walk;
        let v = match sensor {
            Sensor::Temperature => in_steps(warm + random.noise(0.03), 100.0),
            Sensor::Humidity => in_steps(damp + random.noise(0.1), 10.0),
            Sensor::Pressure => in_steps(1009.0 + 8.0 * walk + random.noise(0.1), 10.0),
            Sensor::Co2 => (600.0 + 150.0 * sun + 100.0 * walk + random.noise(8.0)).round(),
            Sensor::Light => (sun.max(0.0) * 20_000.0 * (1.0 + random.noise(0.1))).round(),
            Sensor::Battery => (4100.0 - 20.0 * day + random.noise(2.0)).round(),
            Sensor::Signal => (-62.0 + random.noise(3.0)).round(),
            Sensor::DewPoint => {
                let g = (damp / 100.0).ln() + 17.62 * warm / (243.12 + warm);
                243.12 * g / (17.62 - g)
            }
            Sensor::Weight => {
                // Goods are taken, and now and then put back.
                if random.below(200) == 0 {
                    load = 1000.0 + random.unit() * 8000.0;
                }
                (load + random.noise(1.0)).round()
            }
        };
        if random.below(200) != 0 {
            out.push(Reading { t, v });
        }
    }
    out
}

impl Load {
    /// Every series of so many days: those of the first device, then of
    /// the next.
    pub fn readings(&self, days: i64) -> Vec<Vec<Reading>> {
        let mut random = Random(2026);
        let mut all = Vec::new();
        for _ in 0..self.devices {
            let late = random.below(self.every - 20);
            let beats = days * DAY / self.every;
            let times: Vec<i64> = (0..beats)
                .map(|i| START + i * self.every + late + random.below(20))
                .collect();
            for &sensor in self.sensors {
                all.push(series(sensor, &times, &mut random));
            }
        }
        all
    }

    /// Calls `arrive` with the time of each sync, the device, and what
    /// is new of each of its series, in the order of time. A sync may
    /// have nothing new.
    pub fn arrivals<'a>(
        &self,
        all: &'a [Vec<Reading>],
        days: i64,
        mut arrive: impl FnMut(i64, usize, &[&'a [Reading]]),
    ) {
        let mut rest: Vec<&[Reading]> = all.iter().map(Vec::as_slice).collect();
        for beat in 1..=days * DAY / self.sync + 1 {
            for (device, rest) in rest.chunks_mut(self.sensors.len()).enumerate() {
                // The devices sync one after the other within the beat.
                let within = self.sync * device as i64 / self.devices as i64;
                let now = START + beat * self.sync + within;
                let new: Vec<&[Reading]> = rest
                    .iter_mut()
                    .map(|rest| {
                        let (new, later) = rest.split_at(rest.partition_point(|r| r.t < now));
                        *rest = later;
                        new
                    })
                    .collect();
                arrive(now, device, &new);
            }
        }
    }
}
