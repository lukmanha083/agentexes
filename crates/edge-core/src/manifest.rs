//! The container manifest of contract C1: what a container says about
//! itself, as the device reads and enforces it. A manifest is refused as
//! a whole for any rule of C1 §11 it breaks, with the rule's number.
//!
//! The rules that need more than the manifest are checks of their own:
//! [`Manifest::check_host`] (V3, V4), [`Manifest::check_module`] (V5) and
//! [`Manifest::check_installed`] (V11, V12). V10, the signature, is
//! contract C5's.

use core::fmt;

use crate::cbor::{self, Value};
use crate::grants::{ALWAYS, Mode};
use crate::instance;
use crate::store::digest;

/// Most bytes of an encoded manifest (C1 §1).
pub const MAX_BYTES: usize = 4096;
/// Most values of a manifest, the nested ones counted (C1 §1): what
/// bounds the memory a device takes to read one.
pub const MAX_VALUES: usize = 512;
/// Most bytes of an encoded `config` (C1 §10).
pub const MAX_CONFIG: usize = 2048;
/// The manifest schema read here.
pub const SCHEMA: u64 = 1;
/// The least `stack` a manifest may ask for: less runs no function.
pub const MIN_STACK: u64 = 1024;

/// Why a manifest is refused: the rule of C1 §11, and what broke it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    /// The number of the rule: 2 for V2.
    pub rule: u8,
    /// What in the manifest broke it.
    pub why: String,
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "V{}: {}", self.rule, self.why)
    }
}

fn refuse<T>(rule: u8, why: impl Into<String>) -> Result<T, Refusal> {
    Err(Refusal {
        rule,
        why: why.into(),
    })
}

/// Whether `name` may name a container (C1 §2): 1 to 31 bytes, a
/// lower-case letter, then lower-case letters, digits and hyphens.
pub fn valid_name(name: &str) -> bool {
    let rest = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-';
    (1..=31).contains(&name.len())
        && name.as_bytes()[0].is_ascii_lowercase()
        && name.bytes().all(rest)
}

/// The trust level of a container (C1 §4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Trust {
    /// Third-party or user-supplied code.
    Untrusted,
    /// The device owner's own application containers.
    Trusted,
    /// The supervisor and the system services of the firmware.
    System,
}

impl Trust {
    /// The level as a manifest names it.
    pub fn name(self) -> &'static str {
        ["untrusted", "trusted", "system"][self as usize]
    }
}

/// The limits of a container (C1 §8), every one set: by the manifest, or
/// by the default of its trust level.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Bytes of linear memory of one instance.
    pub memory: u64,
    /// Bytes of WebAssembly stack.
    pub stack: u64,
    /// Bytes of the host's allocator for the module.
    pub host_heap: u64,
    /// Instances the container may run at once.
    pub instances: u64,
    /// Bytes queued for one instance.
    pub mailbox_bytes: u64,
    /// Messages queued for one instance.
    pub mailbox_count: u64,
    /// Bytes of one message.
    pub message_bytes: u64,
    /// Open handles of one instance.
    pub handles: u64,
    /// Instances one instance watches at once.
    pub watches: u64,
    /// Requests of one instance that are not yet answered.
    pub pending_calls: u64,
    /// Bytes of the container's keys and values in flash.
    pub kv_bytes: u64,
    /// Milliseconds an instance may compute without a call that waits.
    pub run_slice: u64,
    /// Share of the CPU in permille, over windows of 10 s.
    pub cpu_share: u64,
    /// Instructions between two `poll`s; [`Limits::NONE`] for no limit.
    pub instructions: u64,
}

/// The keys of `limits`, each with its default by trust level.
const LIMITS: [(&str, [u64; 3]); 14] = [
    ("memory", [16_384, 65_536, 262_144]),
    ("stack", [8_192, 16_384, 32_768]),
    ("host_heap", [8_192, 16_384, 32_768]),
    ("instances", [1, 4, 8]),
    ("mailbox_bytes", [16_384, 32_768, 65_536]),
    ("mailbox_count", [32, 64, 256]),
    ("message_bytes", [4_096, 8_192, 65_536]),
    ("handles", [16, 64, 256]),
    ("watches", [16, 64, 256]),
    ("pending_calls", [16, 64, 256]),
    ("kv_bytes", [4_096, 32_768, 131_072]),
    ("run_slice", [2_000, 5_000, 10_000]),
    ("cpu_share", [200, 500, 1_000]),
    ("instructions", [2_000_000, Limits::NONE, Limits::NONE]),
];

impl Limits {
    /// The value of a limit that is none.
    pub const NONE: u64 = u64::MAX;

    /// The defaults of a trust level.
    pub fn of(trust: Trust) -> Limits {
        let mut limits = Limits {
            memory: 0,
            stack: 0,
            host_heap: 0,
            instances: 0,
            mailbox_bytes: 0,
            mailbox_count: 0,
            message_bytes: 0,
            handles: 0,
            watches: 0,
            pending_calls: 0,
            kv_bytes: 0,
            run_slice: 0,
            cpu_share: 0,
            instructions: 0,
        };
        for (key, defaults) in LIMITS {
            if let Some(limit) = limits.limit(key) {
                *limit = defaults[trust as usize];
            }
        }
        limits
    }

    fn limit(&mut self, key: &str) -> Option<&mut u64> {
        Some(match key {
            "memory" => &mut self.memory,
            "stack" => &mut self.stack,
            "host_heap" => &mut self.host_heap,
            "instances" => &mut self.instances,
            "mailbox_bytes" => &mut self.mailbox_bytes,
            "mailbox_count" => &mut self.mailbox_count,
            "message_bytes" => &mut self.message_bytes,
            "handles" => &mut self.handles,
            "watches" => &mut self.watches,
            "pending_calls" => &mut self.pending_calls,
            "kv_bytes" => &mut self.kv_bytes,
            "run_slice" => &mut self.run_slice,
            "cpu_share" => &mut self.cpu_share,
            "instructions" => &mut self.instructions,
            _ => return None,
        })
    }

