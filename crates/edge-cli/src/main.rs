//! `edge`, the command line of the edge runtime's development channel
//! (edge contract C5 §8): it finds a device on the local network, runs or
//! installs Wasm modules on it and prints what they log.

mod http;
mod json;
mod manifest;

use std::collections::BTreeMap;
use std::net::{IpAddr, UdpSocket};
use std::path::Path;
use std::process::ExitCode;
use std::time::{Duration, Instant};
use std::{env, fs, thread};

use edge_core::manifest::Manifest;
use edge_proto::{ANNOUNCE_PORT, Announce, DEV_PORT, MAX_MODULE, TRANSIENT, Token};
use http::Client;

const USAGE: &str = "\
edge: run WebAssembly containers on a device over the local network

Usage: edge [options] <command>

Commands:
  scan                 List the devices that announce themselves
  info                 Show the device's identity and memory
  ps                   Show the containers on the device and their state
  run <module.wasm>    Run a module once, in place of the last one run, and
                       print its logs until it ends (--detach: do not wait)
  install <module.wasm>
                       Store a module on the device and start it; it starts
                       again at every boot, unless its manifest says
                       otherwise. Named by its manifest, by --name, or after
                       the file; replaces the container of that name
                       (--follow: print its logs until it ends)
  check <module.wasm>  Show the manifest the module would be pushed with, or
                       why it would be refused; asks no device
  uninstall <name>     Stop a container and delete it from the device
  start <name>         Start an installed container that is not running
  stop [name]          Stop a container; without a name, the one `run` started
  logs                 Print the device's recent logs (--follow: keep on)

Options:
  --device <host[:port]>   The device. Otherwise $EDGE_DEVICE, otherwise the
                           one device that announces itself
  --name <name>            The container's name: a lower-case letter, then
                           letters, digits and hyphens
  --manifest <file.json>   The container's manifest (trust, limits, when it
                           starts, what it may use). Without one: untrusted,
                           started at boot and at install, every default
  --token-file <path>      File with the line `token = \"<64 hex digits>\"`.
                           Otherwise $EDGE_TOKEN (the digits), otherwise
                           dev.local.toml here or in edge/firmware/
";

/// How long to listen for announcements: a device sends one every 2 s.
const SCAN: Duration = Duration::from_millis(2500);
/// Pause between two reads of the logs.
const POLL: Duration = Duration::from_millis(300);
/// Exit code of `edge run` when the container was replaced or its end
/// was lost, rather than seen.
const EXIT_UNKNOWN: u8 = 1;

#[derive(Default)]
struct Options {
    device: Option<String>,
    token_file: Option<String>,
    name: Option<String>,
    manifest: Option<String>,
    detach: bool,
    follow: bool,
    /// The command and its arguments.
    words: Vec<String>,
}

fn options(mut args: impl Iterator<Item = String>) -> Result<Options, String> {
    let mut options = Options::default();
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or_else(|| format!("{arg} needs a value"));
        match arg.as_str() {
            "--device" => options.device = Some(value()?),
            "--token-file" => options.token_file = Some(value()?),
            "--name" => options.name = Some(value()?),
            "--manifest" => options.manifest = Some(value()?),
            "--detach" => options.detach = true,
            "--follow" | "-f" => options.follow = true,
            flag if flag.starts_with('-') => return Err(format!("unknown option {flag}")),
            _ => options.words.push(arg),
        }
    }
    Ok(options)
}

/// The token of a `dev.local.toml`: its line `token = "<hex>"`.
fn token_in(text: &str) -> Option<Token> {
    edge_proto::parse_token(edge_proto::local_value(text, "token")?)
}

