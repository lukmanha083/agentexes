use super::*;

const MODULE: &[u8] = b"\0asm\x01\0\0\0";
const ID: [u8; 16] = [7; 16];

/// The least manifest, with the entries of `more` set over it.
fn manifest<const N: usize>(more: [(&str, Value); N]) -> Vec<u8> {
    let Value::Map(mut map) = minimal("env-sensor", ID, MODULE) else {
        unreachable!("a map")
    };
    for (key, value) in more {
        map.retain(|(k, _)| k != &Value::text(key));
        map.push((Value::text(key), value));
    }
    Value::Map(map).encode()
}

fn read<const N: usize>(more: [(&str, Value); N]) -> Manifest {
    Manifest::decode(&manifest(more)).expect("a manifest")
}

/// The rule that refuses the least manifest with `more`, and why.
fn refused<const N: usize>(more: [(&str, Value); N]) -> (u8, String) {
    let refusal = Manifest::decode(&manifest(more)).expect_err("refused");
    (refusal.rule, refusal.why)
}

fn rule<const N: usize>(more: [(&str, Value); N]) -> u8 {
    refused(more).0
}

fn ints(list: &[i64]) -> Value {
    Value::Array(list.iter().map(|n| Value::Int(*n)).collect())
}

fn texts(list: &[&str]) -> Value {
    Value::Array(list.iter().map(|text| Value::text(text)).collect())
}

fn list<const N: usize>(entries: [Value; N]) -> Value {
    Value::Array(entries.into())
}

#[test]
fn the_least_manifest_has_every_default() {
    let manifest = read([]);
    assert_eq!(manifest.name, "env-sensor");
    assert_eq!(manifest.id, ID);
    assert_eq!((manifest.version.as_str(), manifest.seq), ("0.0.0", 1));
    assert_eq!(manifest.runtime_abi, (1, 0));
    assert_eq!(manifest.module.format, Format::Wasm);
    assert_eq!(manifest.module.size, MODULE.len() as u64);
    assert_eq!(manifest.trust, Trust::Untrusted);
    assert_eq!(manifest.limits, Limits::of(Trust::Untrusted));
    assert_eq!(manifest.limits.instance(), instance::Limits::UNTRUSTED);
    assert_eq!(manifest.start.triggers, [Trigger::Boot, Trigger::Install]);
    assert_eq!(manifest.start.runlevel, 3);
    assert!(manifest.start.at_boot() && manifest.start.at_install());
    assert_eq!(manifest.restart.policy, Policy::Never);
    assert_eq!(manifest.restart.escalate, Escalate::Stop);
    assert_eq!(
        (manifest.restart.backoff, manifest.restart.max_failures),
        (1_000, 5)
    );
    assert!(manifest.capabilities.is_empty() && manifest.args.is_empty());
    assert_eq!(manifest.config, Value::Map(Vec::new()));
}