    /// The limits a running instance is held to.
    pub fn instance(&self) -> instance::Limits {
        let narrow = |limit: u64| u32::try_from(limit).unwrap_or(u32::MAX);
        instance::Limits {
            memory: narrow(self.memory),
            stack: narrow(self.stack),
            handles: narrow(self.handles),
            run_slice_ms: narrow(self.run_slice),
        }
    }
}

/// How the module is to be run (C1 §3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Format {
    /// WebAssembly bytecode, for the interpreter.
    Wasm,
    /// A file of WAMR's ahead-of-time compiler.
    Aot {
        /// The target it was compiled for.
        target: String,
        /// The version of the file format.
        version: u64,
        /// Whether it runs in place from flash.
        xip: bool,
    },
}

/// The module a manifest names (C1 §3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Module {
    /// SHA-256 of the module file.
    pub digest: [u8; 32],
    /// Bytes of the module file.
    pub size: u64,
    /// How it is to be run.
    pub format: Format,
}

/// What starts a container that is not critical (C1 §5).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Trigger {
    /// Every boot of the device.
    Boot,
    /// Once, after it is installed or updated.
    Install,
    /// A time after it last ended.
    Interval {
        /// Milliseconds after it ended.
        period: u64,
        /// Milliseconds after a boot for the first run.
        delay: u64,
    },
    /// A pin reaching a level.
    Gpio {
        /// The pin.
        pin: u64,
        /// Whether the level is high.
        high: bool,
    },
    /// A touch pad being touched.
    Touch {
        /// The pin of the pad.
        pin: u64,
        /// The threshold, if the manifest sets one.
        threshold: Option<u64>,
    },
    /// A message from the cloud on a topic.
    Cloud {
        /// The topic.
        topic: String,
    },
    /// Another container asking for a service this one provides.
    Service {
        /// The interface.
        uuid: [u8; 16],
    },
}

/// When the supervisor runs the container (C1 §5).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Start {
    /// Runs at all times from boot.
    pub critical: bool,
    /// Does not keep the device awake.
    pub background: bool,
    /// The runlevel from which it runs: 1 critical, 2 priority, 3 normal.
    pub runlevel: u8,
    /// What starts it; empty for a critical container.
    pub triggers: Vec<Trigger>,
}

impl Start {
    /// Whether the container is started at a boot of the device.
    pub fn at_boot(&self) -> bool {
        self.critical || self.triggers.contains(&Trigger::Boot)
    }

    /// Whether the container is started when it is installed.
    pub fn at_install(&self) -> bool {
        self.critical || self.triggers.contains(&Trigger::Install)
    }
}

/// When a container that ended is started again (C1 §6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Policy {
    /// At its next trigger.
    Never,
    /// After a failure.
    OnFailure,
    /// After a failure and after a clean exit.
    Always,
}

/// What follows when the failures allowed are passed (C1 §6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Escalate {
    /// The container stays failed.
    Stop,
    /// The device restarts.
    Reboot,
    /// The device restarts in safe mode.
    SafeMode,
}

/// What the supervisor does when the container fails (C1 §6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Restart {
    /// When it is started again.
    pub policy: Policy,
    /// Milliseconds before the first restart.
    pub backoff: u64,
    /// Milliseconds the delay doubles up to.
    pub backoff_max: u64,
    /// Failures allowed within the window.
    pub max_failures: u8,
    /// Milliseconds of the window failures are counted in.
    pub window: u64,
    /// What follows when they are passed.
    pub escalate: Escalate,
}

/// One grant of an import module of C2, with what narrows it (C1 §7).
#[derive(Debug, Clone, PartialEq)]
pub struct Capability {
    /// The capability: `gpio`, `kv`, `net`, …
    pub cap: String,
    /// Its parameters, by name.
    pub params: Vec<(String, Value)>,
}

impl Capability {
    /// The parameter `name`, if the grant has it.
    pub fn param(&self, name: &str) -> Option<&Value> {
        self.params
            .iter()
            .find_map(|(key, value)| (key == name).then_some(value))
    }
}

/// A service the container provides (C1 §9).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Provide {
    /// The interface.
    pub uuid: [u8; 16],
    /// The major version provided.
    pub major: u64,
    /// The minor version provided.
    pub minor: u64,
    /// The name of the implementation.
    pub name: String,
    /// Its priority among providers, 0 to 255.
    pub priority: u8,
    /// Its tags.
    pub tags: Vec<String>,
    /// Requests it is given at once.
    pub concurrency: u64,
    /// Requests queued beyond that.
    pub queue: u64,
}

/// A service the container uses (C1 §9).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Consume {
    /// The interface.
    pub uuid: [u8; 16],
    /// The major version used.
    pub major: u64,
    /// The least minor version it needs.
    pub min_minor: u64,
    /// The container that must provide it, if only one may.
    pub provider: Option<[u8; 16]>,
}

/// A blob installed beside the module (C1 §10).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asset {
    /// Its name.
    pub name: String,
    /// SHA-256 of it.
    pub digest: [u8; 32],
    /// Its bytes.
    pub size: u64,
}

