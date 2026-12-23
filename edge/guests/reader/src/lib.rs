//! A container that uses services (contract C3): it asks the system
//! manager about the device once, and then reads the sensor of the
//! container `env` every two seconds. `env` need not run: looking for its
//! service starts it.
#![no_std]

use edge_sdk::cbor::{Reader, Writer};
use edge_sdk::rpc::{Client, Error};
use edge_sdk::{ipc, line, poll, timer, Event};

/// The sensor of `env`, as `manifest.json` names it under `consumes`.
const SENSOR: [u8; 16] = [
    0x0b, 0x1d, 0x5c, 0x1e, 0x7a, 0x2f, 0x4e, 0x3b, 0x8c, 0x9d, 0x0e, 0x1f, 0x2a, 0x3b, 0x4c, 0x5d,
];
/// Services of the system manager (C3 §7).
const TIME: [u8; 16] = *b"edge-sys-time\0\0\0";
const NETWORK: [u8; 16] = *b"edge-sys-network";
const CONTAINERS: [u8; 16] = *b"edge-sys-contain";
/// Milliseconds to wait for an answer.
const WAIT: u32 = 1000;

/// No arguments.
fn none(args: &mut Writer) {
    args.array(0);
}

/// What the system manager says of the device.
fn ask_the_system(buf: &mut [u8]) -> Result<(), Error> {
    let mut time = Client::open(&TIME, 1, 0, buf, WAIT)?;
    let mut now = time.invoke(10, none, buf, WAIT)?;
    now.array();
    let known = if now.null() { "not known" } else { "known" };
    let up = now.uint().unwrap_or(0) / 1_000_000;
    line("up for ")
        .num(up)
        .text(" s; the time of day is ")
        .text(known)
        .info();
    time.close(buf, WAIT)?;

    let mut network = Client::open(&NETWORK, 1, 0, buf, WAIT)?;
    let mut status = network.invoke(10, none, buf, WAIT)?;
    status.array();
    match (status.bool(), status.text()) {
        (Some(true), Some(address)) => line("on the network as ").text(address).info(),
        _ => line("not on the network").info(),
    }
    network.close(buf, WAIT)?;

    let mut containers = Client::open(&CONTAINERS, 1, 0, buf, WAIT)?;
    let mut list = containers.invoke(10, none, buf, WAIT)?;
    for _ in 0..list.array().unwrap_or(0) {
        let mut entry = Reader::new(list.skip().unwrap_or(&[]));
        entry.array();
        if let (Some(name), Some(state)) = (entry.text(), entry.text()) {
            line("container ")
                .text(name)
                .text(" is ")
                .text(state)
                .info();
        }
    }
    containers.close(buf, WAIT)
}

#[no_mangle]
pub extern "C" fn _start() {
    let mut buf = [0u8; 512];
    match ask_the_system(&mut buf) {
        Ok(()) => {}
        Err(Error::Stopped) => return,
        Err(e) => line("the system manager: error ")
            .num(u64::from(e.code()))
            .error(),
    }
    if let Err(errno) = timer(0, 2000) {
        line("no timer: error ").num(u64::from(errno.0)).error();
        return;
    }
    let mut sensor: Option<Client> = None;
    let mut events = [Event::default(); 4];
    loop {
        let n = poll(&mut events, -1);
        for event in &events[..n] {
            match event.kind {
                Event::STOP => return,
                Event::TIMER => {}
                // A message nobody waits for, such as the end of the
                // provider, which the next call finds out too. It is read:
                // the next one is not said before.
                Event::MESSAGE => {
                    let _ = ipc::recv(&mut buf);
                    continue;
                }
                _ => continue,
            }
            let opened = match sensor.take() {
                Some(client) => Ok(client),
                None => Client::open(&SENSOR, 1, 0, &mut buf, WAIT),
            };
            let mut client = match opened {
                Ok(client) => client,
                Err(Error::Stopped) => return,
                // Looking for it started it: the next tick finds it.
                Err(Error::NoProvider) => {
                    line("no sensor runs yet").info();
                    continue;
                }
                Err(e) => {
                    line("the sensor did not open: error ")
                        .num(u64::from(e.code()))
                        .error();
                    continue;
                }
            };
            match client.invoke(10, none, &mut buf, WAIT) {
                Ok(mut reading) => {
                    reading.array();
                    let warm = reading.uint().unwrap_or(0);
                    let count = reading.uint().unwrap_or(0);
                    let point = if warm % 100 < 10 { ".0" } else { "." };
                    line("")
                        .num(warm / 100)
                        .text(point)
                        .num(warm % 100)
                        .text(" degrees, reading ")
                        .num(count)
                        .info();
                    sensor = Some(client);
                }
                Err(Error::Stopped) => return,
                // The provider ended or is busy: opened again next time.
                Err(e) => line("no reading: error ").num(u64::from(e.code())).error(),
            }
        }
    }
}