#[test]
fn the_example_of_the_contract_is_read() {
    let service = [0x0b; 16];
    let manifest = read([
        ("version", Value::text("1.4.0")),
        ("seq", Value::Int(14)),
        ("trust", Value::text("trusted")),
        (
            "start",
            Value::map([
                ("runlevel", Value::Int(2)),
                (
                    "triggers",
                    list([
                        Value::map([
                            ("kind", Value::text("interval")),
                            ("period", Value::Int(300_000)),
                        ]),
                        Value::map([
                            ("kind", Value::text("gpio")),
                            ("pin", Value::Int(4)),
                            ("level", Value::text("high")),
                        ]),
                    ]),
                ),
            ]),
        ),
        (
            "restart",
            Value::map([
                ("policy", Value::text("on_failure")),
                ("max_failures", Value::Int(3)),
                ("escalate", Value::text("stop")),
            ]),
        ),
        (
            "capabilities",
            list([
                Value::map([
                    ("cap", Value::text("i2c")),
                    ("bus", Value::Int(0)),
                    ("addresses", ints(&[0x76])),
                ]),
                Value::map([
                    ("cap", Value::text("gpio")),
                    ("pins", ints(&[4])),
                    ("modes", texts(&["input"])),
                ]),
                Value::map([
                    ("cap", Value::text("cloud")),
                    ("publish", texts(&["telemetry/env"])),
                ]),
                Value::map([
                    ("cap", Value::text("kv")),
                    ("scope", Value::text("rtc")),
                    ("quota", Value::Int(256)),
                ]),
            ]),
        ),
        ("limits", Value::map([("memory", Value::Int(16_384))])),
        (
            "services",
            Value::map([(
                "consumes",
                list([Value::map([
                    ("uuid", Value::Bytes(service.to_vec())),
                    ("major", Value::Int(1)),
                ])]),
            )]),
        ),
        (
            "config",
            Value::map([
                ("sample_count", Value::Int(8)),
                ("units", Value::text("metric")),
            ]),
        ),
        ("args", texts(&["--fast"])),
        ("x", Value::map([("note", Value::text("anything"))])),
    ]);
    assert_eq!(manifest.trust, Trust::Trusted);
    assert_eq!(
        manifest.start.triggers,
        [
            Trigger::Interval {
                period: 300_000,
                delay: 0
            },
            Trigger::Gpio { pin: 4, high: true }
        ]
    );
    assert!(!manifest.start.at_boot() && !manifest.start.at_install());
    assert_eq!(manifest.restart.policy, Policy::OnFailure);
    assert_eq!(manifest.restart.max_failures, 3);
    assert_eq!(manifest.capabilities.len(), 4);
    assert_eq!(manifest.capabilities[1].param("pins"), Some(&ints(&[4])));
    // One limit set, the others the defaults of the trust level.
    assert_eq!(manifest.limits.memory, 16_384);
    assert_eq!(manifest.limits.handles, 64);
    assert_eq!(manifest.consumes[0].uuid, service);
    assert_eq!(manifest.config.get("sample_count"), Some(&Value::Int(8)));
    assert_eq!(manifest.args, ["--fast"]);
}

#[test]
fn v1_what_is_not_a_deterministic_map_of_at_most_4_kib() {
    let good = manifest([]);
    let rule = |bytes: &[u8]| Manifest::decode(bytes).expect_err("refused").rule;
    assert_eq!(rule(&good[..good.len() - 1]), 1, "cut");
    assert_eq!(rule(&[&good[..], &[0]].concat()), 1, "bytes after it");
    assert_eq!(rule(&[0x80]), 1, "an array");
    assert_eq!(rule(b"\0asm"), 1, "a module");
    // The keys in another order than the deterministic one.
    assert_eq!(
        rule(b"\xa2\x66schema\x01\x64name\x61a"),
        1,
        "keys not sorted"
    );
    let big = manifest([("args", texts(&[&"a".repeat(4096)]))]);
    assert_eq!(rule(&big), 1, "over 4 KiB");
    // Small in bytes and large once read: more values than a manifest has.
    let many = manifest([(
        "x",
        Value::map([("pad", Value::Array(vec![Value::Null; 600]))]),
    )]);
    assert!(many.len() < MAX_BYTES);
    assert_eq!(rule(&many), 1, "over 512 values");
    let some = manifest([(
        "x",
        Value::map([("pad", Value::Array(vec![Value::Null; 400]))]),
    )]);
    assert!(Manifest::decode(&some).is_ok());
}

