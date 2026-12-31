//! Loads a RISC-V ELF program into a new address space and builds its stack.

use alloc::vec::Vec;

use crate::cpu::Cpu;
use crate::fs::{Errno, Fs};
use crate::mem::{AddressSpace, Fault, PageBudget, page_up};

/// Where a position-independent program is loaded.
const PIE_BASE: u64 = 0x0020_0000;
/// Where the dynamic loader is loaded.
const INTERP_BASE: u64 = 0x3000_0000;
/// The lowest address `mmap` hands out.
pub const MMAP_BASE: u64 = 0x4000_0000;
/// The end of the area `mmap` hands out.
pub const MMAP_END: u64 = 0xb000_0000;
/// The top of the stack.
pub const STACK_TOP: u64 = 0xc000_0000;
/// The stack's size.
pub const STACK_SIZE: u64 = 8 << 20;
/// A page holding the code a signal handler returns to.
pub const TRAMPOLINE: u64 = 0xc000_0000;
/// Most bytes of arguments and environment a program may be given.
pub const ARG_MAX: usize = 256 * 1024;

/// A program ready to run.
pub struct Image {
    /// Its memory.
    pub mem: AddressSpace,
    /// Its registers.
    pub cpu: Cpu,
    /// The end of its data, where the heap starts.
    pub brk: u64,
}

struct Loaded {
    entry: u64,
    phdr: u64,
    phnum: u64,
    end: u64,
    interp: Option<Vec<u8>>,
    bias: u64,
}

// The readers take an offset a file gave: none adds to it before the
// length of the file is known to allow it.
fn u16_at(d: &[u8], off: usize) -> Option<u16> {
    d.get(off..)?.first_chunk().copied().map(u16::from_le_bytes)
}

fn u32_at(d: &[u8], off: usize) -> Option<u32> {
    d.get(off..)?.first_chunk().copied().map(u32::from_le_bytes)
}

fn u64_at(d: &[u8], off: usize) -> Option<u64> {
    d.get(off..)?.first_chunk().copied().map(u64::from_le_bytes)
}

fn load(mem: &mut AddressSpace, d: &[u8], pie_base: u64) -> Result<Loaded, Errno> {
    parse(mem, d, pie_base)
        .ok_or(Errno::ENOEXEC)?
        .map_err(|f| match f {
            Fault::OutOfMemory => Errno::ENOMEM,
            Fault::Unmapped(_) => Errno::ENOEXEC,
        })
}

/// `None` if the file is not a program this loader accepts.
fn parse(mem: &mut AddressSpace, d: &[u8], pie_base: u64) -> Option<Result<Loaded, Fault>> {
    // 64-bit, little-endian, RISC-V, executable or position-independent.
    if d.get(..6)? != b"\x7fELF\x02\x01" || u16_at(d, 18)? != 243 {
        return None;
    }
    let bias = match u16_at(d, 16)? {
        2 => 0,
        3 => pie_base,
        _ => return None,
    };
    let entry = u64_at(d, 24)?.checked_add(bias)?;
    let phoff = usize::try_from(u64_at(d, 32)?).ok()?;
    let phentsize = usize::from(u16_at(d, 54)?);
    let phnum = usize::from(u16_at(d, 56)?);
    if phentsize < 56 {
        return None;
    }
    let mut out = Loaded {
        entry,
        phdr: 0,
        phnum: phnum as u64,
        end: 0,
        interp: None,
        bias,
    };
    for i in 0..phnum {
        // The header, all of it, so that the offsets in it are in the file.
        let ph = phoff.checked_add(i.checked_mul(phentsize)?)?;
        let ph: &[u8; 56] = d.get(ph..)?.first_chunk()?;
        let kind = u32_at(ph, 0)?;
        let offset = usize::try_from(u64_at(ph, 8)?).ok()?;
        let vaddr = u64_at(ph, 16)?.checked_add(bias)?;
        let filesz = usize::try_from(u64_at(ph, 32)?).ok()?;
        let memsz = u64_at(ph, 40)?;
        match kind {
            // PT_LOAD
            1 => {
                if memsz == 0 {
                    continue;
                }
                let bytes = d.get(offset..offset.checked_add(filesz)?)?;
                let end = vaddr.checked_add(memsz)?;
                if (filesz as u64) > memsz || end > MMAP_BASE {
                    return None;
                }
                // Segments may share a page: map only what is not mapped yet.
                let mut start = vaddr & !0xfff;
                if mem.is_mapped(start) {
                    start += 4096;
                }
                if start < end
                    && let Err(f) = mem.map(start, end - start)
                {
                    return Some(Err(f));
                }
                if let Err(f) = mem.write_bytes(vaddr, bytes) {
                    return Some(Err(f));
                }
                out.end = out.end.max(end);
                if offset == 0 && out.phdr == 0 {
                    out.phdr = vaddr.checked_add(phoff as u64)?;
                }
            }
            // PT_INTERP
            3 => {
                let bytes = d.get(offset..offset.checked_add(filesz)?)?;
                let path = bytes.split(|&b| b == 0).next()?;
                out.interp = Some(path.to_vec());
            }
            // PT_PHDR
            6 => out.phdr = vaddr,
            _ => {}
        }
    }
    (out.end != 0).then_some(Ok(out))
}

