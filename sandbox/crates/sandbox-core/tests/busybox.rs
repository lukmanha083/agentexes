//! Runs shell commands on a real BusyBox (Alpine's static RISC-V 64 build,
//! `assets/busybox-riscv64`) and checks what they produce.

use sandbox_core::{ExecRequest, ExecResult, ExitStatus, Fs, Limits, Sandbox, Step, image};

const BUSYBOX: &[u8] = include_bytes!("../../../assets/busybox-riscv64");

fn sandbox_with(limits: Limits, quota: u64) -> Sandbox {
    let fs = image::with_busybox(quota, BUSYBOX).expect("image");
    Sandbox::new(fs, limits)
}

fn sandbox() -> Sandbox {
    sandbox_with(Limits::default(), 64 << 20)
}

fn request(cmd: &str) -> ExecRequest {
    ExecRequest {
        argv: vec!["/bin/sh".into(), "-c".into(), cmd.into()],
        env: image::default_env(),
        cwd: "/work".into(),
        stdin: Vec::new(),
        max_instructions: 2_000_000_000,
        realtime_ns: 1_800_000_000 * 1_000_000_000,
        seed: 42,
    }
}

fn run(sb: &mut Sandbox, cmd: &str) -> ExecResult {
    sb.exec(&request(cmd)).expect("start")
}

/// Runs `cmd` in a new sandbox; it must exit with 0, print nothing on
/// standard error and use only implemented system calls.
fn sh(cmd: &str) -> String {
    let r = run(&mut sandbox(), cmd);
    let out = String::from_utf8_lossy(&r.stdout).into_owned();
    let err = String::from_utf8_lossy(&r.stderr);
    assert_eq!(
        r.status,
        ExitStatus::Exited(0),
        "{cmd}\nstdout: {out}\nstderr: {err}"
    );
    assert_eq!(err, "", "{cmd}");
    assert_eq!(r.unknown_syscalls, Vec::<u64>::new(), "{cmd}");
    out
}

#[test]
fn pipes_and_text_tools() {
    assert_eq!(sh("echo hello"), "hello\n");
    assert_eq!(
        sh("printf 'b\\na\\nc\\n' | sort | tr a-z A-Z | paste -sd,"),
        "A,B,C\n"
    );
    assert_eq!(sh("seq 1 10 | grep -c 1"), "2\n");
    assert_eq!(sh("echo 'a b c' | sed 's/b/X/' | cut -d' ' -f2"), "X\n");
    assert_eq!(sh("seq 1 1000 | wc -l"), "1000\n");
    assert_eq!(sh("echo one two | awk '{print $2, NF}'"), "two 2\n");
    assert_eq!(
        sh("printf 'x\\ny\\n' | while read l; do echo \"<$l>\"; done"),
        "<x>\n<y>\n"
    );
    assert_eq!(sh("echo abc | md5sum | cut -c1-8"), "0bee89b0\n");
    assert_eq!(sh("echo hi | gzip | gunzip"), "hi\n");
    assert_eq!(sh("echo x | xargs echo y"), "y x\n");
    assert_eq!(sh("echo $(echo nested $(echo deep))"), "nested deep\n");
}

#[test]
fn integer_and_floating_point_arithmetic() {
    assert_eq!(
        sh("echo $((6 * 7)) $((1 << 40)) $((-7 / 2)) $((-7 % 3))"),
        "42 1099511627776 -3 -1\n"
    );
    assert_eq!(
        sh("seq 1 1000 | awk '{s += $1} END {print s, s / NR}'"),
        "500500 500.5\n"
    );
    assert_eq!(
        sh("awk 'BEGIN {printf \"%.6f %.3f %d %e\\n\", sqrt(2), 10 / 3, int(-7.9), 12345.678}'"),
        "1.414214 3.333 -7 1.234568e+04\n"
    );
    assert_eq!(
        sh("awk 'BEGIN {print 1e300 * 1e10, -1e300 * 1e10, log(-1)}'"),
        "inf -inf nan\n"
    );
    assert_eq!(
        sh("awk 'BEGIN {print 0.1 + 0.2 == 0.3, 2 ^ 53 + 1, exp(1)}'"),
        "0 9007199254740992 2.71828\n"
    );
    assert_eq!(
        sh("echo 'scale=30; 4*a(1)' | bc -l"),
        "3.141592653589793238462643383276\n"
    );
    assert_eq!(
        sh("printf '%5.2f|%x|%05d\\n' 3.14159 255 42"),
        " 3.14|ff|00042\n"
    );
    assert_eq!(
        sh("echo '3 10 2.5 -1' | tr ' ' '\\n' | sort -n | paste -sd' '"),
        "-1 2.5 3 10\n"
    );
}