#[test]
fn v2_keys_and_values_the_contract_does_not_define() {
    for (why, more) in [
        ("an unknown key", [("colour", Value::Int(1))]),
        ("another schema", [("schema", Value::Int(2))]),
        ("a name of capitals", [("name", Value::text("Sensor"))]),
        ("a name too long", [("name", Value::text(&"a".repeat(32)))]),
        ("an id of 15 bytes", [("id", Value::Bytes(vec![1; 15]))]),
        ("an id that is text", [("id", Value::text("7f1c"))]),
        ("no SemVer", [("version", Value::text("1.4"))]),
        ("a leading zero", [("version", Value::text("01.4.0"))]),
        ("seq 0", [("seq", Value::Int(0))]),
        ("a negative seq", [("seq", Value::Int(-1))]),
        ("an ABI of one", [("runtime_abi", ints(&[1]))]),
        ("an unknown trust", [("trust", Value::text("root"))]),
        ("x that is no map", [("x", Value::Int(1))]),
        ("config that is no map", [("config", ints(&[1]))]),
        ("17 arguments", [("args", texts(&["a"; 17]))]),
        (
            "runlevel 4",
            [("start", Value::map([("runlevel", Value::Int(4))]))],
        ),
        (
            "an unknown key in start",
            [("start", Value::map([("often", Value::Bool(true))]))],
        ),
        (
            "an unknown trigger",
            [(
                "start",
                Value::map([(
                    "triggers",
                    list([Value::map([("kind", Value::text("moon"))])]),
                )]),
            )],
        ),
        (
            "an interval under a second",
            [(
                "start",
                Value::map([(
                    "triggers",
                    list([Value::map([
                        ("kind", Value::text("interval")),
                        ("period", Value::Int(999)),
                    ])]),
                )]),
            )],
        ),
        (
            "8 failures",
            [("restart", Value::map([("max_failures", Value::Int(8))]))],
        ),
        (
            "an unknown limit",
            [("limits", Value::map([("threads", Value::Int(2))]))],
        ),
        (
            "a limit of 0",
            [("limits", Value::map([("handles", Value::Int(0))]))],
        ),
        (
            "a stack no function runs on",
            [("limits", Value::map([("stack", Value::Int(512))]))],
        ),
        (
            "an unknown capability",
            [(
                "capabilities",
                list([Value::map([("cap", Value::text("laser"))])]),
            )],
        ),
        (
            "a capability every container has",
            [(
                "capabilities",
                list([Value::map([("cap", Value::text("log"))])]),
            )],
        ),
        (
            "a parameter of another capability",
            [(
                "capabilities",
                list([Value::map([
                    ("cap", Value::text("gpio")),
                    ("addresses", ints(&[1])),
                ])]),
            )],
        ),
        (
            "pins that are not integers",
            [(
                "capabilities",
                list([Value::map([
                    ("cap", Value::text("gpio")),
                    ("pins", texts(&["four"])),
                ])]),
            )],
        ),
    ] {
        assert_eq!(rule(more), 2, "{why}");
    }
    // An argument or a tag may be empty; what names something may not.
    assert_eq!(read([("args", texts(&["", "b"]))]).args, ["", "b"]);
    assert_eq!(rule([("version", Value::text(""))]), 2);
    for version in ["1.0.0-alpha.1", "1.0.0+build.5", "10.20.30-rc-1+x.y"] {
        assert_eq!(read([("version", Value::text(version))]).version, version);
    }
    // A required key that is missing: the manifest without its name.
    let Value::Map(mut map) = minimal("a", ID, MODULE) else {
        unreachable!("a map")
    };
    map.retain(|(key, _)| key != &Value::text("name"));
    let refusal = Manifest::decode(&Value::Map(map).encode()).expect_err("refused");
    assert_eq!(
        (refusal.rule, refusal.why.as_str()),
        (2, "`name` is missing")
    );
    assert_eq!(refusal.to_string(), "V2: `name` is missing");
    assert_eq!(
        refused([("limits", Value::map([("threads", Value::Int(2))]))]).1,
        "`limits.threads` is not a key of a manifest"
    );
}

