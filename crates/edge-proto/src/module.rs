//! What the development channel checks of a module before a device
//! instantiates it.

/// The functions a container may import (contract C2 §6), as far as the
/// firmware has them: import module and name.
pub const HOST_API: [(&str, &str); 30] = [
    ("edge:core@1", "abi"),
    ("edge:core@1", "poll"),
    ("edge:core@1", "exit"),
    ("edge:core@1", "close"),
    ("edge:core@1", "self"),
    ("edge:core@1", "args"),
    ("edge:core@1", "config"),
    ("edge:core@1", "info"),
    ("edge:time@1", "monotonic_us"),
    ("edge:time@1", "wall_ms"),
    ("edge:time@1", "timer"),
    ("edge:time@1", "delay_us"),
    ("edge:log@1", "write"),
    ("edge:random@1", "fill"),
    ("edge:ipc@1", "send"),
    ("edge:ipc@1", "recv"),
    ("edge:ipc@1", "listen"),
    ("edge:ipc@1", "unlisten"),
    ("edge:ipc@1", "discover"),
    ("edge:ipc@1", "watch"),
    ("edge:kv@1", "open"),
    ("edge:kv@1", "get"),
    ("edge:kv@1", "set"),
    ("edge:kv@1", "delete"),
    ("edge:kv@1", "keys"),
    ("edge:gpio@1", "open"),
    ("edge:gpio@1", "set"),
    ("edge:gpio@1", "get"),
    ("edge:gpio@1", "watch"),
    ("edge:cloud@1", "publish"),
];

/// The capabilities `module` imports a function of (C2 §5.1): for each of
/// its import modules `edge:<cap>@<n>`, the `<cap>`, once. A module that
/// [`refusal`] takes has no other import modules.
pub fn capabilities(module: &[u8]) -> Vec<&str> {
    let mut found = Vec::new();
    let Some(mut rest) = module.strip_prefix(b"\0asm").and_then(|rest| rest.get(4..)) else {
        return found;
    };
    while let Some((&id, after)) = rest.split_first() {
        rest = after;
        let Some((mut section, after)) =
            leb(&mut rest).and_then(|size| rest.split_at_checked(size as usize))
        else {
            break;
        };
        rest = after;
        if id != 2 {
            continue;
        }
        for _ in 0..leb(&mut section).unwrap_or(0) {
            let (Some(from), Some(_)) = (name(&mut section), name(&mut section)) else {
                return found;
            };
            // The kind, then the function's type: `refusal` has seen that
            // it is a function.
            section = section.get(1..).unwrap_or_default();
            if leb(&mut section).is_none() {
                return found;
            }
            let cap = from
                .strip_prefix("edge:")
                .and_then(|rest| rest.split_once('@'))
                .map(|(cap, _)| cap);
            if let Some(cap) = cap.filter(|cap| !found.contains(cap)) {
                found.push(cap);
            }
        }
    }
    found
}