#[test]
fn files_and_directories() {
    let out = sh(
        "mkdir -p a/b && echo data > a/b/f && cp a/b/f g && mv g h && ln h hard \
         && ln -s h soft && cat soft hard && stat -c '%n %s %h %F' h soft && find . | sort",
    );
    assert_eq!(
        out,
        "data\ndata\nh 5 2 regular file\nsoft 1 1 symbolic link\n.\n./a\n./a/b\n./a/b/f\n./hard\n./h\n./soft\n"
            .replace("./hard\n./h\n", "./h\n./hard\n")
    );
    assert_eq!(
        sh("echo a > f; echo b >> f; cat f; rm f; ls | wc -l"),
        "a\nb\n0\n"
    );
    assert_eq!(
        sh(
            "for i in $(seq 1 300); do : > /tmp/f$i; done; ls /tmp | wc -l; rm -rf /tmp/*; ls /tmp | wc -l"
        ),
        "300\n0\n"
    );
    assert_eq!(
        sh("cd /tmp && mkdir x && cd x && pwd && cd .. && rmdir x && pwd"),
        "/tmp/x\n/tmp\n"
    );
    assert_eq!(
        sh(
            "echo hi > f; chmod 600 f; stat -c %a f; touch -d '2020-01-02 03:04:05' f; stat -c %Y f"
        ),
        "600\n1577934245\n"
    );
    assert_eq!(
        sh("cat <<EOF > s\nline $((1 + 1))\nEOF\ncat s; wc -c < s"),
        "line 2\n7\n"
    );
    assert_eq!(
        sh("mkdir d; echo 1 > d/a; tar cf t.tar d; rm -r d; tar xf t.tar; cat d/a"),
        "1\n"
    );
    assert_eq!(
        sh("echo x > /dev/null; head -c 4 /dev/zero | od -An -tx1 | tr -d ' '"),
        "00000000\n"
    );
    assert_eq!(
        sh("mkdir d && mv d e && ls -d e && test ! -e d && echo gone"),
        "e\ngone\n"
    );
    assert_eq!(
        sh("df / | tail -1 | awk '{print $1}'; whoami; id -u; hostname; uname -m"),
        "sandbox\nroot\n0\nsandbox\nriscv64\n"
    );
}

#[test]
fn exit_codes_and_errors() {
    let mut sb = sandbox();
    assert_eq!(run(&mut sb, "exit 3").status, ExitStatus::Exited(3));
    assert_eq!(run(&mut sb, "false").code(), 1);
    let r = run(&mut sb, "nosuchcommand");
    assert_eq!(r.code(), 127);
    assert!(String::from_utf8_lossy(&r.stderr).contains("not found"));
    let r = run(&mut sb, "cat /nope");
    assert_eq!(r.code(), 1);
    assert!(String::from_utf8_lossy(&r.stderr).contains("No such file or directory"));
    assert_eq!(run(&mut sb, "kill -9 $$").status, ExitStatus::Signaled(9));
    assert_eq!(
        run(&mut sb, "false || echo recovered; true && echo yes").stdout,
        b"recovered\nyes\n"
    );
}

#[test]
fn signals_and_jobs() {
    assert_eq!(
        sh("trap 'echo got' USR1; kill -USR1 $$; echo after"),
        "got\nafter\n"
    );
    assert_eq!(sh("yes | head -2; echo done"), "y\ny\ndone\n");
    assert_eq!(
        sh("(sleep 2; echo slow) & echo fast; wait; echo end"),
        "fast\nslow\nend\n"
    );
    // The shell reports the killed job on standard error.
    assert_eq!(
        run(
            &mut sandbox(),
            "sleep 100 & pid=$!; kill $pid; wait $pid; echo $?"
        )
        .stdout,
        b"143\n"
    );
    assert_eq!(sh("(exit 7) & wait $!; echo $?"), "7\n");
    assert_eq!(sh("trap 'echo bye' EXIT; echo hi"), "hi\nbye\n");
    assert_eq!(
        run(&mut sandbox(), "timeout 1 sleep 50; echo $?").stdout,
        b"143\n"
    );
}