/// A manifest that passed the rules of C1 §11 that a manifest can break
/// by itself, with every default filled in.
#[derive(Debug, Clone, PartialEq)]
pub struct Manifest {
    /// The container's name, unique on a device.
    pub name: String,
    /// The container's identity, the same for all its versions.
    pub id: [u8; 16],
    /// Its version, for people.
    pub version: String,
    /// Its version, for the device: never lower than the installed one's.
    pub seq: u64,
    /// The runtime ABI it was built for: major and minor.
    pub runtime_abi: (u64, u64),
    /// The code it runs.
    pub module: Module,
    /// Its trust level.
    pub trust: Trust,
    /// When it runs.
    pub start: Start,
    /// What happens when it fails.
    pub restart: Restart,
    /// What it may touch.
    pub capabilities: Vec<Capability>,
    /// How much it may use.
    pub limits: Limits,
    /// The services it provides.
    pub provides: Vec<Provide>,
    /// The services it uses.
    pub consumes: Vec<Consume>,
    /// Its arguments.
    pub args: Vec<String>,
    /// Its configuration: a map, empty if the manifest has none.
    pub config: Value,
    /// The blobs installed beside its module.
    pub assets: Vec<Asset>,
}

/// The entries of one map of the manifest, each to be taken once: what is
/// left at the end is a key the contract does not define.
struct Fields<'a> {
    /// Where in the manifest the map is, for messages: `start`.
    at: String,
    entries: Vec<(&'a str, &'a Value)>,
}

impl<'a> Fields<'a> {
    fn of(value: &'a Value, at: &str) -> Result<Fields<'a>, Refusal> {
        let Value::Map(map) = value else {
            return refuse(2, format!("`{at}` is not a map"));
        };
        let mut entries = Vec::new();
        for (key, value) in map {
            let Value::Text(key) = key else {
                return refuse(2, format!("`{at}` has a key that is not text"));
            };
            entries.push((key.as_str(), value));
        }
        Ok(Fields {
            at: at.to_string(),
            entries,
        })
    }

    fn path(&self, key: &str) -> String {
        match self.at.as_str() {
            "" => key.to_string(),
            at => format!("{at}.{key}"),
        }
    }

    fn take(&mut self, key: &str) -> Option<&'a Value> {
        let at = self.entries.iter().position(|(k, _)| *k == key)?;
        Some(self.entries.swap_remove(at).1)
    }

    fn need(&mut self, key: &str) -> Result<&'a Value, Refusal> {
        match self.take(key) {
            Some(value) => Ok(value),
            None => refuse(2, format!("`{}` is missing", self.path(key))),
        }
    }

    /// An integer from `least` to `most`, if the key is there.
    fn int(&mut self, key: &str, least: u64, most: u64) -> Result<Option<u64>, Refusal> {
        let Some(value) = self.take(key) else {
            return Ok(None);
        };
        match value {
            Value::Int(n) if u64::try_from(*n).is_ok_and(|n| (least..=most).contains(&n)) => {
                Ok(Some(*n as u64))
            }
            Value::Int(_) if most == u64::MAX => {
                refuse(2, format!("`{}` is less than {least}", self.path(key)))
            }
            Value::Int(_) => refuse(
                2,
                format!("`{}` is not from {least} to {most}", self.path(key)),
            ),
            _ => refuse(2, format!("`{}` is not an integer", self.path(key))),
        }
    }

    fn need_int(&mut self, key: &str, least: u64, most: u64) -> Result<u64, Refusal> {
        match self.int(key, least, most)? {
            Some(n) => Ok(n),
            None => refuse(2, format!("`{}` is missing", self.path(key))),
        }
    }

    fn bool(&mut self, key: &str) -> Result<bool, Refusal> {
        match self.take(key) {
            None => Ok(false),
            Some(Value::Bool(value)) => Ok(*value),
            Some(_) => refuse(2, format!("`{}` is not a bool", self.path(key))),
        }
    }

    /// A text of `least` to `most` bytes, if the key is there.
    fn text(&mut self, key: &str, least: usize, most: usize) -> Result<Option<&'a str>, Refusal> {
        match self.take(key) {
            None => Ok(None),
            Some(Value::Text(text)) if (least..=most).contains(&text.len()) => Ok(Some(text)),
            Some(Value::Text(_)) => refuse(
                2,
                format!("`{}` is not of {least} to {most} bytes", self.path(key)),
            ),
            Some(_) => refuse(2, format!("`{}` is not text", self.path(key))),
        }
    }

    fn need_text(&mut self, key: &str, most: usize) -> Result<&'a str, Refusal> {
        match self.text(key, 1, most)? {
            Some(text) => Ok(text),
            None => refuse(2, format!("`{}` is missing", self.path(key))),
        }
    }

    /// One of `names`, by its place among them, if the key is there.
    fn one_of(&mut self, key: &str, names: &[&str]) -> Result<Option<usize>, Refusal> {
        let Some(text) = self.text(key, 1, 31)? else {
            return Ok(None);
        };
        match names.iter().position(|name| *name == text) {
            Some(at) => Ok(Some(at)),
            None => refuse(
                2,
                format!("`{}` is `{text}`, not one of {names:?}", self.path(key)),
            ),
        }
    }

    fn bytes<const N: usize>(&mut self, key: &str) -> Result<Option<[u8; N]>, Refusal> {
        match self.take(key) {
            None => Ok(None),
            Some(Value::Bytes(bytes)) => match <[u8; N]>::try_from(bytes.as_slice()) {
                Ok(bytes) => Ok(Some(bytes)),
                Err(_) => refuse(2, format!("`{}` is not {N} bytes", self.path(key))),
            },
            Some(_) => refuse(2, format!("`{}` is not bytes", self.path(key))),
        }
    }

    fn need_bytes<const N: usize>(&mut self, key: &str) -> Result<[u8; N], Refusal> {
        match self.bytes(key)? {
            Some(bytes) => Ok(bytes),
            None => refuse(2, format!("`{}` is missing", self.path(key))),
        }
    }

    /// The entries of a list of at most `most`; none if the key is absent.
    fn list(&mut self, key: &str, most: usize) -> Result<&'a [Value], Refusal> {
        match self.take(key) {
            None => Ok(&[]),
            Some(Value::Array(list)) if list.len() <= most => Ok(list),
            Some(Value::Array(_)) => refuse(
                2,
                format!("`{}` has more than {most} entries", self.path(key)),
            ),
            Some(_) => refuse(2, format!("`{}` is not a list", self.path(key))),
        }
    }

    /// A list of texts, each of at most `bytes` bytes.
    fn texts(&mut self, key: &str, most: usize, bytes: usize) -> Result<Vec<String>, Refusal> {
        let path = self.path(key);
        self.list(key, most)?
            .iter()
            .map(|value| match value {
                Value::Text(text) if text.len() <= bytes => Ok(text.clone()),
                _ => refuse(
                    2,
                    format!("`{path}` has an entry that is not a text of at most {bytes} bytes"),
                ),
            })
            .collect()
    }

    /// Nothing may be left: a key that is, the contract does not define.
    fn done(self) -> Result<(), Refusal> {
        match self.entries.first() {
            None => Ok(()),
            Some((key, _)) => refuse(
                2,
                format!("`{}` is not a key of a manifest", self.path(key)),
            ),
        }
    }
}

