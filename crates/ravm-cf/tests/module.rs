//! The module as a host is given it (contract 07 §1.1): what it imports
//! and exports, read from the file, and how large it is.
//!
//! The test builds the module itself, with the profile `wasm-release`,
//! as a host's build does.

use std::path::PathBuf;
use std::process::Command;

/// The most the module may weigh. The runtime without the boundary was
/// 562,441 bytes (`docs/ravm/platform.md` §8.1); with it, it was 576,108
/// bytes when this bound was first set, at 640,000. It is raised by
/// hand, with the reason, and `platform.md` §8.1 with it: to 720,000
/// with the channels of M7, where the module was 609,199 bytes with
/// messages between shards, 646,982 with links, monitors and exits
/// between them (contract 08 §4), 654,246 with the limits of a channel
/// (§8) and 668,394 with the calls of the boundary for channels (§10);
/// and to 800,000 with the host calls of M8 (contract 09), where it was
/// 676,031 bytes with the immediate ones, 743,809 with the requests of
/// the asynchronous ones, their checks and their rows, and is 769,444
/// with the calls of the boundary for them (contract 09 §9). With the
/// releases of M8 (specification §11) it is 788,641; and to 840,000
/// with the actors that wait for a module and the releases that are
/// taken away (contract 07 §3.10), where it is 802,780.
const MAX_BYTES: usize = 840_000;

/// The functions the module exports (contract 07 §2.1, §3, §5; contract
/// 08 §10).
const EXPORTS: [&str; 33] = [
    "ravm_abi",
    "ravm_absent",
    "ravm_acked",
    "ravm_advance",
    "ravm_batch",
    "ravm_begun",
    "ravm_busy",
    "ravm_channels",
    "ravm_check_store",
    "ravm_deliver",
    "ravm_fetching",
    "ravm_hold",
    "ravm_input",
    "ravm_inspect",
    "ravm_levels",
    "ravm_load",
    "ravm_next_timer",
    "ravm_open",
    "ravm_output",
    "ravm_persist",
    "ravm_release",
    "ravm_resources",
    "ravm_result",
    "ravm_retire",
    "ravm_run",
    "ravm_send",
    "ravm_spawn",
    "ravm_start",
    "ravm_status",
    "ravm_take",
    "ravm_trace",
    "ravm_tracing",
    "ravm_whereis",
];

/// The functions it imports from `ravm_host` (contract 07 §4).
const IMPORTS: [&str; 7] = ["commit", "get", "log", "next", "prev", "random", "take"];

/// The globals the toolchain exports beside what the contract names.
const TOOLCHAIN: [&str; 2] = ["__data_end", "__heap_base"];

/// Builds the module and gives its bytes.
fn module() -> Vec<u8> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let target = root.join("target");
    let built = Command::new(env!("CARGO"))
        .current_dir(&root)
        .args(["build", "--locked", "--profile", "wasm-release"])
        .args(["--target", "wasm32-unknown-unknown", "-p", "ravm-cf"])
        .arg("--target-dir")
        .arg(&target)
        .status()
        .expect("cargo runs");
    assert!(built.success(), "the module builds");
    std::fs::read(target.join("wasm32-unknown-unknown/wasm-release/ravm_cf.wasm"))
        .expect("the module is there")
}

/// A reader of the binary format of Wasm, as far as the import and the
/// export section need it.
struct Bytes<'a>(&'a [u8]);

impl<'a> Bytes<'a> {
    fn byte(&mut self) -> u8 {
        let (first, rest) = self.0.split_first().expect("a byte");
        self.0 = rest;
        *first
    }

    fn number(&mut self) -> usize {
        let (mut value, mut shift) = (0usize, 0);
        loop {
            let byte = self.byte();
            value |= usize::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                return value;
            }
            shift += 7;
        }
    }

    fn take(&mut self, length: usize) -> &'a [u8] {
        let (taken, rest) = self.0.split_at(length);
        self.0 = rest;
        taken
    }

    fn name(&mut self) -> String {
        let length = self.number();
        String::from_utf8(self.take(length).to_vec()).expect("a name")
    }

    /// The limits of a memory or a table.
    fn limits(&mut self) {
        let flags = self.byte();
        self.number();
        if flags & 1 == 1 {
            self.number();
        }
    }
}

/// An import: the name of its module, its own name, and its kind.
type Import = (String, String, u8);

/// What a module imports and exports: each import with its module name
/// and kind, and each export with its kind (0 a function, 2 a memory, 3
/// a global).
fn boundary(module: &[u8]) -> (Vec<Import>, Vec<(String, u8)>) {
    assert_eq!(&module[..8], b"\0asm\x01\0\0\0", "a Wasm module");
    let mut bytes = Bytes(&module[8..]);
    let (mut imports, mut exports) = (Vec::new(), Vec::new());
    while !bytes.0.is_empty() {
        let id = bytes.byte();
        let length = bytes.number();
        let mut section = Bytes(bytes.take(length));
        match id {
            2 => {
                for _ in 0..section.number() {
                    let (from, name) = (section.name(), section.name());
                    let kind = section.byte();
                    match kind {
                        0 => {
                            section.number();
                        }
                        1 => {
                            section.byte();
                            section.limits();
                        }
                        2 => section.limits(),
                        _ => {
                            section.byte();
                            section.byte();
                        }
                    }
                    imports.push((from, name, kind));
                }
            }
            7 => {
                for _ in 0..section.number() {
                    let name = section.name();
                    let kind = section.byte();
                    section.number();
                    exports.push((name, kind));
                }
            }
            _ => {}
        }
    }
    (imports, exports)
}

#[test]
fn the_module_imports_and_exports_what_the_contract_says_and_no_more() {
    let module = module();
    let (mut imports, exports) = boundary(&module);
    imports.sort();
    let expected: Vec<_> = IMPORTS
        .iter()
        .map(|name| (String::from("ravm_host"), String::from(*name), 0))
        .collect();
    assert_eq!(imports, expected);

    let of = |kind: u8| {
        let mut names: Vec<&str> = exports
            .iter()
            .filter(|(_, exported)| *exported == kind)
            .map(|(name, _)| name.as_str())
            .collect();
        names.sort_unstable();
        names
    };
    let mut functions = EXPORTS.to_vec();
    functions.sort_unstable();
    assert_eq!(of(0), functions);
    assert_eq!(of(2), ["memory"]);
    assert!(of(3).iter().all(|name| TOOLCHAIN.contains(name)));
    assert_eq!(of(0).len() + of(2).len() + of(3).len(), exports.len());

    assert!(
        module.len() <= MAX_BYTES,
        "the module is {} bytes, over the {MAX_BYTES} it may be",
        module.len()
    );
}
