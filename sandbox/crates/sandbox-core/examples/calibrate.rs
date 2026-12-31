//! Measures the interpreter alone: loads a flat RISC-V binary at 0x10000,
//! gives it 1 MiB of memory at 0x100000, and runs it for a number of
//! instructions.
//!
//! `cargo run --release -p sandbox-core --example calibrate -- <binary> [instructions]`

use std::time::Instant;

use sandbox_core::cpu::Cpu;
use sandbox_core::mem::{AddressSpace, PageBudget};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let code = std::fs::read(&args[1]).expect("cannot read the binary");
    let budget: u64 = args
        .get(2)
        .and_then(|s| s.parse().ok())
        .unwrap_or(200_000_000);
    let mut mem = AddressSpace::new(PageBudget::new(4096, 4096));
    mem.map(0x10000, 0x10000).expect("map");
    mem.map(0x10_0000, 0x10_0000).expect("map");
    mem.write_bytes(0x10000, &code).expect("write");
    let mut cpu = Cpu::new();
    cpu.pc = 0x10000;
    cpu.x[2] = 0x20_0000;
    let started = Instant::now();
    let (n, trap) = cpu.run(&mut mem, budget);
    let secs = started.elapsed().as_secs_f64();
    println!(
        "{n} instructions, {trap:?}, {:.1} MIPS, a0 = {:#x}",
        n as f64 / secs / 1e6,
        cpu.x[10]
    );
}