fn token(options: &Options) -> Result<Token, String> {
    if let Some(path) = &options.token_file {
        let text = fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
        return token_in(&text).ok_or_else(|| format!("{path}: no token of 64 hex digits"));
    }
    if let Ok(digits) = env::var("EDGE_TOKEN") {
        return edge_proto::parse_token(&digits)
            .ok_or_else(|| "$EDGE_TOKEN is not 64 hex digits".to_string());
    }
    ["dev.local.toml", "edge/firmware/dev.local.toml"]
        .iter()
        .find_map(|path| token_in(&fs::read_to_string(path).ok()?))
        .ok_or_else(|| {
            "no token: give --token-file or $EDGE_TOKEN, or run where dev.local.toml is".to_string()
        })
}

/// Listens for announcements and gives the devices heard, by identity.
fn scan() -> Result<BTreeMap<String, (Announce, IpAddr)>, String> {
    let socket = UdpSocket::bind(("0.0.0.0", ANNOUNCE_PORT))
        .map_err(|e| format!("cannot listen on UDP port {ANNOUNCE_PORT}: {e}"))?;
    let until = Instant::now() + SCAN;
    let mut found = BTreeMap::new();
    let mut datagram = [0u8; 1024];
    loop {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(found);
        }
        socket
            .set_read_timeout(Some(left))
            .map_err(|e| format!("cannot set a timeout: {e}"))?;
        // A timeout ends the wait; anything else heard that is not an
        // announcement is not ours to judge.
        if let Ok((len, from)) = socket.recv_from(&mut datagram)
            && let Some(announce) = Announce::decode(&datagram[..len])
        {
            found.insert(announce.id.clone(), (announce, from.ip()));
        }
    }
}

/// `host` with the agent's port, unless it names one.
fn with_port(host: &str) -> String {
    // An IPv6 address stands in brackets; a name or an IPv4 address has
    // no colon of its own.
    let has_port = if host.starts_with('[') {
        host.contains("]:")
    } else {
        host.contains(':')
    };
    if has_port {
        host.to_string()
    } else {
        format!("{host}:{DEV_PORT}")
    }
}

fn device(options: &Options) -> Result<String, String> {
    if let Some(host) = options
        .device
        .clone()
        .or_else(|| env::var("EDGE_DEVICE").ok())
    {
        return Ok(with_port(&host));
    }
    let found = scan()?;
    let mut devices = found.values();
    match (devices.next(), devices.next()) {
        (Some((_, ip)), None) => Ok(with_port(&ip.to_string())),
        (None, _) => Err(
            "no device announced itself: give --device <address> (the firmware logs it at boot). \
             A firewall on this computer may be dropping the announcements, UDP port 1990"
                .to_string(),
        ),
        _ => Err(format!(
            "{} devices announce themselves: choose one with --device (see `edge scan`)",
            found.len()
        )),
    }
}

/// The answer's body if the request succeeded, and the device's reason if not.
fn ok(client: &Client, method: &str, target: &str, body: &[u8]) -> Result<String, String> {
    let response = client.request(method, target, body)?;
    match response.status {
        200 => Ok(response.body),
        401 => Err(format!(
            "{} refused the token: it is not the one in the firmware's dev.local.toml, or this computer's clock went back",
            client.address()
        )),
        status => Err(format!(
            "{} answered {status}: {}",
            client.address(),
            response.body.trim()
        )),
    }
}

/// The value of `key` in text made of `key=value` words.
fn field<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    text.split_whitespace()
        .filter_map(|word| word.split_once('='))
        .find_map(|(k, value)| (k == key).then_some(value))
}

/// A container's log line taken apart: the container's name and what it
/// logged.
fn logged(text: &str) -> (&str, &str) {
    text.split_once(' ').unwrap_or((text, ""))
}