#[test]
fn v2_the_module_of_a_manifest() {
    let module = |more: &[(&str, Value)]| {
        let mut map = vec![
            ("digest", Value::Bytes(vec![1; 32])),
            ("size", Value::Int(10)),
        ];
        map.extend(more.iter().cloned());
        let map = map
            .into_iter()
            .map(|(key, value)| (Value::text(key), value))
            .collect();
        [("module", Value::Map(map))]
    };
    assert_eq!(rule(module(&[])), 2, "no format");
    assert_eq!(rule(module(&[("format", Value::text("elf"))])), 2);
    assert_eq!(
        rule(module(&[("format", Value::text("aot"))])),
        2,
        "no target"
    );
    assert_eq!(
        rule(module(&[
            ("format", Value::text("wasm")),
            ("target", Value::text("xtensa-esp32"))
        ])),
        2,
        "a target for bytecode"
    );
    let aot = read(module(&[
        ("format", Value::text("aot")),
        ("target", Value::text("xtensa-esp32")),
        ("aot_version", Value::Int(5)),
        ("xip", Value::Bool(true)),
    ]));
    assert_eq!(
        aot.module.format,
        Format::Aot {
            target: "xtensa-esp32".into(),
            version: 5,
            xip: true
        }
    );
}

#[test]
fn v3_and_v4_what_the_device_does_not_run() {
    let host = |abi| Host {
        abi,
        aot: None,
        untrusted_pins: None,
    };
    let manifest = read([("runtime_abi", ints(&[1, 2]))]);
    assert_eq!(manifest.check_host(host((1, 2))), Ok(()));
    assert_eq!(manifest.check_host(host((1, 5))), Ok(()));
    for abi in [(1, 1), (2, 2), (0, 9)] {
        let refusal = manifest.check_host(host(abi)).expect_err("refused");
        assert_eq!(refusal.rule, 3, "{abi:?}");
    }
    let aot = read([(
        "module",
        Value::map([
            ("digest", Value::Bytes(vec![1; 32])),
            ("size", Value::Int(10)),
            ("format", Value::text("aot")),
            ("target", Value::text("xtensa-esp32")),
            ("aot_version", Value::Int(5)),
        ]),
    )]);
    let runs = |aot_host| {
        aot.check_host(Host {
            abi: (1, 0),
            aot: aot_host,
            untrusted_pins: None,
        })
        .map_err(|refusal| refusal.rule)
    };
    assert_eq!(runs(None), Err(4));
    assert_eq!(runs(Some(("xtensa-esp32s3", 5))), Err(4));
    assert_eq!(runs(Some(("xtensa-esp32", 6))), Err(4));
    assert_eq!(runs(Some(("xtensa-esp32", 5))), Ok(()));
}

#[test]
fn v5_a_module_that_is_not_the_one_named() {
    let manifest = read([]);
    assert_eq!(manifest.check_module(MODULE), Ok(()));
    let rule = |module: &[u8]| manifest.check_module(module).expect_err("refused").rule;
    assert_eq!(rule(b"\0asm\x01\0\0\x01"), 5, "another module of that size");
    assert_eq!(rule(b"\0asm\x01\0\0\0\0"), 5, "a longer one");
}

