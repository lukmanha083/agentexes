//! Assembles the library's RASM sources into modules.
//!
//! Every `rasm/*.rasm` becomes a validated module in `OUT_DIR`, and
//! `modules.rs` there lists them by name. A source that does not assemble
//! fails the build, with its file and line.

use std::fmt::Write as _;
use std::path::PathBuf;
use std::{env, fs};

use ravm_format::module::DEFAULT_MAX_MODULE_BYTES;
use ravm_format::rasm::assemble;

fn main() {
    println!("cargo::rerun-if-changed=rasm");
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("cargo sets OUT_DIR"));
    let sources: Vec<PathBuf> = fs::read_dir("rasm")
        .expect("the directory rasm")
        .map(|entry| entry.expect("an entry of rasm").path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "rasm")
        })
        .collect();
    // The file's order is not the order of the names: `a.b` is behind `a`.
    let mut modules = Vec::new();
    for path in sources {
        let text = fs::read_to_string(&path).expect("a source that can be read");
        let module = match assemble(&text, DEFAULT_MAX_MODULE_BYTES) {
            Ok(module) => module,
            Err(error) => panic!(
                "{}:{}: {error} ({:?})",
                path.display(),
                error.line,
                error.kind
            ),
        };
        // A module is found by the name it has, so its file has that name.
        let stem = path.file_stem().and_then(|stem| stem.to_str());
        assert_eq!(
            stem,
            Some(module.name()),
            "{}: the file is not named as its module",
            path.display()
        );
        let file = out.join(format!("{}.ravm", module.name()));
        fs::write(&file, module.as_bytes()).expect("a module that can be written");
        modules.push((module.name().to_string(), file));
    }
    modules.sort();
    let mut list = String::from("&[\n");
    for (name, file) in modules {
        writeln!(
            list,
            "    Module {{ name: {name:?}, bytes: include_bytes!({file:?}) }},"
        )
        .expect("a string takes what is written");
    }
    list.push_str("]\n");
    fs::write(out.join("modules.rs"), list).expect("a list that can be written");
}
