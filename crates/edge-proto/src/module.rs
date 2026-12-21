//! What the development channel checks of a module before a device
//! instantiates it.

/// Why a device does not take `module` on the development channel, if it
/// does not: it is not WebAssembly bytecode, or the runtime would run its
/// code while instantiating it. WAMR calls a start function and the exports
/// `__post_instantiate`, `__wasm_call_ctors` and `_initialize` before the
/// instance exists for the host, and so before the host could stop a loop
/// in them. A container's code starts at `_start` (contract C2 §2).
///
/// A module that is malformed is not refused here: the runtime's loader
/// does that, with a better reason.
pub fn refusal(module: &[u8]) -> Option<&'static str> {
    const EAGER: [&str; 3] = ["__post_instantiate", "__wasm_call_ctors", "_initialize"];
    let Some(mut rest) = module.strip_prefix(b"\0asm") else {
        return Some("not a WebAssembly module (a compiled AOT file is not taken yet)");
    };
    rest = rest.get(4..)?;
    while let Some((&id, after)) = rest.split_first() {
        rest = after;
        let size = leb(&mut rest)? as usize;
        let (mut section, after) = rest.split_at_checked(size)?;
        rest = after;
        match id {
            8 => return Some("it has a start function, which would run before `_start`"),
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
                             (`__post_instantiate`, `__wasm_call_ctors` or `_initialize`)",
                        );
                    }
                }
            }
            _ => {}
        }
    }
    None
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