#[test]
fn v6_what_a_trust_level_may_not_be_granted() {
    let cap = |cap: &str, more: &[(&str, Value)]| {
        let mut map = vec![(Value::text("cap"), Value::text(cap))];
        map.extend(
            more.iter()
                .map(|(key, value)| (Value::text(key), value.clone())),
        );
        list([Value::Map(map)])
    };
    let with = |trust: &str, capabilities: Value| {
        Manifest::decode(&manifest([
            ("trust", Value::text(trust)),
            ("capabilities", capabilities),
        ]))
        .map(|_| ())
        .map_err(|refusal| refusal.rule)
    };
    for name in ["net", "spi", "uart", "i2s", "espnow"] {
        assert_eq!(with("untrusted", cap(name, &[])), Err(6), "{name}");
        assert_eq!(with("trusted", cap(name, &[])), Ok(()), "{name}");
    }
    for name in ["sys", "sleep", "power", "containers", "firmware"] {
        assert_eq!(with("trusted", cap(name, &[])), Err(6), "{name}");
        assert_eq!(with("system", cap(name, &[])), Ok(()), "{name}");
    }
    let dogs = |n| cap("watchdog", &[("dogs", Value::Int(n))]);
    assert_eq!(with("untrusted", dogs(1)), Ok(()));
    assert_eq!(with("untrusted", dogs(2)), Err(6));
    assert_eq!(with("trusted", dogs(4)), Ok(()));
    assert_eq!(with("trusted", dogs(5)), Err(6));
    assert_eq!(with("system", dogs(50)), Ok(()));
    let kv = |scope: &str, quota| {
        cap(
            "kv",
            &[("scope", Value::text(scope)), ("quota", Value::Int(quota))],
        )
    };
    assert_eq!(with("untrusted", kv("flash", 4096)), Ok(()));
    assert_eq!(with("untrusted", kv("flash", 4097)), Err(6));
    assert_eq!(with("untrusted", kv("rtc", 16)), Err(6));
    assert_eq!(with("trusted", kv("rtc", 16)), Ok(()));

    let provides = |priority| {
        [
            ("trust", Value::text("untrusted")),
            (
                "services",
                Value::map([(
                    "provides",
                    list([Value::map([
                        ("uuid", Value::Bytes(vec![3; 16])),
                        ("major", Value::Int(1)),
                        ("priority", Value::Int(priority)),
                    ])]),
                )]),
            ),
        ]
    };
    assert_eq!(read(provides(99)).provides[0].priority, 99);
    assert_eq!(read(provides(99)).provides[0].concurrency, 16);
    assert_eq!(rule(provides(100)), 6);
    assert_eq!(
        rule([("restart", Value::map([("escalate", Value::text("reboot"))]))]),
        6,
        "an untrusted container that restarts the device"
    );
}

#[test]
fn v7_what_a_critical_container_is_and_is_not() {
    let critical = |more: &[(&str, Value)], restart: Option<&str>| {
        let mut start = vec![(Value::text("critical"), Value::Bool(true))];
        start.extend(
            more.iter()
                .map(|(key, value)| (Value::text(key), value.clone())),
        );
        let policy = restart.map_or(Value::Map(Vec::new()), |policy| {
            Value::map([("policy", Value::text(policy))])
        });
        [
            ("trust", Value::text("trusted")),
            ("start", Value::Map(start)),
            ("restart", policy),
        ]
    };
    let manifest = read(critical(&[("runlevel", Value::Int(3))], None));
    assert!(manifest.start.critical && manifest.start.triggers.is_empty());
    assert_eq!(manifest.start.runlevel, 1, "whatever is written");
    assert!(manifest.start.at_boot() && manifest.start.at_install());
    assert_eq!(manifest.restart.policy, Policy::Always);
    assert_eq!(manifest.restart.escalate, Escalate::Reboot);
    assert_eq!(
        read(critical(&[], Some("on_failure"))).restart.policy,
        Policy::OnFailure
    );

    assert_eq!(rule(critical(&[("triggers", list([]))], None)), 7);
    assert_eq!(
        rule(critical(&[("background", Value::Bool(true))], None)),
        7
    );
    assert_eq!(rule(critical(&[], Some("never"))), 7);
    assert_eq!(
        rule([("restart", Value::map([("policy", Value::text("always"))]))]),
        7,
        "`always` without `critical`"
    );
    // A critical container that is untrusted stops; it cannot restart the device.
    let untrusted = read([("start", Value::map([("critical", Value::Bool(true))]))]);
    assert_eq!(untrusted.restart.escalate, Escalate::Stop);
    // No triggers at all is a container only an operator starts.
    let manual = read([("start", Value::map([("triggers", list([]))]))]);
    assert!(!manual.start.at_boot() && !manual.start.at_install());
}