/// Why a device does not take `module` on the development channel, if it
/// does not: it is not WebAssembly bytecode, it imports what the host does
/// not have (C2 §1), or the runtime would run its code while instantiating
/// it. WAMR calls a start function and the exports
/// `__post_instantiate`, `__wasm_call_ctors` and `_initialize` before the
/// instance exists for the host, and so before the host could stop a loop
/// in them. A container's code starts at `_start` (contract C2 §2).
///
/// A module that is malformed is not refused here: the runtime's loader
/// does that, with a better reason.
pub fn refusal(module: &[u8]) -> Option<String> {
    const EAGER: [&str; 3] = ["__post_instantiate", "__wasm_call_ctors", "_initialize"];
    let Some(mut rest) = module.strip_prefix(b"\0asm") else {
        return Some("not a WebAssembly module (a compiled AOT file is not taken yet)".into());
    };
    rest = rest.get(4..)?;
    while let Some((&id, after)) = rest.split_first() {
        rest = after;
        let size = leb(&mut rest)? as usize;
        let (mut section, after) = rest.split_at_checked(size)?;
        rest = after;
        match id {
            8 => return Some("it has a start function, which would run before `_start`".into()),
            2 => {
                for _ in 0..leb(&mut section)? {
                    let from = name(&mut section)?;
                    let what = name(&mut section)?;
                    let (&kind, after) = section.split_first()?;
                    section = after;
                    if kind != 0 {
                        return Some(format!(
                            "it imports `{from}`.`{what}`, which is not a function: a container imports functions only"
                        ));
                    }
                    // The function's type; the host checks it when it links.
                    leb(&mut section)?;
                    if !HOST_API.contains(&(from, what)) {
                        return Some(format!(
                            "it imports `{from}`.`{what}`, which this host does not have"
                        ));
                    }
                }
            }
            7 => {
                for _ in 0..leb(&mut section)? {
                    let len = leb(&mut section)? as usize;
                    let (name, after) = section.split_at_checked(len)?;
                    // The kind of the export, then its index.
                    section = after.get(1..)?;
                    leb(&mut section)?;
                    if EAGER.iter().any(|eager| eager.as_bytes() == name) {
                        return Some(
                            "it exports a function the runtime would run before `_start` \
                             (`__post_instantiate`, `__wasm_call_ctors` or `_initialize`)"
                                .into(),
                        );
                    }
                }
            }
            _ => {}
        }
    }
    None
}

/// Reads a name, a length and that many bytes of UTF-8, from the front of
/// `input`. One that is not UTF-8 reads as a name no host has.
fn name<'a>(input: &mut &'a [u8]) -> Option<&'a str> {
    let len = leb(input)? as usize;
    let (name, rest) = input.split_at_checked(len)?;
    *input = rest;
    Some(core::str::from_utf8(name).unwrap_or("\u{fffd}"))
}

