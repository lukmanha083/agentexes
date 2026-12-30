//! A container that sends readings to the cloud (contract C6 §6.5): a
//! pretend sensor of the air, read every 10 s, with a batch each minute.
//! While the device does not know the time of day, or has no room for a
//! message, the rows stay here and go with the next batch.
//!
//! Its third channel numbers the rows from the start of the container, so
//! that whoever reads the database sees whether one is missing.
#![no_std]

use edge_sdk::batch::{Batch, Channel};
use edge_sdk::{line, monotonic_us, poll, publish, timer, wall_ms, Event};

const TOPIC: &str = "telemetry/climate";
const PERIOD_MS: u32 = 10_000;
/// Rows of a batch.
const ROWS: usize = 6;
/// The most rows that are kept: ten minutes.
const MOST: usize = 60;

/// What a sensor would say: the temperature and the humidity, in
/// hundredths.
fn read(row: i32) -> [i32; 3] {
    [2100 + row * 7 % 300, 5500 - row * 13 % 700, row]
}

#[no_mangle]
pub extern "C" fn _start() {
    let channel = |number, decimals| Channel { number, decimals };
    let mut batch: Batch<3, MOST> = Batch::new([channel(0, 2), channel(1, 2), channel(2, 0)]);
    if let Err(errno) = timer(PERIOD_MS, PERIOD_MS) {
        line("no timer: error ").num(u64::from(errno.0)).error();
        return;
    }
    let mut row = 0;
    let mut events = [Event::default(); 4];
    let mut buf = [0u8; 1024];
    loop {
        let n = poll(&mut events, -1);
        for event in &events[..n] {
            match event.kind {
                Event::STOP => return,
                Event::TIMER => {
                    if !batch.add(monotonic_us() / 1000, read(row)) {
                        line("row ").num(row as u64).text(" is lost").error();
                    }
                    row += 1;
                    if batch.rows() >= ROWS {
                        send(&mut batch, &mut buf);
                    }
                }
                _ => {}
            }
        }
    }
}

fn send(batch: &mut Batch<3, MOST>, buf: &mut [u8]) {
    let Ok(now) = wall_ms() else {
        return;
    };
    let start = now - (monotonic_us() / 1000) as i64;
    let Some(length) = batch.write(start, buf) else {
        line("a batch does not fit").error();
        return;
    };
    match publish(TOPIC, &buf[..length]) {
        Ok(()) => {
            line("a batch of ")
                .num(batch.rows() as u64)
                .text(" rows, ")
                .num(length as u64)
                .text(" bytes")
                .info();
            batch.clear(start);
        }
        Err(errno) => line("not taken: error ").num(u64::from(errno.0)).error(),
    }
}