/// Prints the logs after `seq` as they come. With `watched`, a container's
/// name and the number of a run, prints that container's lines only and
/// returns once the run has ended, with its exit code; without, prints
/// every line and never returns but by an error.
fn follow(client: &Client, mut seq: u32, watched: Option<(&str, &str)>) -> Result<u8, String> {
    loop {
        let lines = ok(client, "GET", &format!("/v1/logs?after={seq}"), b"")?;
        let mut lost = false;
        for (n, kind, text) in lines.lines().filter_map(edge_proto::parse_log_line) {
            // The device keeps few lines: containers that log faster than
            // they are read lose some.
            if n > seq + 1 {
                eprintln!("edge: {} lines were lost", n - seq - 1);
                lost = true;
            }
            seq = n;
            if kind == "log" {
                let (name, line) = logged(text);
                match watched {
                    None => println!("{name}: {line}"),
                    Some((ours, _)) if name == ours => println!("{line}"),
                    Some(_) => {}
                }
                continue;
            }
            let Some((name, run)) = watched else {
                eprintln!("[{text}]");
                continue;
            };
            if field(text, "name") != Some(name) {
                continue;
            }
            eprintln!("[{text}]");
            let of = field(text, "run");
            if text.starts_with("exited ") && of == Some(run) {
                let code = field(text, "code").and_then(|code| code.parse().ok());
                return Ok(code.unwrap_or(EXIT_UNKNOWN));
            }
            if text.starts_with("started ") && of != Some(run) {
                eprintln!("edge: another module was run in its place");
                return Ok(EXIT_UNKNOWN);
            }
        }
        // The end of the run may be among the lines that were lost: the
        // device is asked what became of it.
        if let (true, Some((name, run))) = (lost, watched) {
            let containers = ok(client, "GET", "/v1/containers", b"")?;
            if let Some(code) = ended(&containers, name, run) {
                return Ok(code);
            }
        }
        thread::sleep(POLL);
    }
}

/// What became of run `run` of the container `name`, by the device's list
/// of containers: `None` while it runs, its exit code once it has ended,
/// and [`EXIT_UNKNOWN`] when the device no longer knows that run.
fn ended(containers: &str, name: &str, run: &str) -> Option<u8> {
    let line = containers
        .lines()
        .find(|line| field(line, "name") == Some(name) && field(line, "run") == Some(run));
    match line.map(|line| (field(line, "state"), field(line, "code"))) {
        Some((Some("running"), _)) => None,
        Some((_, Some(code))) => Some(code.parse().unwrap_or(EXIT_UNKNOWN)),
        _ => Some(EXIT_UNKNOWN),
    }
}

/// The name a module is installed under when none is given: the file's
/// name without its ending, in lower case, with hyphens for underscores.
fn name_of(path: &str) -> String {
    let stem = Path::new(path).file_stem().and_then(|stem| stem.to_str());
    stem.unwrap_or("").to_ascii_lowercase().replace('_', "-")
}

/// The module at `path` and the manifest it is pushed with: the one of
/// `--manifest`, or the least one. Its name is `--name`, else the
/// manifest's, else the file's.
fn bundle(
    options: &Options,
    path: &str,
    install: bool,
) -> Result<(Vec<u8>, Manifest, Vec<u8>), String> {
    let module = fs::read(path).map_err(|e| format!("{path}: {e}"))?;
    if let Some(why) = edge_proto::module_refusal(&module) {
        return Err(format!("{path} cannot run on a device: {why}"));
    }
    if module.len() > MAX_MODULE {
        return Err(format!(
            "{path} is {} bytes; a module is at most {MAX_MODULE} for now",
            module.len()
        ));
    }
    let written = match &options.manifest {
        Some(file) => Some(fs::read_to_string(file).map_err(|e| format!("{file}: {e}"))?),
        None => None,
    };
    let (name, forced) = match &options.name {
        Some(name) => (name.clone(), true),
        None if install => (name_of(path), false),
        // What is only run needs no name of its own.
        None => (TRANSIENT.to_string(), false),
    };
    let (bytes, manifest) = manifest::author(written.as_deref(), &name, forced, &module)
        .map_err(|why| match &options.manifest {
            Some(file) => format!("{file}: {why}"),
            None if why.contains("`name`") => format!(
                "`{name}` cannot name a container: give --name with a lower-case letter, then letters, digits and hyphens, 31 at most"
            ),
            None => why,
        })?;
    Ok((bytes, manifest, module))
}