/// Whether `version` is a version of SemVer 2.0.
fn semver(version: &str) -> bool {
    let (rest, build) = match version.split_once('+') {
        Some((rest, build)) => (rest, Some(build)),
        None => (version, None),
    };
    let (core, pre) = match rest.split_once('-') {
        Some((core, pre)) => (core, Some(pre)),
        None => (rest, None),
    };
    let number = |part: &str| {
        !part.is_empty()
            && part.bytes().all(|b| b.is_ascii_digit())
            && (part == "0" || !part.starts_with('0'))
    };
    let identifiers = |text: &str, numbers: bool| {
        text.split('.').all(|part| {
            !part.is_empty()
                && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                && (!numbers || !part.bytes().all(|b| b.is_ascii_digit()) || number(part))
        })
    };
    core.split('.').count() == 3
        && core.split('.').all(number)
        && pre.is_none_or(|pre| identifiers(pre, true))
        && build.is_none_or(|build| identifiers(build, false))
}

/// Whether the topic pattern `pattern` covers `topic`: `+` is one level
/// and a last `#` the rest (C2 §5.3).
pub(crate) fn covers(pattern: &str, topic: &str) -> bool {
    let (mut pattern, mut topic) = (pattern.split('/'), topic.split('/'));
    loop {
        match (pattern.next(), topic.next()) {
            (Some("#"), _) => return pattern.next().is_none(),
            (Some("+"), Some(_)) => {}
            (Some(p), Some(t)) if p == t => {}
            (None, None) => return true,
            _ => return false,
        }
    }
}

/// The capabilities a manifest may list, each with the least trust that
/// may have it and the parameters it takes (C2 §5.3).
const CAPABILITIES: [(&str, Trust, &[&str]); 22] = [
    ("kv", Trust::Untrusted, &["scope", "quota"]),
    ("gpio", Trust::Untrusted, &["pins", "modes"]),
    ("touch", Trust::Untrusted, &["pins"]),
    ("i2c", Trust::Untrusted, &["bus", "addresses"]),
    ("spi", Trust::Trusted, &["bus", "cs"]),
    ("uart", Trust::Trusted, &["port"]),
    ("adc", Trust::Untrusted, &["channels"]),
    ("pwm", Trust::Untrusted, &["pins"]),
    ("rmt", Trust::Untrusted, &["pins", "directions"]),
    ("pcnt", Trust::Untrusted, &["pins"]),
    ("onewire", Trust::Untrusted, &["pins"]),
    ("i2s", Trust::Trusted, &["port", "pins"]),
    ("net", Trust::Trusted, &["tcp_out", "udp", "tls"]),
    ("espnow", Trust::Trusted, &["ports", "broadcast"]),
    ("cloud", Trust::Untrusted, &["publish", "subscribe"]),
    (
        "mqtt",
        Trust::Untrusted,
        &["brokers", "publish", "subscribe"],
    ),
    ("watchdog", Trust::Untrusted, &["dogs"]),
    ("sys", Trust::System, &[]),
    ("sleep", Trust::System, &[]),
    ("power", Trust::System, &[]),
    ("containers", Trust::System, &[]),
    ("firmware", Trust::System, &[]),
];

/// What the device a manifest is checked for can run.
#[derive(Debug, Clone, Copy)]
pub struct Host<'a> {
    /// Its runtime ABI: major and minor.
    pub abi: (u64, u64),
    /// The target and file version of the ahead-of-time files it runs, if
    /// it runs any.
    pub aot: Option<(&'a str, u64)>,
    /// The pins it lets untrusted code have (C2 §5.3), if that is known.
    pub untrusted_pins: Option<&'a [u8]>,
}