#[test]
fn time_is_virtual() {
    // An hour of sleep costs no real time; the clock still moves by an hour.
    let out = sh("a=$(date +%s); sleep 3600; b=$(date +%s); echo $((b - a)); date -u -d @$a +%Y");
    assert_eq!(out, "3600\n2027\n");
}

#[test]
fn scripts_run_through_their_interpreter() {
    let out = sh(
        "printf '#!/bin/sh\\necho \"script $1\"\\n' > s.sh; chmod +x s.sh; ./s.sh arg; \
         printf '#!/usr/bin/awk -f\\nBEGIN { print \"awk script\" }\\n' > a.awk; \
         ln -s /bin/busybox /usr/bin/awk; chmod +x a.awk; ./a.awk",
    );
    assert_eq!(out, "script arg\nawk script\n");
}

#[test]
fn standard_input_reaches_the_command() {
    let mut sb = sandbox();
    let mut req = request("tr a-z A-Z; echo end");
    req.stdin = b"piped in\n".to_vec();
    assert_eq!(sb.exec(&req).expect("start").stdout, b"PIPED IN\nend\n");
}

#[test]
fn files_outlive_commands_and_snapshots() {
    let mut sb = sandbox();
    run(
        &mut sb,
        "echo kept > /work/note; mkdir -p /work/d; ln -s ../note /work/d/l",
    );
    assert_eq!(run(&mut sb, "cat /work/d/l").stdout, b"kept\n");

    let snapshot = sb.fs.snapshot();
    let mut again = Sandbox::new(Fs::restore(&snapshot).expect("restore"), Limits::default());
    assert_eq!(
        run(&mut again, "cat /work/d/l; ls /bin | wc -l").stdout,
        run(&mut sb, "cat /work/d/l; ls /bin | wc -l").stdout
    );

    // Only what a command changed is reported as changed.
    sb.fs.take_changes();
    run(&mut sb, "echo more >> /work/note; rm /work/d/l");
    let (changed, removed) = sb.fs.take_changes();
    assert_eq!(removed.len(), 1);
    assert!(changed.len() <= 3, "{changed:?}");
}

#[test]
fn the_same_request_gives_the_same_result() {
    let cmd = "head -c 16 /dev/urandom | od -An -tx1; date +%s%N; seq 1 50 | awk '{s += $1 * 1.5} END {print s}'; ls -la /";
    let a = run(&mut sandbox(), cmd);
    let b = run(&mut sandbox(), cmd);
    assert_eq!(a.stdout, b.stdout);
    assert_eq!(a.instructions, b.instructions);
    assert_eq!(a.peak_memory, b.peak_memory);
    assert!(a.instructions > 100_000);
}

#[test]
fn a_command_that_never_ends_times_out() {
    let mut sb = sandbox();
    let mut req = request("while :; do :; done");
    req.max_instructions = 5_000_000;
    let r = sb.exec(&req).expect("start");
    assert_eq!(r.status, ExitStatus::Timeout);
    assert!(r.instructions <= 5_000_000 + 20_000);
    // The sandbox is usable afterwards.
    assert_eq!(run(&mut sb, "echo ok").stdout, b"ok\n");
}

#[test]
fn stepping_gives_the_same_result_as_running() {
    let cmd = "seq 1 200 | sort -rn | head -3";
    let whole = run(&mut sandbox(), cmd);
    let mut sb = sandbox();
    sb.start(&request(cmd)).expect("start");
    let mut steps = 0;
    let stepped = loop {
        steps += 1;
        if let Step::Done(r) = sb.step(1000) {
            break r;
        }
    };
    assert!(steps > 10);
    assert_eq!(stepped.stdout, whole.stdout);
    assert_eq!(stepped.stdout, b"200\n199\n198\n");
    assert_eq!(stepped.instructions, whole.instructions);
}

