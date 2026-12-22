//! From a manifest as a person writes it (contract C1 §1, the JSON form)
//! to the manifest a device reads: values with units become integers,
//! identities in text become bytes, and what the tool knows better than
//! the author, the module, is filled in.

use edge_core::cbor::Value;
use edge_core::manifest::{self, Host, Manifest};

use crate::json::{self, Json};

/// Keys whose value is a time, written as milliseconds or with a unit.
const DURATIONS: [&str; 6] = [
    "period",
    "delay",
    "backoff",
    "backoff_max",
    "window",
    "run_slice",
];
/// Keys whose value is a size, written as bytes or with a unit.
const SIZES: [&str; 8] = [
    "memory",
    "stack",
    "host_heap",
    "mailbox_bytes",
    "message_bytes",
    "kv_bytes",
    "quota",
    "size",
];
/// Keys whose value is a UUID, written with or without hyphens.
const UUIDS: [&str; 3] = ["id", "uuid", "provider"];
/// Keys under which the author's values are data and stay as written.
const DATA: [&str; 2] = ["config", "x"];

/// `text` as a number with one of `units`, each with what it multiplies.
fn with_unit(text: &str, units: &[(&str, u64)]) -> Option<i64> {
    let digits = text.bytes().take_while(u8::is_ascii_digit).count();
    let (number, unit) = text.split_at(digits);
    let by = units.iter().find(|(name, _)| *name == unit)?.1;
    i64::try_from(number.parse::<u64>().ok()?.checked_mul(by)?).ok()
}

fn hex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&text[at..at + 2], 16).ok())
        .collect()
}

/// The value of `json` under the key `key`; `data` inside `config` or `x`.
fn value(json: &Json, key: &str, data: bool) -> Result<Value, String> {
    Ok(match json {
        Json::Null => Value::Null,
        Json::Bool(bool) => Value::Bool(*bool),
        Json::Int(n) => Value::Int(*n),
        Json::Float(float) => Value::Float(*float),
        Json::Text(text) if data => Value::text(text),
        Json::Text(text) if DURATIONS.contains(&key) => {
            let units = [("ms", 1), ("s", 1000), ("m", 60_000), ("h", 3_600_000)];
            Value::Int(with_unit(text, &units).ok_or_else(|| {
                format!("`{key}` is `{text}`: a time is milliseconds, or like 500ms, 30s, 5m, 2h")
            })?)
        }
        Json::Text(text) if SIZES.contains(&key) => {
            let units = [("B", 1), ("KiB", 1024), ("MiB", 1024 * 1024)];
            Value::Int(with_unit(text, &units).ok_or_else(|| {
                format!("`{key}` is `{text}`: a size is bytes, or like 512B, 32KiB, 1MiB")
            })?)
        }
        Json::Text(text) if UUIDS.contains(&key) => {
            let bytes = hex(&text.replace('-', "")).filter(|bytes| bytes.len() == 16);
            Value::Bytes(bytes.ok_or_else(|| {
                format!(
                    "`{key}` is `{text}`: a UUID is 32 hexadecimal digits, with or without hyphens"
                )
            })?)
        }
        Json::Text(text) if key == "digest" => {
            let bytes = text.strip_prefix("sha256:").and_then(hex);
            Value::Bytes(bytes.filter(|bytes| bytes.len() == 32).ok_or_else(|| {
                format!("`digest` is `{text}`: a digest is sha256: and 64 hexadecimal digits")
            })?)
        }
        Json::Text(text) => Value::text(text),
        Json::Array(array) => Value::Array(
            array
                .iter()
                .map(|entry| value(entry, key, data))
                .collect::<Result<_, _>>()?,
        ),
        Json::Object(members) => Value::Map(
            members
                .iter()
                .map(|(member, json)| {
                    let data = data || DATA.contains(&member.as_str());
                    Ok((Value::text(member), value(json, member, data)?))
                })
                .collect::<Result<_, String>>()?,
        ),
    })
}

