//! `edge`, the command line of the edge runtime's development channel
//! (edge contract C5 §8): it finds a device on the local network, runs a
//! Wasm module on it and prints what the module logs.

mod http;

use std::collections::BTreeMap;
use std::net::{IpAddr, UdpSocket};
use std::process::ExitCode;
use std::time::{Duration, Instant};
use std::{env, fs, thread};

use edge_proto::{ANNOUNCE_PORT, Announce, DEV_PORT, MAX_MODULE, Token};
use http::Client;

const USAGE: &str = "\
edge: run WebAssembly containers on a device over the local network

Usage: edge [options] <command>

Commands:
  scan                 List the devices that announce themselves
  info                 Show the device's identity and memory
  ps                   Show the container on the device and its state
  run <module.wasm>    Run a module in place of the one running, and print
                       its logs until it ends (--detach: do not wait)
  stop                 Stop the running container
  logs                 Print the device's recent logs (--follow: keep on)

Options:
  --device <host[:port]>   The device. Otherwise $EDGE_DEVICE, otherwise the
                           one device that announces itself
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
    text.lines()
        .filter_map(|line| line.split_once('='))
        .find(|(key, _)| key.trim() == "token")
        .and_then(|(_, value)| edge_proto::parse_token(value.trim().trim_matches('"')))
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

/// One line of `GET /v1/logs`: `<seq> <kind> <text>`.
fn log_line(line: &str) -> Option<(u32, &str, &str)> {
    let (seq, rest) = line.split_once(' ')?;
    let (kind, text) = rest.split_once(' ').unwrap_or((rest, ""));
    Some((seq.parse().ok()?, kind, text))
}

/// Prints the logs after `seq` as they come. With `run`, returns once that
/// run has ended, with its exit code; without, never returns but by an error.
fn follow(client: &Client, mut seq: u32, run: Option<&str>) -> Result<u8, String> {
    loop {
        let lines = ok(client, "GET", &format!("/v1/logs?after={seq}"), b"")?;
        for (n, kind, text) in lines.lines().filter_map(log_line) {
            // The device keeps few lines: a container that logs faster than
            // they are read loses some.
            if n > seq + 1 {
                eprintln!("edge: {} lines were lost", n - seq - 1);
            }
            seq = n;
            if kind == "log" {
                println!("{text}");
                continue;
            }
            eprintln!("[{text}]");
            let (Some(run), Some(of)) = (run, field(text, "run")) else {
                continue;
            };
            if text.starts_with("exited ") && of == run {
                let code = field(text, "code").and_then(|code| code.parse().ok());
                return Ok(code.unwrap_or(EXIT_UNKNOWN));
            }
            if text.starts_with("started ") && of != run {
                eprintln!("edge: another module was run in its place");
                return Ok(EXIT_UNKNOWN);
            }
        }
        thread::sleep(POLL);
    }
}

fn run_module(client: &Client, path: &str, detach: bool) -> Result<u8, String> {
    let module = fs::read(path).map_err(|e| format!("{path}: {e}"))?;
    if !module.starts_with(b"\0asm") {
        return Err(format!("{path} is not a WebAssembly module"));
    }
    if module.len() > MAX_MODULE {
        return Err(format!(
            "{path} is {} bytes; a module is at most {MAX_MODULE} for now",
            module.len()
        ));
    }
    let started = Instant::now();
    let answer = ok(client, "PUT", "/v1/run", &module)?;
    let (Some(run), Some(seq)) = (field(&answer, "run"), field(&answer, "seq")) else {
        return Err(format!("unexpected answer to run: {}", answer.trim()));
    };
    eprintln!(
        "edge: {path} ({} bytes) runs on {} as run {run}, {} ms after the push",
        module.len(),
        client.address(),
        started.elapsed().as_millis()
    );
    if detach {
        return Ok(0);
    }
    let seq = seq
        .parse()
        .map_err(|_| format!("unexpected answer to run: {}", answer.trim()))?;
    follow(client, seq, Some(run))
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
    if !matches!(words[..], ["info" | "ps" | "stop" | "logs"] | ["run", _]) {
        return Err(format!("unknown command\n\n{USAGE}"));
    }

    let client = Client::new(device(options)?, token(options)?);
    match words[..] {
        ["info"] => print!("{}", ok(&client, "GET", "/v1/info", b"")?),
        ["ps"] => print!("{}", ok(&client, "GET", "/v1/containers", b"")?),
        ["stop"] => drop(ok(&client, "POST", "/v1/containers/run/stop", b"")?),
        ["logs"] if options.follow => return follow(&client, 0, None),
        ["logs"] => {
            for (_, kind, text) in ok(&client, "GET", "/v1/logs", b"")?
                .lines()
                .filter_map(log_line)
            {
                match kind {
                    "log" => println!("{text}"),
                    _ => println!("[{text}]"),
                }
            }
        }
        ["run", path] => return run_module(&client, path, options.detach),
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
            parsed(&["run", "--device", "10.0.0.2", "a.wasm", "--detach"]).expect("parses");
        assert_eq!(options.words, ["run", "a.wasm"]);
        assert_eq!(options.device.as_deref(), Some("10.0.0.2"));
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
        assert_eq!(with_port("192.168.1.16"), "192.168.1.16:9000");
        assert_eq!(with_port("192.168.1.16:9001"), "192.168.1.16:9001");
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
    }

    #[test]
    fn log_lines_and_their_fields() {
        assert_eq!(
            log_line("7 log done, hash 12"),
            Some((7, "log", "done, hash 12"))
        );
        assert_eq!(log_line("8 log"), Some((8, "log", "")));
        assert_eq!(log_line("x log y"), None);
        let event = "exited run=3 code=243 ms=12 Exception: unreachable";
        assert_eq!(field(event, "run"), Some("3"));
        assert_eq!(field(event, "code"), Some("243"));
        assert_eq!(field(event, "size"), None);
    }
}