impl Manifest {
    /// Reads and checks a manifest as the device has it: one CBOR map in
    /// its deterministic encoding (C1 §1). Checks V1, V2 and V6 to V9.
    pub fn decode(bytes: &[u8]) -> Result<Manifest, Refusal> {
        if bytes.len() > MAX_BYTES {
            return refuse(1, format!("it is {} bytes, over {MAX_BYTES}", bytes.len()));
        }
        let value = match cbor::decode_within(bytes, true, MAX_VALUES) {
            Ok((value, taken)) if taken == bytes.len() => value,
            Ok(_) => return refuse(1, "bytes follow it"),
            Err(e) => return refuse(1, e.to_string()),
        };
        if !matches!(value, Value::Map(_)) {
            return refuse(1, "it is not a map");
        }
        let mut top = Fields::of(&value, "")?;

        if top.need_int("schema", 0, u64::MAX)? != SCHEMA {
            return refuse(2, format!("`schema` is not {SCHEMA}"));
        }
        let name = top.need_text("name", 31)?;
        if !valid_name(name) {
            return refuse(
                2,
                "`name` is not a lower-case letter, then lower-case letters, digits and hyphens",
            );
        }
        let id = top.need_bytes("id")?;
        let version = top.need_text("version", 32)?;
        if !semver(version) {
            return refuse(
                2,
                format!("`version` is `{version}`, not a version of SemVer 2.0"),
            );
        }
        let seq = top.need_int("seq", 1, i64::MAX as u64)?;
        let runtime_abi = match top.need("runtime_abi")? {
            Value::Array(pair) => match pair.as_slice() {
                [Value::Int(major), Value::Int(minor)] if *major >= 0 && *minor >= 0 => {
                    (*major as u64, *minor as u64)
                }
                _ => return refuse(2, "`runtime_abi` is not [major, minor]"),
            },
            _ => return refuse(2, "`runtime_abi` is not [major, minor]"),
        };
        let module = module(top.need("module")?)?;
        let trust = match top.one_of("trust", &["untrusted", "trusted", "system"])? {
            Some(0) => Trust::Untrusted,
            Some(1) => Trust::Trusted,
            Some(_) => Trust::System,
            None => return refuse(2, "`trust` is missing"),
        };

        let limits = limits(top.take("limits"), trust)?;
        let capabilities = capabilities(top.list("capabilities", 64)?, trust, &limits)?;
        let (provides, consumes) = services(top.take("services"), trust)?;
        let start = start(top.take("start"), &capabilities, &provides)?;
        let restart = restart(top.take("restart"), start.critical, trust)?;

        let args = top.texts("args", 16, MAX_BYTES)?;
        let config = match top.take("config") {
            None => Value::Map(Vec::new()),
            Some(config @ Value::Map(_)) if config.encode().len() <= MAX_CONFIG => config.clone(),
            Some(Value::Map(_)) => {
                return refuse(2, format!("`config` is over {MAX_CONFIG} bytes"));
            }
            Some(_) => return refuse(2, "`config` is not a map"),
        };
        let mut assets = Vec::new();
        for asset in top.list("assets", 64)? {
            let mut fields = Fields::of(asset, "assets")?;
            let name = fields.need_text("name", 31)?.to_string();
            if assets.iter().any(|other: &Asset| other.name == name) {
                return refuse(2, format!("`assets` has `{name}` twice"));
            }
            assets.push(Asset {
                name,
                digest: fields.need_bytes("digest")?,
                size: fields.need_int("size", 0, u32::MAX.into())?,
            });
            fields.done()?;
        }
        // Extensions: kept and signed with the rest, and not read.
        if !matches!(top.take("x"), None | Some(Value::Map(_))) {
            return refuse(2, "`x` is not a map");
        }
        top.done()?;

        Ok(Manifest {
            name: name.to_string(),
            id,
            version: version.to_string(),
            seq,
            runtime_abi,
            module,
            trust,
            start,
            restart,
            capabilities,
            limits,
            provides,
            consumes,
            args,
            config,
            assets,
        })
    }

    /// V3 and V4: whether `host` runs what the manifest was built for.
    pub fn check_host(&self, host: Host<'_>) -> Result<(), Refusal> {
        if let (Trust::Untrusted, Some(free)) = (self.trust, host.untrusted_pins) {
            for capability in &self.capabilities {
                let Some(Value::Array(pins)) = capability.param("pins") else {
                    continue;
                };
                let taken = pins.iter().find_map(|pin| match pin {
                    Value::Int(pin) if !free.iter().any(|&f| i64::from(f) == *pin) => Some(pin),
                    _ => None,
                });
                if let Some(pin) = taken {
                    return refuse(
                        6,
                        format!(
                            "pin {pin} of the capability `{}` is not one this device lets an untrusted container have",
                            capability.cap
                        ),
                    );
                }
            }
        }
        let (major, minor) = self.runtime_abi;
        if major != host.abi.0 || minor > host.abi.1 {
            return refuse(
                3,
                format!(
                    "it was built for runtime ABI {major}.{minor} and this device has {}.{}",
                    host.abi.0, host.abi.1
                ),
            );
        }
        match (&self.module.format, host.aot) {
            (Format::Wasm, _) => Ok(()),
            (Format::Aot { .. }, None) => refuse(4, "this device runs no ahead-of-time files"),
            (
                Format::Aot {
                    target, version, ..
                },
                Some((ours, readable)),
            ) if target != ours || *version != readable => refuse(
                4,
                format!(
                    "its module is for `{target}`, file version {version}, and this device runs `{ours}`, version {readable}"
                ),
            ),
            (Format::Aot { .. }, Some(_)) => Ok(()),
        }
    }