/// Sends the module at `path` to the device with its manifest: to run
/// once, or with `install` to be installed under the manifest's name. Then
/// prints the logs of the run until it ends, if `wait`.
fn push(
    client: &Client,
    options: &Options,
    path: &str,
    install: bool,
    wait: bool,
) -> Result<u8, String> {
    let (mut body, manifest, module) = bundle(options, path, install)?;
    body.extend(&module);
    let (name, target) = match install {
        true if manifest.name == TRANSIENT => {
            return Err(format!(
                "`{TRANSIENT}` is the name of what `edge run` runs: give another with --name"
            ));
        }
        true => (
            manifest.name.as_str(),
            format!("/v1/containers/{}", manifest.name),
        ),
        false => (TRANSIENT, "/v1/run".to_string()),
    };
    let began = Instant::now();
    let answer = ok(client, "PUT", &target, &body)?;
    let (Some(run), Some(seq)) = (field(&answer, "run"), field(&answer, "seq")) else {
        return Err(format!("unexpected answer: {}", answer.trim()));
    };
    eprintln!(
        "edge: {path} ({} bytes) {} on {} as run {run}, {} ms after the push",
        module.len(),
        match (install, run) {
            (true, "0") => format!("is installed as `{name}`; nothing starts it now"),
            (true, _) => format!("is installed as `{name}` and runs"),
            (false, _) => "runs".to_string(),
        },
        client.address(),
        began.elapsed().as_millis()
    );
    if !wait || run == "0" {
        return Ok(0);
    }
    let seq = seq
        .parse()
        .map_err(|_| format!("unexpected answer: {}", answer.trim()))?;
    follow(client, seq, Some((name, run)))
}