#[test]
fn memory_is_limited() {
    let mut sb = sandbox_with(
        Limits {
            memory_pages: 2048,
            ..Limits::default()
        },
        64 << 20,
    );
    let r = run(
        &mut sb,
        "awk 'BEGIN { while (1) a[i++] = \"xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx\" i }'; echo \"rc $?\"",
    );
    assert!(r.peak_memory <= 2048 * 4096);
    let out = String::from_utf8_lossy(&r.stdout);
    assert!(out.starts_with("rc ") && out != "rc 0\n", "{out}");
    assert_eq!(run(&mut sb, "echo ok").stdout, b"ok\n");
}

#[test]
fn output_processes_and_disk_are_limited() {
    let limits = Limits {
        output_bytes: 1000,
        processes: 8,
        ..Limits::default()
    };
    let mut sb = sandbox_with(limits, 3 << 20);
    let r = run(&mut sb, "seq 1 100000");
    assert_eq!(r.stdout.len(), 1000);
    assert!(r.truncated);

    // The shell gives up when it cannot fork; the sandbox goes on.
    let r = run(
        &mut sb,
        "for i in 1 2 3 4 5 6 7 8 9 10 11 12; do sleep 1000 & done; echo unreachable",
    );
    assert_ne!(r.status, ExitStatus::Exited(0));
    assert!(String::from_utf8_lossy(&r.stderr).contains("fork"));

    let r = run(
        &mut sb,
        "dd if=/dev/zero of=/work/big bs=1024 count=4096 2>&1; ls /work",
    );
    assert!(String::from_utf8_lossy(&r.stdout).contains("No space left"));
    assert_eq!(
        run(&mut sb, "rm /work/big; echo fits > /work/f; cat /work/f").stdout,
        b"fits\n"
    );
}

#[test]
fn a_crash_ends_the_process_not_the_sandbox() {
    let mut sb = sandbox();
    // A copy of BusyBox whose first instructions (at file offset 0x1d4, the
    // entry point) are zeros, which is not a valid instruction.
    run(
        &mut sb,
        "cp /bin/busybox bad; head -c 8 /dev/zero | dd of=bad bs=1 seek=468 conv=notrunc 2>/dev/null",
    );
    assert_eq!(run(&mut sb, "./bad; echo \"rc $?\"").stdout, b"rc 132\n");
    // A file that is not a program at all.
    run(&mut sb, "head -c 100 /dev/urandom > junk; chmod +x junk");
    assert_ne!(
        run(&mut sb, "./junk 2>/dev/null; echo \"rc $?\"").stdout,
        b"rc 0\n"
    );
    assert_eq!(run(&mut sb, "echo still here").stdout, b"still here\n");
}

#[test]
fn host_commands_are_run_by_the_host() {
    let mut sb = sandbox();
    sb.add_host_command("fetch", false).expect("add");
    sb.add_host_command("upper", true).expect("add");
    let mut calls = Vec::new();
    let r = sb
        .exec_with(&request("fetch https://example.com -q | tr a-z A-Z; echo lower | upper; fetch fail; echo \"rc $?\""), |call| {
            calls.push((call.name.clone(), call.argv.clone(), call.cwd.clone()));
            match (call.name.as_str(), call.argv.get(1).map(String::as_str)) {
                ("upper", _) => (call.stdin.to_ascii_uppercase(), Vec::new(), 0),
                ("fetch", Some("fail")) => (Vec::new(), b"fetch: refused\n".to_vec(), 22),
                _ => (b"<html>body</html>\n".to_vec(), Vec::new(), 0),
            }
        })
        .expect("start");
    assert_eq!(
        String::from_utf8_lossy(&r.stdout),
        "<HTML>BODY</HTML>\nLOWER\nrc 22\n"
    );
    assert_eq!(r.stderr, b"fetch: refused\n");
    assert_eq!(calls.len(), 3);
    assert_eq!(
        calls[0],
        (
            "fetch".into(),
            vec!["fetch".into(), "https://example.com".into(), "-q".into()],
            "/work".into()
        )
    );

    // A name that is not registered is not a command, whatever the file says.
    let r = run(
        &mut sb,
        "printf '#!/host/secret\\n' > x; chmod +x x; ./x; echo \"rc $?\"",
    );
    assert_eq!(r.stdout, b"rc 127\n");
    // Without a host to answer, a host command fails.
    assert_eq!(run(&mut sb, "fetch x; echo \"rc $?\"").stdout, b"rc 127\n");
}