/// Reads an unsigned LEB128 number of at most 32 bits from the front of
/// `input`.
fn leb(input: &mut &[u8]) -> Option<u32> {
    let mut value = 0u64;
    for shift in (0..35).step_by(7) {
        let (&byte, rest) = input.split_first()?;
        *input = rest;
        value |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return u32::try_from(value).ok();
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEADER: &[u8] = b"\0asm\x01\0\0\0";

    fn module(sections: &[(u8, &[u8])]) -> Vec<u8> {
        let mut out = HEADER.to_vec();
        for (id, body) in sections {
            out.push(*id);
            out.push(u8::try_from(body.len()).expect("a short section"));
            out.extend_from_slice(body);
        }
        out
    }

    /// An export section with one function export of this name.
    fn exports(name: &str) -> Vec<u8> {
        let mut out = vec![1, u8::try_from(name.len()).expect("a short name")];
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(&[0, 0]);
        out
    }

    #[test]
    fn a_plain_module_is_taken() {
        assert_eq!(refusal(HEADER), None);
        assert_eq!(
            refusal(&module(&[(1, &[0]), (7, &exports("_start"))])),
            None
        );
        // A custom section whose content looks like a start section.
        assert_eq!(refusal(&module(&[(0, &[8, 1, 0])])), None);
    }

    #[test]
    fn what_is_not_bytecode_is_refused() {
        assert!(refusal(b"").is_some());
        assert!(refusal(b"\0aot\x03\0\0\0").is_some());
        assert!(refusal(b"hello").is_some());
    }

    #[test]
    fn code_that_runs_at_instantiation_is_refused() {
        assert!(refusal(&module(&[(8, &[0])])).is_some());
        for name in ["__post_instantiate", "__wasm_call_ctors", "_initialize"] {
            let section = exports(name);
            assert!(refusal(&module(&[(7, &section)])).is_some(), "{name}");
        }
        // After another export and another section.
        let mut two = vec![2, 6];
        two.extend_from_slice(b"_start\0\0");
        two.push(11);
        two.extend_from_slice(b"_initialize\0\x01");
        assert!(refusal(&module(&[(1, &[0]), (7, &two)])).is_some());
    }

    /// An import section with one import of this kind.
    fn imports(from: &str, what: &str, kind: &[u8]) -> Vec<u8> {
        let mut out = vec![1];
        for name in [from, what] {
            out.push(u8::try_from(name.len()).expect("a short name"));
            out.extend_from_slice(name.as_bytes());
        }
        out.extend_from_slice(kind);
        out
    }

    #[test]
    fn the_capabilities_of_a_module_are_those_of_its_imports() {
        assert_eq!(capabilities(HEADER), Vec::<&str>::new());
        assert_eq!(capabilities(b"not a module"), Vec::<&str>::new());
        // Three imports of two modules.
        let mut section = vec![3];
        for (from, what) in [
            ("edge:kv@1", "open"),
            ("edge:core@1", "poll"),
            ("edge:kv@1", "get"),
        ] {
            section.extend_from_slice(&imports(from, what, &[0, 0])[1..]);
        }
        assert_eq!(
            capabilities(&module(&[(1, &[0]), (2, &section)])),
            ["kv", "core"]
        );
        // Cut short: what was read of it.
        let cut = module(&[(2, &section[..section.len() - 3])]);
        assert_eq!(capabilities(&cut), ["kv", "core"]);
    }

    #[test]
    fn only_the_host_s_functions_may_be_imported() {
        for (from, what) in HOST_API {
            let section = imports(from, what, &[0, 0]);
            assert_eq!(refusal(&module(&[(2, &section)])), None, "{from}.{what}");
        }
        let refused = |from: &str, what: &str, kind: &[u8]| {
            refusal(&module(&[(2, &imports(from, what, kind))])).expect("refused")
        };
        // The stand-in of the first firmware, a function the host lacks,
        // WASI, and a name that is not text.
        assert!(refused("edge", "log", &[0, 0]).contains("`edge`.`log`"));
        assert!(refused("edge:core@1", "spawn", &[0, 0]).contains("does not have"));
        assert!(refused("wasi_snapshot_preview1", "fd_write", &[0, 0]).contains("fd_write"));
        let mut odd = vec![1, 1, 0xff, 1, b'x', 0, 0];
        assert!(refusal(&module(&[(2, &odd)])).is_some());
        odd[2] = b'e';
        assert!(refusal(&module(&[(2, &odd)])).is_some());
        // A memory, a table and a global, also under a name the host has.
        assert!(refused("edge:core@1", "poll", &[2, 0, 1]).contains("not a function"));
        assert!(refused("env", "table", &[1, 0x70, 0, 1]).contains("not a function"));
        assert!(refused("env", "g", &[3, 0x7f, 0]).contains("not a function"));
    }

    #[test]
    fn a_malformed_module_is_left_to_the_loader() {
        let good = module(&[(1, &[0]), (7, &exports("_start")), (10, &[0])]);
        for cut in HEADER.len()..good.len() {
            assert_eq!(refusal(&good[..cut]), None, "cut at {cut}");
        }
        // A section longer than the file, and a number that never ends.
        assert_eq!(refusal(&module(&[(7, &[0xff, 0xff, 0xff])])), None);
        let mut endless = HEADER.to_vec();
        endless.extend_from_slice(&[7, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80]);
        assert_eq!(refusal(&endless), None);
    }

    #[test]
    fn leb_numbers() {
        let mut input: &[u8] = &[0xe5, 0x8e, 0x26, 9];
        assert_eq!(leb(&mut input), Some(624_485));
        assert_eq!(input, [9]);
        assert_eq!(
            leb(&mut &[0xff, 0xff, 0xff, 0xff, 0x0f][..]),
            Some(u32::MAX)
        );
        assert_eq!(leb(&mut &[0xff, 0xff, 0xff, 0xff, 0x7f][..]), None);
        assert_eq!(leb(&mut &[0x80][..]), None);
    }
}