/// The manifest of `module` as a device reads it. `written` is the
/// author's JSON, if there is one; `name` the container's name unless the
/// JSON gives one, or `forced`. What the author leaves out is what
/// [`manifest::minimal`] has, with an identity made from the name.
pub fn author(
    written: Option<&str>,
    name: &str,
    forced: bool,
    module: &[u8],
) -> Result<(Vec<u8>, Manifest), String> {
    let mut entries = match written.map(json::parse).transpose()? {
        None => Vec::new(),
        Some(json @ Json::Object(_)) => match value(&json, "", false)? {
            Value::Map(entries) => entries,
            _ => unreachable!("an object becomes a map"),
        },
        Some(_) => return Err("a manifest is an object".into()),
    };
    let key = |key: &str| Value::text(key);
    if entries.iter().any(|(k, _)| *k == key("module")) {
        return Err("`module` is not written by hand: it is filled in from the module file".into());
    }
    if forced {
        entries.retain(|(k, _)| *k != key("name"));
    }
    let name = match entries.iter().find(|(k, _)| *k == key("name")) {
        Some((_, Value::Text(name))) => name.clone(),
        _ => name.to_string(),
    };
    let Value::Map(defaults) = manifest::minimal(&name, edge_proto::dev_id(&name), module) else {
        unreachable!("the least manifest is a map")
    };
    for (k, default) in defaults {
        if !entries.iter().any(|(other, _)| *other == k) {
            entries.push((k, default));
        }
    }
    let bytes = Value::Map(entries).encode();
    // As a device of the development channel checks it (C5 §8.3): one
    // that runs bytecode of this runtime ABI, on a token's word.
    let host = Host {
        abi: (1, 0),
        aot: None,
        // Which pins a device leaves to untrusted code, it says itself.
        untrusted_pins: None,
    };
    let manifest = Manifest::decode(&bytes)
        .and_then(|manifest| {
            manifest.check_host(host)?;
            manifest.check_module(module)?;
            manifest.check_imports(edge_proto::module_capabilities(module))?;
            manifest.check_unsigned()?;
            Ok(manifest)
        })
        .map_err(|refusal| refusal.to_string())?;
    Ok((bytes, manifest))
}