#[test]
fn v8_a_trigger_on_what_is_not_granted() {
    let with = |trigger: Value, capabilities: Value, services: Value| {
        Manifest::decode(&manifest([
            ("trust", Value::text("trusted")),
            ("start", Value::map([("triggers", list([trigger]))])),
            ("capabilities", capabilities),
            ("services", services),
        ]))
        .map(|_| ())
        .map_err(|refusal| refusal.rule)
    };
    let none = || Value::Map(Vec::new());
    let gpio = |pin| {
        Value::map([
            ("kind", Value::text("gpio")),
            ("pin", Value::Int(pin)),
            ("level", Value::text("low")),
        ])
    };
    let pins = |cap: &str, pins: &[i64]| {
        list([Value::map([
            ("cap", Value::text(cap)),
            ("pins", ints(pins)),
        ])])
    };
    assert_eq!(with(gpio(4), pins("gpio", &[4, 5]), none()), Ok(()));
    assert_eq!(with(gpio(6), pins("gpio", &[4, 5]), none()), Err(8));
    assert_eq!(with(gpio(4), list([]), none()), Err(8));
    assert_eq!(with(gpio(4), pins("touch", &[4]), none()), Err(8));

    let touch = Value::map([("kind", Value::text("touch")), ("pin", Value::Int(2))]);
    assert_eq!(with(touch.clone(), pins("touch", &[2]), none()), Ok(()));
    assert_eq!(with(touch, pins("gpio", &[2]), none()), Err(8));

    let cloud = |topic: &str| {
        Value::map([
            ("kind", Value::text("cloud")),
            ("topic", Value::text(topic)),
        ])
    };
    let subscribe = |patterns: &[&str]| {
        list([Value::map([
            ("cap", Value::text("cloud")),
            ("subscribe", texts(patterns)),
        ])])
    };
    assert_eq!(
        with(cloud("cmd/vent/open"), subscribe(&["cmd/#"]), none()),
        Ok(())
    );
    assert_eq!(
        with(cloud("cmd/vent"), subscribe(&["cmd/+"]), none()),
        Ok(())
    );
    assert_eq!(
        with(cloud("cmd/vent/open"), subscribe(&["cmd/+"]), none()),
        Err(8)
    );
    assert_eq!(with(cloud("status"), subscribe(&["cmd/#"]), none()), Err(8));
    assert_eq!(with(cloud("cmd"), list([]), none()), Err(8));

    let service = Value::map([
        ("kind", Value::text("service")),
        ("uuid", Value::Bytes(vec![9; 16])),
    ]);
    let provides = |uuid: u8| {
        Value::map([(
            "provides",
            list([Value::map([
                ("uuid", Value::Bytes(vec![uuid; 16])),
                ("major", Value::Int(1)),
            ])]),
        )])
    };
    assert_eq!(with(service.clone(), list([]), provides(9)), Ok(()));
    assert_eq!(with(service, list([]), provides(8)), Err(8));
}

#[test]
fn v9_a_limit_above_what_the_trust_level_may_ask_for() {
    let limit = |trust: &str, key: &str, value: i64| {
        Manifest::decode(&manifest([
            ("trust", Value::text(trust)),
            ("limits", Value::map([(key, Value::Int(value))])),
        ]))
        .map(|manifest| manifest.limits)
        .map_err(|refusal| refusal.rule)
    };
    // Lower is free; higher, up to the default of the next level.
    assert_eq!(
        limit("untrusted", "memory", 4096).map(|l| l.memory),
        Ok(4096)
    );
    assert_eq!(
        limit("untrusted", "memory", 65_536).map(|l| l.memory),
        Ok(65_536)
    );
    assert_eq!(limit("untrusted", "memory", 65_537), Err(9));
    assert_eq!(
        limit("trusted", "memory", 262_144).map(|l| l.memory),
        Ok(262_144)
    );
    assert_eq!(limit("trusted", "memory", 262_145), Err(9));
    assert_eq!(
        limit("system", "memory", 4_000_000).map(|l| l.memory),
        Ok(4_000_000)
    );
    assert_eq!(
        limit("untrusted", "run_slice", 5_000).map(|l| l.run_slice),
        Ok(5_000)
    );
    assert_eq!(limit("untrusted", "run_slice", 5_001), Err(9));
    // The next level has no limit on instructions, so any is allowed.
    assert_eq!(
        limit("untrusted", "instructions", 9_000_000).map(|l| l.instructions),
        Ok(9_000_000)
    );
    assert_eq!(Limits::of(Trust::Trusted).instructions, Limits::NONE);
    assert_eq!(limit("system", "cpu_share", 1001), Err(2));
    let limits = limit("trusted", "handles", 100)
        .expect("allowed")
        .instance();
    assert_eq!(
        (limits.handles, limits.stack, limits.run_slice_ms),
        (100, 16_384, 5_000)
    );
}

