//! Runs a shard over a SQLite file (`ravm_host::native`).
//!
//! ```text
//! ravm-host STORE MODULE... [--start MODULE:FUNCTION] [--grant NAMES] [--slices N] [--shard N]
//! ```

use std::ffi::OsString;
use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;

use ravm_core::shard::Config;
use ravm_host::native::{Options, Rest, SystemClock, run};

const USAGE: &str =
    "usage: ravm-host STORE MODULE... [--start MODULE:FUNCTION] [--grant NAMES] [--slices N] [--shard N]

Runs the shard whose store is the SQLite file STORE, with the modules of
the files MODULE (RASM text if a name ends in .rasm). A store in which
nothing was started begins with MODULE:FUNCTION/0; any other goes on
where it was. With --grant, a list of clock, random and log with commas
between, it begins with MODULE:FUNCTION/1 instead, which is given a map
of the capabilities of those resources. It ends when no actor is runnable and none waits with a
timeout, or after N shard slices.";

/// What the arguments ask for: `None` if it is the usage.
fn options(arguments: &[OsString]) -> Result<Option<Options>, String> {
    let mut paths = Vec::new();
    let (mut start, mut slices, mut shard, mut grants) = (None, None, 1, Vec::new());
    let mut arguments = arguments.iter();
    while let Some(argument) = arguments.next() {
        // A file may have any name; an option is text.
        let Some(option) = argument.to_str().filter(|text| text.starts_with('-')) else {
            paths.push(PathBuf::from(argument));
            continue;
        };
        let mut value = || {
            arguments
                .next()
                .and_then(|value| value.to_str())
                .ok_or_else(|| format!("{option} needs a value"))
        };
        match option {
            "-h" | "--help" => return Ok(None),
            "--start" => {
                let value = value()?;
                let (module, function) = value
                    .split_once(':')
                    .ok_or_else(|| format!("{value} is not MODULE:FUNCTION"))?;
                start = Some((String::from(module), String::from(function)));
            }
            "--grant" => {
                let value = value()?;
                grants.extend(value.split(',').map(String::from));
            }
            "--slices" => {
                let value = value()?;
                slices = Some(
                    value
                        .parse()
                        .map_err(|_| format!("{value} is not a number of slices"))?,
                );
            }
            "--shard" => {
                let value = value()?;
                shard = value
                    .parse()
                    .map_err(|_| format!("{value} is not the index of a shard"))?;
            }
            option => return Err(format!("{option} is no option")),
        }
    }
    let mut paths = paths.into_iter();
    let store = paths.next().ok_or("the file of the store is missing")?;
    Ok(Some(Options {
        store,
        modules: paths.collect(),
        start,
        grants,
        slices,
        shard,
        config: Config::default(),
    }))
}

fn main() -> ExitCode {
    let arguments: Vec<OsString> = std::env::args_os().skip(1).collect();
    let options = match options(&arguments) {
        Ok(Some(options)) => options,
        Ok(None) => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Err(what) => {
            eprintln!("{what}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    let mut out = std::io::stdout().lock();
    match run(&options, &mut SystemClock, &mut out) {
        Ok(report) => {
            let why = match report.rest {
                Rest::Rested => "at rest",
                Rest::Stopped => "stopped",
            };
            // Whoever reads may have gone away.
            let _ = writeln!(
                out,
                "{why} after {} slices, with {} actors",
                report.slices, report.actors
            );
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
