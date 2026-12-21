//! Build script: ESP-IDF environment, plus development Wi-Fi credentials
//! read from the git-ignored `wifi.local.toml` (until provisioning exists).

use std::fs;

fn main() {
    embuild::espidf::sysenv::output();

    println!("cargo:rerun-if-changed=wifi.local.toml");
    // A line parser for `key = "value"` lines, not TOML: no comments after a
    // value, no escaped quotes. Enough until provisioning (C5) replaces it.
    let text = fs::read_to_string("wifi.local.toml").unwrap_or_default();
    let field = |key: &str| {
        text.lines()
            .filter_map(|l| l.split_once('='))
            .find(|(k, _)| k.trim() == key)
            .map(|(_, v)| v.trim().trim_matches('"').to_string())
            .unwrap_or_default()
    };
    let (ssid, password) = (field("ssid"), field("password"));
    assert!(
        ssid.len() <= 32,
        "wifi.local.toml: ssid is longer than 32 bytes"
    );
    assert!(
        password.len() <= 64,
        "wifi.local.toml: password is longer than 64 bytes"
    );
    // Into a generated source file, not `cargo:rustc-env`: what a build
    // script prints is kept in target/ and shown by `cargo build -vv` and in
    // CI logs, and the password must not be in any of them.
    let out = std::env::var("OUT_DIR").expect("cargo sets OUT_DIR");
    fs::write(
        format!("{out}/wifi.rs"),
        format!("const SSID: &str = {ssid:?};\nconst PASSWORD: &str = {password:?};\n"),
    )
    .expect("write wifi.rs to OUT_DIR");

    // The test container, built separately (wasm32, the repository toolchain):
    //   cd ../guests/hello && cargo build --release
    let manifest = std::env::var("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR");
    let hello =
        format!("{manifest}/../guests/hello/target/wasm32-unknown-unknown/release/hello.wasm");
    assert!(
        std::path::Path::new(&hello).exists(),
        "missing {hello}: run `cargo build --release` in guests/hello first"
    );
    println!("cargo:rerun-if-changed={hello}");
    println!("cargo:rustc-env=EDGE_HELLO_WASM={hello}");
}