#[test]
fn v10_what_no_token_installs() {
    assert_eq!(read([]).check_unsigned(), Ok(()));
    assert_eq!(
        read([("trust", Value::text("trusted"))]).check_unsigned(),
        Ok(())
    );
    let system = read([("trust", Value::text("system"))]);
    assert_eq!(system.check_unsigned().expect_err("refused").rule, 10);
}

#[test]
fn v11_and_v12_beside_what_is_installed() {
    let manifest = read([("seq", Value::Int(5))]);
    let check = |installed: &[(&str, [u8; 16], u64)], downgrade| {
        manifest
            .check_installed(installed.iter().copied(), downgrade)
            .map_err(|refusal| refusal.rule)
    };
    assert_eq!(check(&[], false), Ok(()));
    assert_eq!(check(&[("other", [1; 16], 9)], false), Ok(()));
    // The version it replaces: the same or a lower `seq`.
    assert_eq!(check(&[("env-sensor", ID, 5)], false), Ok(()));
    assert_eq!(check(&[("env-sensor", ID, 4)], false), Ok(()));
    assert_eq!(check(&[("env-sensor", ID, 6)], false), Err(11));
    assert_eq!(check(&[("env-sensor", ID, 6)], true), Ok(()));
    assert_eq!(check(&[("env-sensor", [1; 16], 1)], false), Err(12));
    assert_eq!(check(&[("other", ID, 1)], false), Err(12));
}

#[test]
fn no_bytes_make_the_reader_panic() {
    // Every prefix and every single changed byte of a rich manifest is
    // read or refused, never more.
    let rich = manifest([
        ("trust", Value::text("trusted")),
        (
            "capabilities",
            list([Value::map([
                ("cap", Value::text("gpio")),
                ("pins", ints(&[4])),
            ])]),
        ),
        (
            "start",
            Value::map([(
                "triggers",
                list([Value::map([
                    ("kind", Value::text("gpio")),
                    ("pin", Value::Int(4)),
                    ("level", Value::text("high")),
                ])]),
            )]),
        ),
        ("limits", Value::map([("memory", Value::Int(1024))])),
    ]);
    assert!(Manifest::decode(&rich).is_ok());
    for cut in 0..rich.len() {
        assert!(Manifest::decode(&rich[..cut]).is_err(), "cut at {cut}");
    }
    for at in 0..rich.len() {
        for bit in 0..8 {
            let mut changed = rich.clone();
            changed[at] ^= 1 << bit;
            let _ = Manifest::decode(&changed);
        }
    }
}

fn gpio(pins: &[i64], modes: Option<&[&str]>) -> Value {
    let mut entry = vec![
        ("cap", Value::text("gpio")),
        (
            "pins",
            Value::Array(pins.iter().map(|p| Value::Int(*p)).collect()),
        ),
    ];
    if let Some(modes) = modes {
        entry.push(("modes", texts(modes)));
    }
    Value::Map(
        entry
            .into_iter()
            .map(|(key, value)| (Value::text(key), value))
            .collect(),
    )
}

#[test]
fn v6_a_module_imports_what_the_manifest_grants() {
    let plain = read([]);
    assert_eq!(
        plain.check_imports(["core", "time", "log", "random"]),
        Ok(())
    );
    assert_eq!(
        plain
            .check_imports(["core", "kv"])
            .expect_err("refused")
            .rule,
        6
    );
    let kv = Value::map([("cap", Value::text("kv")), ("scope", Value::text("flash"))]);
    let granted = read([("capabilities", Value::Array(vec![kv]))]);
    assert_eq!(granted.check_imports(["kv", "core"]), Ok(()));
    assert_eq!(
        granted.check_imports(["gpio"]).expect_err("refused").rule,
        6
    );
}

