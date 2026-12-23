//! A container that provides a service (contract C3): a pretend sensor of
//! the air, which other containers read. Its manifest has a `service`
//! trigger, so the device starts it when a container looks for the
//! service, and nobody has to start it first.
//!
//! Method 10, `read`: no arguments; gives `[temperature in hundredths of a
//! degree, readings so far]`.
#![no_std]

use edge_sdk::rpc::Provider;
use edge_sdk::{ipc, line, poll, Errno, Event};

/// The interface, as `manifest.json` names it under `provides`.
const SERVICE: [u8; 16] = [
    0x0b, 0x1d, 0x5c, 0x1e, 0x7a, 0x2f, 0x4e, 0x3b, 0x8c, 0x9d, 0x0e, 0x1f, 0x2a, 0x3b, 0x4c, 0x5d,
];
const READ: u32 = 10;

#[no_mangle]
pub extern "C" fn _start() {
    let mut service = match Provider::<4>::listen(&SERVICE, 1, 0, 10, "env") {
        Ok(service) => service,
        Err(errno) => {
            line("cannot listen: error ")
                .num(u64::from(errno.0))
                .error();
            return;
        }
    };
    line("the sensor is ready").info();
    let mut readings = 0u64;
    let mut events = [Event::default(); 4];
    let (mut message, mut reply) = ([0u8; 96], [0u8; 96]);
    loop {
        let n = poll(&mut events, -1);
        for event in &events[..n] {
            match event.kind {
                Event::STOP => {
                    line("asked to stop after ")
                        .num(readings)
                        .text(" readings")
                        .info();
                    return;
                }
                Event::MESSAGE => {
                    let Ok((stamp, payload)) = ipc::recv(&mut message) else {
                        continue;
                    };
                    service.serve(stamp, payload, &mut reply, |method, _args, result| {
                        match method {
                            READ => {
                                readings += 1;
                                // A sensor would be read here.
                                let warm = 2150 + (readings % 7) * 5;
                                result.array(2).uint(warm).uint(readings);
                                Ok(())
                            }
                            _ => Err(Errno::INVALID_ARGUMENT.0),
                        }
                    });
                }
                _ => {}
            }
        }
    }
}