    /// V6, for the module: whether the manifest grants every capability
    /// the module imports a function of (C2 §5.1). `imported` are the
    /// names between `edge:` and `@` of its import modules.
    pub fn check_imports<'a>(
        &self,
        imported: impl IntoIterator<Item = &'a str>,
    ) -> Result<(), Refusal> {
        let granted =
            |cap: &str| ALWAYS.contains(&cap) || self.capabilities.iter().any(|c| c.cap == cap);
        match imported.into_iter().find(|cap| !granted(cap)) {
            Some(cap) => refuse(
                6,
                format!(
                    "its module imports `edge:{cap}`, and the manifest does not grant the capability `{cap}`"
                ),
            ),
            None => Ok(()),
        }
    }

    /// V10, where nothing is signed: whether the container may be
    /// installed on the word of whoever holds a device's token. A
    /// `system` container is signed with the firmware key (C1 §4).
    pub fn check_unsigned(&self) -> Result<(), Refusal> {
        match self.trust {
            Trust::System => refuse(
                10,
                "a `system` container is signed with the firmware key, which the development channel does not carry",
            ),
            _ => Ok(()),
        }
    }

    /// V5: whether `module` is the module the manifest names.
    pub fn check_module(&self, module: &[u8]) -> Result<(), Refusal> {
        if module.len() as u64 != self.module.size {
            return refuse(
                5,
                format!(
                    "it names a module of {} bytes and this one has {}",
                    self.module.size,
                    module.len()
                ),
            );
        }
        if digest(module) != self.module.digest {
            return refuse(5, "the module is not the one whose digest it names");
        }
        Ok(())
    }

    /// V11 and V12: whether the container may be installed beside those
    /// that are, each given by its name, identity and `seq`. One with the
    /// same identity is the version it replaces.
    pub fn check_installed<'a>(
        &self,
        installed: impl IntoIterator<Item = (&'a str, [u8; 16], u64)>,
        allow_downgrade: bool,
    ) -> Result<(), Refusal> {
        for (name, id, seq) in installed {
            match (name == self.name, id == self.id) {
                (true, true) if seq > self.seq && !allow_downgrade => {
                    return refuse(
                        11,
                        format!(
                            "its `seq` is {} and the installed version's is {seq}",
                            self.seq
                        ),
                    );
                }
                (true, false) => {
                    return refuse(12, format!("another container is installed as `{name}`"));
                }
                (false, true) => {
                    return refuse(
                        12,
                        format!("its `id` is that of the installed container `{name}`"),
                    );
                }
                _ => {}
            }
        }
        Ok(())
    }
}

fn module(value: &Value) -> Result<Module, Refusal> {
    let mut fields = Fields::of(value, "module")?;
    let digest = fields.need_bytes("digest")?;
    let size = fields.need_int("size", 1, u32::MAX.into())?;
    let format = match fields.one_of("format", &["wasm", "aot"])? {
        Some(0) => Format::Wasm,
        Some(_) => Format::Aot {
            target: fields.need_text("target", 31)?.to_string(),
            version: fields.need_int("aot_version", 0, u32::MAX.into())?,
            xip: fields.bool("xip")?,
        },
        None => return refuse(2, "`module.format` is missing"),
    };
    fields.done()?;
    Ok(Module {
        digest,
        size,
        format,
    })
}

/// The limits of a manifest of `trust` (C1 §8). V9: one may be raised to
/// the default of the next trust level at most.
fn limits(value: Option<&Value>, trust: Trust) -> Result<Limits, Refusal> {
    let mut limits = Limits::of(trust);
    let Some(value) = value else {
        return Ok(limits);
    };
    let most = match trust {
        Trust::Untrusted => Some(Limits::of(Trust::Trusted)),
        Trust::Trusted => Some(Limits::of(Trust::System)),
        Trust::System => None,
    };
    let mut fields = Fields::of(value, "limits")?;
    for (key, _) in LIMITS {
        let least = if key == "stack" { MIN_STACK } else { 1 };
        let Some(asked) = fields.int(key, least, i64::MAX as u64)? else {
            continue;
        };
        let most = most.and_then(|mut most| most.limit(key).copied());
        if let Some(most) = most.filter(|most| asked > *most) {
            return refuse(
                9,
                format!(
                    "`limits.{key}` is {asked}, over the {most} a container of trust `{}` may ask for",
                    trust.name()
                ),
            );
        }
        if key == "cpu_share" && asked > 1000 {
            return refuse(2, "`limits.cpu_share` is over 1000 permille");
        }
        if let Some(limit) = limits.limit(key) {
            *limit = asked;
        }
    }
    fields.done()?;
    Ok(limits)
}

/// The integers of the list parameter `name` of the grants of `cap`.
fn granted(capabilities: &[Capability], cap: &str, name: &str) -> Vec<i64> {
    capabilities
        .iter()
        .filter(|capability| capability.cap == cap)
        .filter_map(|capability| match capability.param(name) {
            Some(Value::Array(list)) => Some(list),
            _ => None,
        })
        .flatten()
        .filter_map(|value| match value {
            Value::Int(n) => Some(*n),
            _ => None,
        })
        .collect()
}