/// What the Worker does between two loads: the changed inodes are stored,
/// and put back on the image, and the host commands are registered again.
#[test]
fn host_commands_are_there_after_a_reload_of_a_changed_directory() {
    let names = ["http-get", "tool", "checkpoint", "transfer"];
    let image = sandbox().fs.snapshot();
    let load = |rows: &[(u64, Vec<u8>)]| {
        let mut fs = sandbox_core::Fs::restore(&image).expect("image");
        for (ino, bytes) in rows {
            fs.import_inode(*ino, bytes).expect("import");
        }
        let mut sb = Sandbox::new(fs, Limits::default());
        for name in names {
            sb.add_host_command(name, false).expect("add");
        }
        sb.fs.mark_clean();
        sb
    };
    let store = |sb: &mut Sandbox, rows: &mut Vec<(u64, Vec<u8>)>| {
        let (changed, removed) = sb.fs.take_changes();
        rows.retain(|(ino, _)| !changed.contains(ino) && !removed.contains(ino));
        for ino in changed {
            rows.push((ino, sb.fs.encode_inode(ino).expect("encode")));
        }
        rows.sort();
    };
    let commands = |sb: &Sandbox| -> Vec<String> {
        names
            .iter()
            .map(|name| {
                let path = format!("/usr/local/bin/{name}");
                String::from_utf8_lossy(sb.fs.read_file(path.as_bytes()).expect("command"))
                    .into_owned()
            })
            .collect()
    };
    let want: Vec<String> = names.iter().map(|n| format!("#!/host/{n}\n")).collect();

    let mut rows = Vec::new();
    let mut sb = load(&rows);
    // The guest adds a file beside the host commands, and files elsewhere.
    let r = run(
        &mut sb,
        "echo mine > /usr/local/bin/mine; echo a > /work/a; echo b > /work/b",
    );
    assert_eq!(r.status, ExitStatus::Exited(0));
    store(&mut sb, &mut rows);
    let mut sb = load(&rows);
    assert_eq!(commands(&sb), want);
    assert_eq!(
        sb.fs.read_file(b"/usr/local/bin/mine").expect("mine"),
        b"mine\n"
    );
    // Its other files go, so that new inodes get the numbers the stored
    // directory still has for the host commands of the first load.
    let r = run(
        &mut sb,
        "rm /work/a /work/b /usr/local/bin/mine; echo again > /usr/local/bin/mine",
    );
    assert_eq!(r.status, ExitStatus::Exited(0));
    store(&mut sb, &mut rows);
    let mut sb = load(&rows);
    assert_eq!(commands(&sb), want);
    let r = run(
        &mut sb,
        "rm /usr/local/bin/mine; echo x > /work/x; echo y > /work/y",
    );
    assert_eq!(r.status, ExitStatus::Exited(0));
    store(&mut sb, &mut rows);
    let sb = load(&rows);
    assert_eq!(commands(&sb), want);
    assert_eq!(sb.fs.read_file(b"/work/y").expect("y"), b"y\n");
}

/// A host command gets all of its standard input up to its limit, and of a
/// longer one a little more than the limit, so that the host can tell and
/// refuse.
#[test]
fn a_host_command_gets_large_input_whole() {
    let mut sb = sandbox();
    sb.add_host_command("count", true).expect("add");
    let mut seen = Vec::new();
    let r = sb
        .exec_with(
            &request("head -c 12000000 /dev/zero | count; head -c 20000000 /dev/zero | count"),
            |call| {
                seen.push(call.stdin.len());
                (Vec::new(), Vec::new(), 0)
            },
        )
        .expect("start");
    assert_eq!(r.status, ExitStatus::Exited(0));
    assert_eq!(seen[0], 12_000_000);
    // Input is read in pieces, so a little more than one byte over.
    assert!(
        seen[1] > 16 << 20 && seen[1] <= (16 << 20) + (1 << 16),
        "{}",
        seen[1]
    );
}

