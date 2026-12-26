//! Builds the file system a new sandbox starts with.

use alloc::string::String;
use alloc::vec::Vec;

use crate::fs::{Dev, Errno, Fs};
use crate::kernel::{ExecRequest, ExitStatus, Limits, Sandbox};

/// The environment a command gets unless the caller gives another.
pub fn default_env() -> Vec<String> {
    [
        "PATH=/usr/local/bin:/usr/bin:/bin",
        "HOME=/root",
        "USER=root",
        "PWD=/work",
        "LANG=C.UTF-8",
    ]
    .iter()
    .map(|s| String::from(*s))
    .collect()
}

/// The directories, devices and account files every image has.
pub fn skeleton(quota: u64) -> Result<Fs, Errno> {
    let mut fs = Fs::new(quota);
    for dir in [
        "/bin",
        "/usr/bin",
        "/usr/local/bin",
        "/etc",
        "/dev",
        "/proc",
        "/root",
        "/work",
    ] {
        fs.mkdir_p(dir.as_bytes(), 0o755)?;
    }
    fs.mkdir_p(b"/tmp", 0o1777)?;
    fs.mknod(b"/dev/null", Dev::Null)?;
    fs.mknod(b"/dev/zero", Dev::Zero)?;
    fs.mknod(b"/dev/full", Dev::Full)?;
    fs.mknod(b"/dev/random", Dev::Random)?;
    fs.mknod(b"/dev/urandom", Dev::Random)?;
    fs.write_file(b"/etc/passwd", b"root:x:0:0:root:/root:/bin/sh\n", 0o644)?;
    fs.write_file(b"/etc/group", b"root:x:0:\n", 0o644)?;
    fs.write_file(b"/etc/hostname", b"sandbox\n", 0o644)?;
    fs.write_file(b"/proc/mounts", b"sandbox / tmpfs rw 0 0\n", 0o444)?;
    fs.symlink(b"/etc/mtab", b"/proc/mounts")?;
    Ok(fs)
}

/// An image with BusyBox: `busybox` is a static RISC-V 64 BusyBox binary. It
/// is installed as `/bin/busybox` with a link in `/bin` for each of its
/// applets; the list of applets comes from running `busybox --list` here.
pub fn with_busybox(quota: u64, busybox: &[u8]) -> Result<Fs, Errno> {
    let mut fs = skeleton(quota)?;
    fs.write_file(b"/bin/busybox", busybox, 0o755)?;
    let mut sandbox = Sandbox::new(fs, Limits::default());
    let result = sandbox.exec(&ExecRequest {
        argv: alloc::vec!["/bin/busybox".into(), "--list".into()],
        cwd: "/".into(),
        max_instructions: 50_000_000,
        ..ExecRequest::default()
    })?;
    if result.status != ExitStatus::Exited(0) {
        return Err(Errno::ENOEXEC);
    }
    let mut fs = sandbox.fs;
    for applet in result
        .stdout
        .split(|&b| b == b'\n')
        .filter(|a| !a.is_empty())
    {
        let mut path = b"/bin/".to_vec();
        path.extend_from_slice(applet);
        if applet != b"busybox" {
            fs.symlink(&path, b"busybox")?;
        }
    }
    Ok(fs)
}