/// The grants of a manifest of `trust` (C1 §7). V6: a capability or a
/// parameter the trust level does not allow.
fn capabilities(list: &[Value], trust: Trust, limits: &Limits) -> Result<Vec<Capability>, Refusal> {
    let mut capabilities = Vec::new();
    for entry in list {
        let mut fields = Fields::of(entry, "capabilities")?;
        let cap = fields.need_text("cap", 15)?;
        if ALWAYS.contains(&cap) {
            return refuse(
                2,
                format!("the capability `{cap}` is every container's and is not listed"),
            );
        }
        let Some((_, least, names)) = CAPABILITIES.iter().find(|(name, ..)| *name == cap) else {
            return refuse(2, format!("`{cap}` is not a capability"));
        };
        if trust < *least {
            return refuse(
                6,
                format!(
                    "the capability `{cap}` is not for a container of trust `{}`",
                    trust.name()
                ),
            );
        }
        let at = format!("capabilities.{cap}");
        let mut params = Vec::new();
        for name in *names {
            let Some(value) = fields.take(name) else {
                continue;
            };
            // Lists of pins and the like are of integers; what else a
            // parameter may hold, its capability's module checks (C2 §6).
            let whole = |value: &Value| matches!(value, Value::Int(n) if *n >= 0);
            let ok = match *name {
                "pins" | "cs" | "addresses" | "channels" | "ports" | "udp" => {
                    matches!(value, Value::Array(list) if list.len() <= 64 && list.iter().all(whole))
                }
                "bus" | "port" | "dogs" | "quota" => whole(value),
                "tls" | "broadcast" => matches!(value, Value::Bool(_)),
                "scope" => {
                    matches!(value, Value::Text(scope) if scope == "rtc" || scope == "flash")
                }
                "modes" => matches!(value, Value::Array(list) if list.len() <= 4
                    && list.iter().all(|v| matches!(v, Value::Text(name) if Mode::named(name).is_some()))),
                _ => matches!(value, Value::Array(list)
                    if list.len() <= 64 && list.iter().all(|v| matches!(v, Value::Text(_)))),
            };
            if !ok {
                return refuse(2, format!("`{at}.{name}` is not what that parameter takes"));
            }
            params.push((name.to_string(), value.clone()));
        }
        fields.at = at.clone();
        fields.done()?;
        let capability = Capability {
            cap: cap.to_string(),
            params,
        };
        let int = |name: &str| match capability.param(name) {
            Some(Value::Int(n)) => Some(*n as u64),
            _ => None,
        };
        match cap {
            "watchdog" => {
                let most = match trust {
                    Trust::Untrusted => 1,
                    Trust::Trusted => 4,
                    Trust::System => u64::MAX,
                };
                if int("dogs").is_some_and(|dogs| dogs > most) {
                    return refuse(6, format!("`{at}.dogs` is over {most}"));
                }
            }
            "kv" if trust == Trust::Untrusted => {
                if !matches!(capability.param("scope"), Some(Value::Text(scope)) if scope == "flash")
                {
                    return refuse(
                        6,
                        format!(
                            "`{at}.scope` is not `flash`, the one scope of an untrusted container"
                        ),
                    );
                }
                if int("quota").is_some_and(|quota| quota > limits.kv_bytes) {
                    return refuse(6, format!("`{at}.quota` is over `limits.kv_bytes`"));
                }
            }
            _ => {}
        }
        capabilities.push(capability);
    }
    Ok(capabilities)
}

fn services(value: Option<&Value>, trust: Trust) -> Result<(Vec<Provide>, Vec<Consume>), Refusal> {
    let Some(value) = value else {
        return Ok((Vec::new(), Vec::new()));
    };
    let mut fields = Fields::of(value, "services")?;
    let mut provides = Vec::new();
    for entry in fields.list("provides", 32)? {
        let mut fields = Fields::of(entry, "services.provides")?;
        let most = match trust {
            Trust::Untrusted => 99,
            Trust::Trusted => 199,
            Trust::System => 255,
        };
        let priority = fields.int("priority", 0, 255)?.unwrap_or(0);
        if priority > most {
            return refuse(
                6,
                format!(
                    "`services.provides.priority` is {priority}, over the {most} of trust `{}`",
                    trust.name()
                ),
            );
        }
        provides.push(Provide {
            uuid: fields.need_bytes("uuid")?,
            major: fields.need_int("major", 0, u16::MAX.into())?,
            minor: fields.int("minor", 0, u16::MAX.into())?.unwrap_or(0),
            name: fields.text("name", 0, 31)?.unwrap_or_default().to_string(),
            priority: priority as u8,
            tags: fields.texts("tags", 8, 15)?,
            concurrency: fields.int("concurrency", 1, 4096)?.unwrap_or(16),
            queue: fields.int("queue", 0, 4096)?.unwrap_or(64),
        });
        fields.done()?;
    }
    let mut consumes = Vec::new();
    for entry in fields.list("consumes", 32)? {
        let mut fields = Fields::of(entry, "services.consumes")?;
        consumes.push(Consume {
            uuid: fields.need_bytes("uuid")?,
            major: fields.need_int("major", 0, u16::MAX.into())?,
            min_minor: fields.int("min_minor", 0, u16::MAX.into())?.unwrap_or(0),
            provider: fields.bytes("provider")?,
        });
        fields.done()?;
    }
    fields.done()?;
    Ok((provides, consumes))
}