#[test]
fn a_host_command_whose_output_does_not_fit_fails_and_says_so() {
    let image = sandbox().fs.used_bytes();
    let mut sb = sandbox_with(Limits::default(), image + 100_000);
    sb.add_host_command("fetch", false).expect("add");
    let r = sb
        .exec_with(
            &request(
                "fetch > /tmp/big; echo \"code $?\"; wc -c < /tmp/big; \
                 { fetch; echo \"pipe $?\" >&2; } | head -c 5 | wc -c; \
                 fetch > /dev/full; echo \"full $?\"",
            ),
            |_| (vec![b'x'; 300_000], Vec::new(), 0),
        )
        .expect("start");
    let out = String::from_utf8_lossy(&r.stdout);
    let err = String::from_utf8_lossy(&r.stderr);
    // What fitted is there (output is written 4096 bytes at a time), the
    // command failed, and a reader that closed its pipe is not a failure.
    assert_eq!(out, "code 1\n98304\n5\nfull 1\n", "{err}");
    assert!(err.contains("pipe 0\n"), "{err}");
    assert_eq!(
        err.matches("write error: No space left on device").count(),
        2,
        "{err}"
    );
}

#[test]
fn a_host_command_with_a_closed_descriptor_fails() {
    let mut sb = sandbox();
    sb.add_host_command("fetch", false).expect("add");
    sb.add_host_command("count", true).expect("add");
    let mut calls = Vec::new();
    let r = sb
        .exec_with(
            &request(
                "fetch >&-; echo \"out $?\"; fetch 2>&-; echo \"err $?\"; \
                 fetch 2>/dev/full; echo \"full $?\"; count <&-; echo \"in $?\"; \
                 count < /work; echo \"dir $?\"; echo abc | count; echo \"whole $?\"",
            ),
            |call| {
                calls.push((call.name.clone(), call.stdin.clone()));
                (b"o\n".to_vec(), b"e\n".to_vec(), 0)
            },
        )
        .expect("start");
    let out = String::from_utf8_lossy(&r.stdout);
    let err = String::from_utf8_lossy(&r.stderr);
    // Output that has nowhere to go is a failure, on either descriptor,
    // and an input that cannot be read is not an input that ended: the
    // host is not asked.
    assert_eq!(
        out, "out 1\no\nerr 1\no\nfull 1\nin 1\ndir 1\no\nwhole 0\n",
        "{err}"
    );
    assert_eq!(err.matches("write error\n").count(), 1, "{err}");
    assert_eq!(err.matches("read error\n").count(), 2, "{err}");
    let calls: Vec<(&str, &[u8])> = calls.iter().map(|(n, i)| (&n[..], &i[..])).collect();
    assert_eq!(
        calls,
        [
            ("fetch", &b""[..]),
            ("fetch", b""),
            ("fetch", b""),
            ("count", b"abc\n")
        ]
    );
}

#[test]
fn a_name_of_a_directory_itself_removes_nothing() {
    let out = sh("echo x > f; mkdir -p d/e; \
         unlink f/. 2>/dev/null; echo $?; cat f; \
         rmdir d/e/. 2>/dev/null; echo $?; rmdir d/e/.. 2>/dev/null; echo $?; \
         mv d/e/. g 2>/dev/null; echo $?; ln -s d/e l; rmdir l/ 2>/dev/null; echo $?; \
         ls -d d/e; rmdir d/./e/; echo $?; rm l; ls");
    assert_eq!(out, "1\nx\n1\n1\n1\n1\nd/e\n0\nd\nf\n");
}

#[test]
fn decoding_pages_anew_changes_time_only() {
    let cmd = "seq 1 3000 | awk '{ s += $1 * 1.5 } END { print s }' | sed s/5/five/; \
               ls -l /bin | sort -k9 | wc -l; echo done";
    let whole = run(&mut sandbox(), cmd);
    assert_eq!(whole.status, ExitStatus::Exited(0));
    for code_pages in [0, 1, 7] {
        let limits = Limits {
            code_pages,
            ..Limits::default()
        };
        let r = run(&mut sandbox_with(limits, 64 << 20), cmd);
        assert_eq!(r.status, whole.status, "{code_pages}");
        assert_eq!(r.stdout, whole.stdout, "{code_pages}");
        assert_eq!(r.instructions, whole.instructions, "{code_pages}");
        assert_eq!(r.peak_memory, whole.peak_memory, "{code_pages}");
    }
}
