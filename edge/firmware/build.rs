//! Build script: ESP-IDF environment, plus the development Wi-Fi credentials
//! and pairing token, read from the git-ignored `dev.local.toml` (until
//! provisioning and `edge pair` exist).

use std::fs;

fn main() {
    embuild::espidf::sysenv::output();

    println!("cargo:rerun-if-changed=dev.local.toml");
    // A line parser for `key = "value"` lines, not TOML: a value has no
    // escaped quotes, and may be followed by a comment. Enough until
    // provisioning (C5) replaces it. The `edge` command reads the token from
    // the same file with the same rule (`edge_proto::local_value`).
    let text = fs::read_to_string("dev.local.toml").unwrap_or_default();
    let field = |key: &str| {
        let value = text
            .lines()
            .filter_map(|l| l.split_once('='))
            .find(|(k, _)| k.trim() == key)
            .map_or("", |(_, v)| v.trim());
        match value.strip_prefix('"') {
            Some(quoted) => quoted.split_once('"').map_or("", |(inside, _)| inside),
            None => value.split('#').next().unwrap_or_default().trim_end(),
        }
        .to_string()
    };
    let (ssid, password, token) = (field("ssid"), field("password"), field("token"));
    assert!(
        ssid.len() <= 32,
        "dev.local.toml: ssid is longer than 32 bytes"
    );
    assert!(
        password.len() <= 64,
        "dev.local.toml: password is longer than 64 bytes"
    );
    assert!(
        token.is_empty() || (token.len() == 64 && token.bytes().all(|b| b.is_ascii_hexdigit())),
        "dev.local.toml: token is not 64 hexadecimal digits (make one with `openssl rand -hex 32`)"
    );
    // Into a generated source file, not `cargo:rustc-env`: what a build
    // script prints is kept in target/ and shown by `cargo build -vv` and in
    // CI logs, and the password must not be in any of them.
    let out = std::env::var("OUT_DIR").expect("cargo sets OUT_DIR");
    fs::write(
        format!("{out}/local.rs"),
        format!(
            "const SSID: &str = {ssid:?};\nconst PASSWORD: &str = {password:?};\nconst TOKEN: &str = {token:?};\n"
        ),
    )
    .expect("write local.rs to OUT_DIR");

    // The container run at boot, built separately (wasm32, the repository toolchain):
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