/// When the container runs (C1 §5). V7: what a critical container may
/// not have. V8: a trigger on what the manifest does not grant.
fn start(
    value: Option<&Value>,
    capabilities: &[Capability],
    provides: &[Provide],
) -> Result<Start, Refusal> {
    let empty = Value::Map(Vec::new());
    let mut fields = Fields::of(value.unwrap_or(&empty), "start")?;
    let critical = fields.bool("critical")?;
    let background = fields.bool("background")?;
    let runlevel = fields.int("runlevel", 1, 3)?.unwrap_or(3) as u8;
    let listed = fields.take("triggers");
    fields.done()?;
    if critical && (listed.is_some() || background) {
        return refuse(
            7,
            "a critical container has no `triggers` and is not `background`",
        );
    }
    let mut triggers = Vec::new();
    let list = match listed {
        None => &[][..],
        Some(Value::Array(list)) if list.len() <= 16 => list,
        Some(_) => return refuse(2, "`start.triggers` is not a list of at most 16"),
    };
    for entry in list {
        let mut fields = Fields::of(entry, "start.triggers")?;
        const KINDS: [&str; 7] = [
            "boot", "install", "interval", "gpio", "touch", "cloud", "service",
        ];
        let trigger = match fields.one_of("kind", &KINDS)? {
            Some(0) => Trigger::Boot,
            Some(1) => Trigger::Install,
            Some(2) => Trigger::Interval {
                period: fields.need_int("period", 1_000, i64::MAX as u64)?,
                delay: fields.int("delay", 0, 86_400_000)?.unwrap_or(0),
            },
            Some(3) => {
                let pin = fields.need_int("pin", 0, 255)?;
                let high = match fields.one_of("level", &["low", "high"])? {
                    Some(level) => level == 1,
                    None => return refuse(2, "`start.triggers.level` is missing"),
                };
                if !granted(capabilities, "gpio", "pins").contains(&(pin as i64)) {
                    return refuse(
                        8,
                        format!("a trigger is on pin {pin}, which no `gpio` capability grants"),
                    );
                }
                Trigger::Gpio { pin, high }
            }
            Some(4) => {
                let pin = fields.need_int("pin", 0, 255)?;
                if !granted(capabilities, "touch", "pins").contains(&(pin as i64)) {
                    return refuse(
                        8,
                        format!(
                            "a trigger is on touch pin {pin}, which no `touch` capability grants"
                        ),
                    );
                }
                Trigger::Touch {
                    pin,
                    threshold: fields.int("threshold", 0, u32::MAX.into())?,
                }
            }
            Some(5) => {
                let topic = fields.need_text("topic", 255)?;
                let subscribed = capabilities
                    .iter()
                    .filter(|capability| capability.cap == "cloud")
                    .filter_map(|capability| match capability.param("subscribe") {
                        Some(Value::Array(patterns)) => Some(patterns),
                        _ => None,
                    })
                    .flatten()
                    .any(
                        |pattern| matches!(pattern, Value::Text(pattern) if covers(pattern, topic)),
                    );
                if !subscribed {
                    return refuse(
                        8,
                        format!(
                            "a trigger is on the topic `{topic}`, which no `cloud` capability subscribes to"
                        ),
                    );
                }
                Trigger::Cloud {
                    topic: topic.to_string(),
                }
            }
            Some(_) => {
                let uuid = fields.need_bytes("uuid")?;
                if !provides.iter().any(|provide| provide.uuid == uuid) {
                    return refuse(
                        8,
                        "a trigger is on a service the container does not provide",
                    );
                }
                Trigger::Service { uuid }
            }
            None => return refuse(2, "`start.triggers.kind` is missing"),
        };
        fields.done()?;
        triggers.push(trigger);
    }
    if !critical && listed.is_none() {
        triggers = vec![Trigger::Boot, Trigger::Install];
    }
    Ok(Start {
        critical,
        background,
        runlevel: if critical { 1 } else { runlevel },
        triggers,
    })
}

/// What follows a failure (C1 §6). V7: `never` with `critical`, `always`
/// without. V6: an escalation the trust level does not allow.
fn restart(value: Option<&Value>, critical: bool, trust: Trust) -> Result<Restart, Refusal> {
    let empty = Value::Map(Vec::new());
    let mut fields = Fields::of(value.unwrap_or(&empty), "restart")?;
    let policy = match fields.one_of("policy", &["never", "on_failure", "always"])? {
        Some(0) => Policy::Never,
        Some(1) => Policy::OnFailure,
        Some(_) => Policy::Always,
        None if critical => Policy::Always,
        None => Policy::Never,
    };
    match (critical, policy) {
        (true, Policy::Never) => {
            return refuse(7, "a critical container has not the policy `never`");
        }
        (false, Policy::Always) => {
            return refuse(7, "the policy `always` is for a critical container");
        }
        _ => {}
    }
    let escalate = match fields.one_of("escalate", &["stop", "reboot", "safe_mode"])? {
        Some(0) => Escalate::Stop,
        Some(1) => Escalate::Reboot,
        Some(_) => Escalate::SafeMode,
        None if critical && trust != Trust::Untrusted => Escalate::Reboot,
        None => Escalate::Stop,
    };
    if escalate != Escalate::Stop && trust == Trust::Untrusted {
        return refuse(
            6,
            "an untrusted container may not escalate to a restart of the device",
        );
    }
    let backoff = fields.int("backoff", 0, 86_400_000)?.unwrap_or(1_000);
    let backoff_max = fields.int("backoff_max", 0, 86_400_000)?.unwrap_or(300_000);
    if backoff_max < backoff {
        return refuse(2, "`restart.backoff_max` is less than `restart.backoff`");
    }
    let restart = Restart {
        policy,
        backoff,
        backoff_max,
        max_failures: fields.int("max_failures", 1, 7)?.unwrap_or(5) as u8,
        window: fields.int("window", 1_000, 86_400_000)?.unwrap_or(600_000),
        escalate,
    };
    fields.done()?;
    Ok(restart)
}

/// The least manifest for `module` as a container `name` with the
/// identity `id`: untrusted, version 0.0.0, every default. What a tool
/// starts from.
pub fn minimal(name: &str, id: [u8; 16], module: &[u8]) -> Value {
    Value::map([
        ("schema", Value::Int(SCHEMA as i64)),
        ("name", Value::text(name)),
        ("id", Value::Bytes(id.to_vec())),
        ("version", Value::text("0.0.0")),
        ("seq", Value::Int(1)),
        (
            "runtime_abi",
            Value::Array(vec![Value::Int(1), Value::Int(0)]),
        ),
        (
            "module",
            Value::map([
                ("digest", Value::Bytes(digest(module).to_vec())),
                ("size", Value::Int(module.len() as i64)),
                ("format", Value::text("wasm")),
            ]),
        ),
        ("trust", Value::text("untrusted")),
    ])
}

#[cfg(test)]
mod tests;
