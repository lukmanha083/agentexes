//! What a container may use of the host API (contract C2 §5), as its
//! manifest grants it: read once when the container starts, and asked at
//! each call.

use crate::cbor::Value;
use crate::manifest::{Manifest, covers};

/// The capabilities every container has, which a manifest does not list.
pub const ALWAYS: [&str; 5] = ["core", "time", "log", "random", "ipc"];

/// A mode of a pin, as a `gpio` grant names it: a bit of a set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Read its level.
    Input = 1,
    /// Drive it.
    Output = 2,
    /// Drive it low, or leave it to float.
    OpenDrain = 4,
    /// Be told of its edges.
    Watch = 8,
}

impl Mode {
    /// The mode a manifest calls `name`.
    pub fn named(name: &str) -> Option<Mode> {
        match name {
            "input" => Some(Mode::Input),
            "output" => Some(Mode::Output),
            "open_drain" => Some(Mode::OpenDrain),
            "watch" => Some(Mode::Watch),
            _ => None,
        }
    }
}

/// The grants of one container.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Grants {
    /// The capabilities its manifest lists.
    caps: Vec<String>,
    /// Whether it has a key-value store in flash, and one in RTC memory.
    kv: (bool, bool),
    /// Bytes its key-value store may hold, over all its keys.
    kv_bytes: u64,
    /// Each `gpio` grant: its pins, and the set of their modes.
    pins: Vec<(Vec<u8>, u8)>,
    /// The patterns of the topics it may publish on.
    publish: Vec<String>,
}

impl Grants {
    /// What `manifest` grants.
    pub fn of(manifest: &Manifest) -> Grants {
        let mut grants = Grants {
            kv_bytes: manifest.limits.kv_bytes,
            ..Grants::default()
        };
        let mut quota = 0u64;
        for capability in &manifest.capabilities {
            if !grants.caps.contains(&capability.cap) {
                grants.caps.push(capability.cap.clone());
            }
            match capability.cap.as_str() {
                "kv" => {
                    match capability.param("scope") {
                        Some(Value::Text(scope)) if scope == "rtc" => grants.kv.1 = true,
                        _ => grants.kv.0 = true,
                    }
                    // Of two grants the larger (C1 §7): one without a
                    // quota has the limit's.
                    quota = quota.max(match capability.param("quota") {
                        Some(Value::Int(quota)) => u64::try_from(*quota).unwrap_or(0),
                        _ => u64::MAX,
                    });
                }
                "gpio" => {
                    let numbers = match capability.param("pins") {
                        Some(Value::Array(pins)) => pins.as_slice(),
                        _ => &[],
                    };
                    let pins = numbers.iter().filter_map(|pin| match pin {
                        Value::Int(pin) => u8::try_from(*pin).ok(),
                        _ => None,
                    });
                    // Without `modes`, every mode.
                    let modes = match capability.param("modes") {
                        Some(Value::Array(modes)) => modes
                            .iter()
                            .filter_map(|mode| match mode {
                                Value::Text(name) => Mode::named(name),
                                _ => None,
                            })
                            .fold(0, |set, mode| set | mode as u8),
                        _ => 15,
                    };
                    grants.pins.push((pins.collect(), modes));
                }
                "cloud" => {
                    if let Some(Value::Array(topics)) = capability.param("publish") {
                        grants
                            .publish
                            .extend(topics.iter().filter_map(|topic| match topic {
                                Value::Text(topic) => Some(topic.clone()),
                                _ => None,
                            }));
                    }
                }
                _ => {}
            }
        }
        grants.kv_bytes = grants.kv_bytes.min(quota);
        grants
    }

    /// Whether the container may import `edge:<cap>@<n>`.
    pub fn has(&self, cap: &str) -> bool {
        ALWAYS.contains(&cap) || self.caps.iter().any(|granted| granted == cap)
    }

    /// Whether it has a key-value store in flash.
    pub fn kv_flash(&self) -> bool {
        self.kv.0
    }

    /// Whether it has a key-value store in RTC memory.
    pub fn kv_rtc(&self) -> bool {
        self.kv.1
    }

    /// Bytes its key-value store may hold.
    pub fn kv_bytes(&self) -> u64 {
        self.kv_bytes
    }

    /// Whether it may publish on `topic`.
    pub fn publishes(&self, topic: &str) -> bool {
        self.publish.iter().any(|pattern| covers(pattern, topic))
    }

    /// Whether it may use `pin` in `mode`.
    pub fn pin(&self, pin: u32, mode: Mode) -> bool {
        let granted = |(pins, modes): &(Vec<u8>, u8)| {
            modes & mode as u8 != 0 && pins.iter().any(|&p| u32::from(p) == pin)
        };
        self.pins.iter().any(granted)
    }
}