/// Builds the image of the program in `data`, with the given arguments and
/// environment. `path` is what the program sees as its own name.
pub fn build(
    fs: &Fs,
    budget: &PageBudget,
    data: &[u8],
    path: &[u8],
    argv: &[Vec<u8>],
    envp: &[Vec<u8>],
    random: [u8; 16],
) -> Result<Image, Errno> {
    let total: usize = argv.iter().chain(envp).map(|s| s.len() + 9).sum();
    if total > ARG_MAX {
        return Err(Errno::E2BIG);
    }
    let mut mem = AddressSpace::new(budget.clone());
    let main = load(&mut mem, data, PIE_BASE)?;
    let mut entry = main.entry;
    let mut base = 0;
    if let Some(interp) = &main.interp {
        let ino = fs.resolve(b"/", interp, true)?.ino.ok_or(Errno::ENOENT)?;
        let loader = load(&mut mem, fs.file(ino)?, INTERP_BASE)?;
        entry = loader.entry;
        base = loader.bias;
    }

    let oom = |_: Fault| Errno::ENOMEM;
    mem.map(STACK_TOP - STACK_SIZE, STACK_SIZE).map_err(oom)?;
    mem.map(TRAMPOLINE, 4096).map_err(oom)?;
    // li a7, 139 (rt_sigreturn); ecall
    mem.write_u32(TRAMPOLINE, 0x08b0_0893).map_err(oom)?;
    mem.write_u32(TRAMPOLINE + 4, 0x0000_0073).map_err(oom)?;

    // Strings, from the top of the stack down.
    let mut sp = STACK_TOP;
    let mut push = |mem: &mut AddressSpace, bytes: &[u8]| -> Result<u64, Errno> {
        sp -= bytes.len() as u64 + 1;
        mem.write_bytes(sp, bytes).map_err(oom)?;
        Ok(sp)
    };
    let execfn = push(&mut mem, path)?;
    let random_at = push(&mut mem, &random)?;
    let mut env_ptrs = Vec::with_capacity(envp.len());
    for e in envp.iter().rev() {
        env_ptrs.push(push(&mut mem, e)?);
    }
    env_ptrs.reverse();
    let mut arg_ptrs = Vec::with_capacity(argv.len());
    for a in argv.iter().rev() {
        arg_ptrs.push(push(&mut mem, a)?);
    }
    arg_ptrs.reverse();

    // I, M, A, F, D, C
    let hwcap = (1 << 8) | (1 << 12) | 1 | (1 << 5) | (1 << 3) | (1 << 2);
    let auxv: [(u64, u64); 15] = [
        (3, main.phdr),
        (4, 56),
        (5, main.phnum),
        (6, 4096),
        (7, base),
        (8, 0),
        (9, main.entry),
        (11, 0),
        (12, 0),
        (13, 0),
        (14, 0),
        (16, hwcap),
        (17, 100),
        (25, random_at),
        (31, execfn),
    ];
    let mut words: Vec<u64> = Vec::new();
    words.push(argv.len() as u64);
    words.extend(&arg_ptrs);
    words.push(0);
    words.extend(&env_ptrs);
    words.push(0);
    for (k, v) in auxv {
        words.push(k);
        words.push(v);
    }
    words.extend([0, 0]);
    let sp = (sp - words.len() as u64 * 8) & !15;
    let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    mem.write_bytes(sp, &bytes).map_err(oom)?;

    let mut cpu = Cpu::new();
    cpu.pc = entry;
    cpu.x[2] = sp;
    Ok(Image {
        mem,
        cpu,
        brk: page_up(main.end),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A header of a RISC-V program with one program header at `phoff`.
    fn header(phoff: u64) -> Vec<u8> {
        let mut d = alloc::vec![0u8; 64 + 56];
        d[..6].copy_from_slice(b"\x7fELF\x02\x01");
        d[16..18].copy_from_slice(&2u16.to_le_bytes());
        d[18..20].copy_from_slice(&243u16.to_le_bytes());
        d[32..40].copy_from_slice(&phoff.to_le_bytes());
        d[54..56].copy_from_slice(&56u16.to_le_bytes());
        d[56..58].copy_from_slice(&1u16.to_le_bytes());
        // A segment to load: 16 bytes of the file, a page of memory.
        d[64..68].copy_from_slice(&1u32.to_le_bytes());
        d[80..88].copy_from_slice(&0x10000u64.to_le_bytes());
        d[96..104].copy_from_slice(&16u64.to_le_bytes());
        d[104..112].copy_from_slice(&4096u64.to_le_bytes());
        d
    }

    #[test]
    fn an_offset_outside_the_file_is_no_program() {
        let budget = PageBudget::new(64, 64);
        for phoff in [64, 65, 120, 1 << 40, u64::MAX - 55, u64::MAX - 3, u64::MAX] {
            let mut mem = AddressSpace::new(budget.clone());
            let got = load(&mut mem, &header(phoff), 0).map(|l| l.phnum);
            // Only the first is where the header is, whole.
            let want = if phoff == 64 {
                Ok(1)
            } else {
                Err(Errno::ENOEXEC)
            };
            assert_eq!(got, want, "{phoff}");
        }
        let mut mem = AddressSpace::new(budget);
        assert_eq!(
            load(&mut mem, &header(64)[..40], 0).map(|l| l.phnum),
            Err(Errno::ENOEXEC)
        );
    }
}