#[test]
fn v6_an_untrusted_container_has_the_pins_the_device_leaves_it() {
    let host = |untrusted_pins| Host {
        abi: (1, 0),
        aot: None,
        untrusted_pins,
    };
    let untrusted = read([("capabilities", Value::Array(vec![gpio(&[4, 5], None)]))]);
    assert_eq!(untrusted.check_host(host(None)), Ok(()), "not known here");
    assert_eq!(untrusted.check_host(host(Some(&[4, 5, 6]))), Ok(()));
    assert_eq!(
        untrusted
            .check_host(host(Some(&[4])))
            .expect_err("refused")
            .rule,
        6
    );
    let trusted = read([
        ("trust", Value::text("trusted")),
        ("capabilities", Value::Array(vec![gpio(&[4, 5], None)])),
    ]);
    assert_eq!(trusted.check_host(host(Some(&[]))), Ok(()));
}

#[test]
fn grants_are_what_the_capabilities_say() {
    use crate::grants::{Grants, Mode};
    let none = Grants::of(&read([]));
    assert!(none.has("log") && !none.has("kv") && !none.kv_flash());
    assert!(!none.pin(4, Mode::Input));

    let kv = |quota: Option<i64>| {
        let mut entry = vec![("cap", Value::text("kv")), ("scope", Value::text("flash"))];
        if let Some(quota) = quota {
            entry.push(("quota", Value::Int(quota)));
        }
        Value::Map(
            entry
                .into_iter()
                .map(|(key, value)| (Value::text(key), value))
                .collect(),
        )
    };
    let grants = Grants::of(&read([(
        "capabilities",
        Value::Array(vec![kv(Some(1000))]),
    )]));
    assert!(grants.has("kv") && grants.kv_flash() && !grants.kv_rtc());
    assert_eq!(grants.kv_bytes(), 1000);
    // Without a quota, the limit's.
    let grants = Grants::of(&read([("capabilities", Value::Array(vec![kv(None)]))]));
    assert_eq!(grants.kv_bytes(), 4096);

    let caps = vec![
        gpio(&[4, 5], Some(&["input", "watch"])),
        gpio(&[5, 18], Some(&["output"])),
    ];
    let grants = Grants::of(&read([("capabilities", Value::Array(caps))]));
    assert!(grants.pin(4, Mode::Input) && grants.pin(4, Mode::Watch));
    assert!(!grants.pin(4, Mode::Output), "a mode of another grant");
    assert!(grants.pin(5, Mode::Output) && grants.pin(5, Mode::Input));
    assert!(grants.pin(18, Mode::Output) && !grants.pin(18, Mode::OpenDrain));
    assert!(!grants.pin(6, Mode::Input) && !grants.pin(260, Mode::Input));
    // Without `modes`, every mode.
    let grants = Grants::of(&read([(
        "capabilities",
        Value::Array(vec![gpio(&[2], None)]),
    )]));
    assert!(grants.pin(2, Mode::Watch) && grants.pin(2, Mode::OpenDrain));
    // A mode that is none is refused.
    let bad = [(
        "capabilities",
        Value::Array(vec![gpio(&[2], Some(&["blink"]))]),
    )];
    assert_eq!(rule(bad), 2);
}

#[test]
fn a_topic_is_published_on_as_the_grants_have_it() {
    use crate::grants::Grants;
    let cloud = |topics: &[&str]| {
        let topics = topics.iter().map(|topic| Value::text(topic)).collect();
        Value::map([
            ("cap", Value::text("cloud")),
            ("publish", Value::Array(topics)),
        ])
    };
    let caps = Value::Array(vec![cloud(&["telemetry/+"]), cloud(&["alarm/#"])]);
    let grants = Grants::of(&read([("capabilities", caps)]));
    assert!(grants.publishes("telemetry/env") && grants.publishes("alarm/door/1"));
    assert!(!grants.publishes("telemetry") && !grants.publishes("telemetry/env/1"));
    assert!(!grants.publishes("status"));
    assert!(!Grants::of(&read([])).publishes("telemetry/env"));
}