/// What a manifest says, in lines for a person.
pub fn describe(manifest: &Manifest) -> String {
    let id: String = manifest.id.iter().map(|b| format!("{b:02x}")).collect();
    let limits = manifest.limits;
    let mut lines = vec![
        format!(
            "name={} version={} seq={} trust={}",
            manifest.name,
            manifest.version,
            manifest.seq,
            manifest.trust.name()
        ),
        format!("id={id}"),
        format!(
            "start: critical={} at_boot={} at_install={} triggers={}",
            manifest.start.critical,
            manifest.start.at_boot(),
            manifest.start.at_install(),
            manifest.start.triggers.len()
        ),
        format!(
            "limits: memory={} stack={} handles={} run_slice={}ms",
            limits.memory, limits.stack, limits.handles, limits.run_slice
        ),
    ];
    for capability in &manifest.capabilities {
        let params: Vec<&str> = capability
            .params
            .iter()
            .map(|(name, _)| name.as_str())
            .collect();
        lines.push(format!(
            "capability: {} {}",
            capability.cap,
            params.join(" ")
        ));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use edge_core::manifest::{Policy, Trigger, Trust};

    use super::*;

    const MODULE: &[u8] = b"\0asm\x01\0\0\0";

    #[test]
    fn a_module_alone_gets_the_least_manifest() {
        let (bytes, manifest) = author(None, "blink", false, MODULE).expect("a manifest");
        assert_eq!(manifest.name, "blink");
        assert_eq!(manifest.id, edge_proto::dev_id("blink"));
        assert_eq!(manifest.trust, Trust::Untrusted);
        assert_eq!(manifest.check_module(MODULE), Ok(()));
        assert_eq!(Manifest::decode(&bytes), Ok(manifest));
    }

    #[test]
    fn units_and_identities_become_what_the_device_reads() {
        let written = r#"{
            "name": "env-sensor",
            "id": "7f1c2c0e-55a4-4f5e-9b1d-3e0c8a9f6b21",
            "version": "1.4.0",
            "seq": 14,
            "trust": "trusted",
            "start": { "triggers": [ { "kind": "interval", "period": "5m", "delay": 1500 },
                                     { "kind": "boot" } ] },
            "restart": { "policy": "on_failure", "backoff": "2s", "window": "1h" },
            "limits": { "memory": "32KiB", "run_slice": "500ms", "handles": 8 },
            "capabilities": [ { "cap": "kv", "scope": "flash", "quota": "8KiB" } ],
            "services": { "consumes": [ { "uuid": "0b6e0b6e0b6e0b6e0b6e0b6e0b6e0b6e", "major": 1 } ] },
            "config": { "period": "5m", "id": "not-a-uuid", "ratio": 0.5 }
        }"#;
        let (_, manifest) = author(Some(written), "from-the-file", false, MODULE).expect("read");
        assert_eq!(
            manifest.name, "env-sensor",
            "the manifest's name, not the file's"
        );
        assert_eq!(manifest.id[..4], [0x7f, 0x1c, 0x2c, 0x0e]);
        assert_eq!((manifest.version.as_str(), manifest.seq), ("1.4.0", 14));
        assert_eq!(
            manifest.start.triggers,
            [
                Trigger::Interval {
                    period: 300_000,
                    delay: 1500
                },
                Trigger::Boot
            ]
        );
        assert_eq!(manifest.restart.policy, Policy::OnFailure);
        assert_eq!(
            (manifest.restart.backoff, manifest.restart.window),
            (2000, 3_600_000)
        );
        assert_eq!(
            (
                manifest.limits.memory,
                manifest.limits.run_slice,
                manifest.limits.handles
            ),
            (32_768, 500, 8)
        );
        assert_eq!(
            manifest.capabilities[0].param("quota"),
            Some(&Value::Int(8192))
        );
        assert_eq!(manifest.consumes[0].uuid, [0x0b, 0x6e].repeat(8)[..]);
        // What is under `config` is the author's data, and stays as written.
        assert_eq!(manifest.config.get("period"), Some(&Value::text("5m")));
        assert_eq!(manifest.config.get("id"), Some(&Value::text("not-a-uuid")));
        assert_eq!(manifest.config.get("ratio"), Some(&Value::Float(0.5)));
        assert!(describe(&manifest).contains("name=env-sensor version=1.4.0 seq=14 trust=trusted"));
        assert!(describe(&manifest).contains("capability: kv scope quota"));

        let (_, named) = author(Some(written), "other", true, MODULE).expect("read");
        assert_eq!(named.name, "other", "--name is over the manifest's");
    }

    #[test]
    fn what_cannot_be_a_manifest_says_why() {
        let refused = |written: &str| author(Some(written), "a", false, MODULE).expect_err(written);
        assert!(refused("[]").contains("is an object"));
        assert!(refused("{").starts_with("line 1"));
        assert!(refused(r#"{"module": {}}"#).contains("filled in"));
        assert!(refused(r#"{"limits": {"memory": "32kb"}}"#).contains("a size is"));
        assert!(refused(r#"{"restart": {"backoff": "soon"}}"#).contains("a time is"));
        assert!(refused(r#"{"id": "7f1c"}"#).contains("a UUID is"));
        assert!(
            refused(r#"{"assets": [{"name": "a", "digest": "md5:00", "size": 1}]}"#)
                .contains("a digest is")
        );
        // The device's own rules, with their number.
        assert_eq!(
            refused(r#"{"colour": 1}"#),
            "V2: `colour` is not a key of a manifest"
        );
        assert!(refused(r#"{"limits": {"memory": "1MiB"}}"#).starts_with("V9: "));
        assert!(refused(r#"{"capabilities": [{"cap": "net"}]}"#).starts_with("V6: "));
        assert!(refused(r#"{"trust": "system"}"#).starts_with("V10: "));
        assert!(refused(r#"{"runtime_abi": [2, 0]}"#).starts_with("V3: "));
        assert!(
            author(None, "Not A Name", false, MODULE)
                .expect_err("a name")
                .starts_with("V2: ")
        );
    }
}