fn command(options: &Options) -> Result<u8, String> {
    let words: Vec<&str> = options.words.iter().map(String::as_str).collect();
    if let ["scan"] = words[..] {
        let found = scan()?;
        for (announce, ip) in found.values() {
            println!(
                "{ip}  {}  id {}  {}  abi {}",
                announce.name, announce.id, announce.chip, announce.abi
            );
        }
        if found.is_empty() {
            eprintln!(
                "edge: no device announced itself in {} ms",
                SCAN.as_millis()
            );
        }
        return Ok(0);
    }
    if let ["check", path] = words[..] {
        let (bytes, manifest, module) = bundle(options, path, true)?;
        println!("{}", manifest::describe(&manifest));
        println!(
            "manifest of {} bytes, module of {} bytes",
            bytes.len(),
            module.len()
        );
        return Ok(0);
    }
    if !matches!(
        words[..],
        ["info" | "ps" | "stop" | "logs"] | ["run" | "install" | "uninstall" | "start" | "stop", _]
    ) {
        return Err(format!("unknown command\n\n{USAGE}"));
    }

    let client = Client::new(device(options)?, token(options)?);
    match words[..] {
        ["info"] => print!("{}", ok(&client, "GET", "/v1/info", b"")?),
        ["ps"] => print!("{}", ok(&client, "GET", "/v1/containers", b"")?),
        ["stop"] => drop(ok(&client, "POST", "/v1/containers/run/stop", b"")?),
        ["stop", name] => drop(ok(
            &client,
            "POST",
            &format!("/v1/containers/{name}/stop"),
            b"",
        )?),
        ["start", name] => print!(
            "{}",
            ok(
                &client,
                "POST",
                &format!("/v1/containers/{name}/start"),
                b""
            )?
        ),
        ["uninstall", name] => drop(ok(
            &client,
            "DELETE",
            &format!("/v1/containers/{name}"),
            b"",
        )?),
        ["logs"] if options.follow => return follow(&client, 0, None),
        ["logs"] => {
            for (_, kind, text) in ok(&client, "GET", "/v1/logs", b"")?
                .lines()
                .filter_map(edge_proto::parse_log_line)
            {
                match (kind, logged(text)) {
                    ("log", (name, line)) => println!("{name}: {line}"),
                    _ => println!("[{text}]"),
                }
            }
        }
        ["run", path] => return push(&client, options, path, false, !options.detach),
        ["install", path] => return push(&client, options, path, true, options.follow),
        _ => unreachable!("checked above"),
    }
    Ok(0)
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() || args.iter().any(|arg| arg == "--help" || arg == "-h") {
        print!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    match options(args.into_iter()).and_then(|options| command(&options)) {
        Ok(code) => ExitCode::from(code),
        Err(why) => {
            eprintln!("edge: {why}");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(args: &[&str]) -> Result<Options, String> {
        options(args.iter().map(|arg| arg.to_string()))
    }

    #[test]
    fn options_may_stand_anywhere() {
        let options =
            parsed(&["run", "--device", "192.0.2.2", "a.wasm", "--detach"]).expect("parses");
        assert_eq!(options.words, ["run", "a.wasm"]);
        assert_eq!(options.device.as_deref(), Some("192.0.2.2"));
        assert!(options.detach && !options.follow);
        assert!(parsed(&["logs", "-f"]).expect("parses").follow);
    }

    #[test]
    fn bad_options_are_refused() {
        assert!(parsed(&["info", "--device"]).is_err());
        assert!(parsed(&["info", "--verbose"]).is_err());
    }

    #[test]
    fn a_port_is_added_only_when_missing() {
        assert_eq!(with_port("192.0.2.16"), "192.0.2.16:9000");
        assert_eq!(with_port("192.0.2.16:9001"), "192.0.2.16:9001");
        assert_eq!(with_port("edge.local"), "edge.local:9000");
        assert_eq!(with_port("[fe80::1]"), "[fe80::1]:9000");
        assert_eq!(with_port("[fe80::1]:9001"), "[fe80::1]:9001");
    }

    #[test]
    fn the_token_is_read_from_the_firmware_s_file() {
        let digits = "0f".repeat(32);
        let text = format!("ssid = \"x\"\npassword = \"a=b\"\ntoken = \"{digits}\"\n");
        assert_eq!(token_in(&text), Some([0x0f; 32]));
        assert_eq!(token_in("ssid = \"x\"\n"), None);
        assert_eq!(token_in("token = \"abc\"\n"), None);
        // As edge/README.md shows it, with a comment after the value.
        let text = format!("token = \"{digits}\"   # 64 hexadecimal digits\n");
        assert_eq!(token_in(&text), Some([0x0f; 32]));
    }

    #[test]
    fn a_module_is_named_after_its_file() {
        assert_eq!(name_of("target/release/gas_sensor.wasm"), "gas-sensor");
        assert_eq!(name_of("Blink.wasm"), "blink");
        assert!(!edge_proto::valid_name(&name_of("2fast.wasm")));
        assert!(!edge_proto::valid_name(&name_of("")));
    }

    #[test]
    fn a_lost_end_is_read_from_the_list_of_containers() {
        let list = "name=hello state=exited run=2 code=243 installed=yes size=529\n\
                    name=spin state=running run=3 installed=yes\n";
        assert_eq!(ended(list, "hello", "2"), Some(243));
        assert_eq!(ended(list, "spin", "3"), None);
        // Run again since, or gone: this run's end is not known.
        assert_eq!(ended(list, "hello", "1"), Some(EXIT_UNKNOWN));
        assert_eq!(ended(list, "gone", "4"), Some(EXIT_UNKNOWN));
    }

    #[test]
    fn a_log_line_names_its_container() {
        assert_eq!(logged("blink on for 3 s"), ("blink", "on for 3 s"));
        assert_eq!(logged("blink"), ("blink", ""));
    }

    #[test]
    fn the_fields_of_an_event() {
        let event = "exited run=3 name=run code=243 ms=12 Exception: unreachable";
        assert_eq!(field(event, "name"), Some("run"));
        assert_eq!(field(event, "run"), Some("3"));
        assert_eq!(field(event, "code"), Some("243"));
        assert_eq!(field(event, "size"), None);
    }
}
