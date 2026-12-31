//! Runs one shell command in a new sandbox and prints what it produced.
//!
//! `sandbox-cli <busybox> [--trace] [--stats] [--stdin] [--overlay <dir>]... <command>`
//!
//! `sandbox-cli <busybox> [--overlay <dir>]... --image <file>` writes the image
//! to a file instead, for the Durable Object adapter to start from.
//!
//! `--overlay` copies a directory of the host over the image's root, for
//! instance the unpacked files of Alpine packages.

use std::io::{Read, Write};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use sandbox_core::{ExecRequest, Limits, Sandbox, image};

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let trace = take_flag(&mut args, "--trace");
    let stats = take_flag(&mut args, "--stats");
    let pipe_stdin = take_flag(&mut args, "--stdin");
    let mut overlays = Vec::new();
    let mut usage = false;
    while let Some(i) = args.iter().position(|a| a == "--overlay") {
        args.remove(i);
        if i < args.len() {
            overlays.push(args.remove(i));
        } else {
            usage = true;
        }
    }
    // Either `<busybox> <command>` or `<busybox> --image <file>`.
    let well_formed = match args.as_slice() {
        [_, command] => command != "--image",
        [_, flag, _] => flag == "--image",
        _ => false,
    };
    if usage || !well_formed {
        eprintln!(
            "usage: sandbox-cli <busybox> [--trace] [--stats] [--stdin] [--overlay <dir>]... <command>"
        );
        std::process::exit(2);
    }
    let busybox = std::fs::read(&args[0]).expect("cannot read the BusyBox binary");
    let fs = image::with_busybox(256 << 20, &busybox).expect("cannot build the image");
    let mut fs = fs;
    for dir in &overlays {
        overlay(&mut fs, std::path::Path::new(dir), "");
    }
    if args.len() == 3 {
        // Write the image instead of running a command in it.
        std::fs::write(&args[2], fs.snapshot()).expect("cannot write the image");
        return;
    }
    let mut sandbox = Sandbox::new(fs, Limits::default());
    sandbox.trace = trace;
    let mut stdin = Vec::new();
    if pipe_stdin {
        std::io::stdin()
            .read_to_end(&mut stdin)
            .expect("cannot read standard input");
    }
    let realtime_ns = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as u64);
    let started = Instant::now();
    let result = sandbox
        .exec(&ExecRequest {
            argv: vec!["/bin/sh".into(), "-c".into(), args[1].clone()],
            env: image::default_env(),
            cwd: "/work".into(),
            stdin,
            max_instructions: 20_000_000_000,
            realtime_ns,
            seed: realtime_ns,
        })
        .expect("cannot start the command");
    let elapsed = started.elapsed();
    for line in &sandbox.trace_log {
        eprintln!("{line}");
    }
    std::io::stdout()
        .write_all(&result.stdout)
        .expect("cannot write");
    std::io::stderr()
        .write_all(&result.stderr)
        .expect("cannot write");
    if stats {
        let secs = elapsed.as_secs_f64();
        eprintln!(
            "status {:?}; {} instructions in {:.3} s ({:.1} MIPS); peak memory {} KiB; unknown system calls {:?}",
            result.status,
            result.instructions,
            secs,
            result.instructions as f64 / secs / 1e6,
            result.peak_memory / 1024,
            result.unknown_syscalls,
        );
    }
    std::process::exit(result.code());
}

fn take_flag(args: &mut Vec<String>, flag: &str) -> bool {
    let before = args.len();
    args.retain(|a| a != flag);
    args.len() != before
}

/// Overlays need the host's file modes and links, which only Unix has.
#[cfg(not(unix))]
fn overlay(_: &mut sandbox_core::Fs, _: &std::path::Path, _: &str) {
    eprintln!("--overlay is supported on Unix hosts only");
    std::process::exit(2);
}

/// Copies the host directory `dir` into the image at `at`.
#[cfg(unix)]
fn overlay(fs: &mut sandbox_core::Fs, dir: &std::path::Path, at: &str) {
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::PermissionsExt;
    for entry in std::fs::read_dir(dir).expect("cannot read the overlay") {
        let entry = entry.expect("cannot read the overlay");
        let path = format!("{at}/{}", entry.file_name().to_string_lossy());
        let meta = entry.metadata().expect("cannot read the overlay");
        if meta.is_dir() {
            fs.mkdir_p(path.as_bytes(), 0o755)
                .expect("cannot create a directory");
            overlay(fs, &entry.path(), &path);
        } else if meta.is_symlink() {
            let target = std::fs::read_link(entry.path()).expect("cannot read a link");
            if let Ok(old) = fs.resolve(b"/", path.as_bytes(), false)
                && old.ino.is_some()
            {
                fs.unlink(old.parent, &old.name, 0)
                    .expect("cannot replace a file");
            }
            fs.symlink(path.as_bytes(), target.as_os_str().as_bytes())
                .expect("cannot link");
        } else {
            let data = std::fs::read(entry.path()).expect("cannot read a file");
            if let Ok(old) = fs.resolve(b"/", path.as_bytes(), false)
                && old.ino.is_some()
            {
                fs.unlink(old.parent, &old.name, 0)
                    .expect("cannot replace a file");
            }
            fs.write_file(path.as_bytes(), &data, meta.permissions().mode() & 0o7777)
                .expect("cannot write a file");
        }
    }
}
