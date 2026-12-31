//! An interpreter for user-mode RV64GC (RV64IMAFDC with Zicsr and Zifencei).
//!
//! Floating-point arithmetic always rounds to nearest-even and never sets the
//! exception flags; conversions to integers honour the rounding mode. Every
//! NaN an operation produces is the canonical one, so results are the same on
//! every host.

use core::num::FpCategory;

use crate::mem::{AddressSpace, Fault};

/// Why the interpreter stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trap {
    /// The instruction budget is used up.
    Budget,
    /// An `ecall`; the program counter still points at it.
    Ecall,
    /// An `ebreak`.
    Ebreak,
    /// A memory access failed; the program counter points at the instruction.
    Fault(Fault),
    /// An instruction that is not implemented or not valid.
    Illegal(u32),
}

enum Stop {
    Trap(Trap),
    /// The code page was written to: fetch it again.
    Reload,
}

impl From<Fault> for Stop {
    fn from(f: Fault) -> Self {
        Stop::Trap(Trap::Fault(f))
    }
}

/// The registers of one hart.
#[derive(Clone, Debug)]
pub struct Cpu {
    /// Integer registers; `x[0]` stays zero.
    pub x: [u64; 32],
    /// Floating-point registers as raw bits; single values are NaN-boxed.
    pub f: [u64; 32],
    /// Program counter.
    pub pc: u64,
    /// Floating-point control and status register.
    pub fcsr: u32,
    reservation: u64,
}

const CANON_F32: u32 = 0x7fc0_0000;
const CANON_F64: u64 = 0x7ff8_0000_0000_0000;
const BOX: u64 = 0xffff_ffff_0000_0000;

impl Default for Cpu {
    fn default() -> Self {
        Self::new()
    }
}

impl Cpu {
    /// All registers zero.
    pub fn new() -> Self {
        Self {
            x: [0; 32],
            f: [0; 32],
            pc: 0,
            fcsr: 0,
            reservation: u64::MAX,
        }
    }

    /// Runs at most `budget` instructions. Returns how many were run and why
    /// it stopped.
    #[allow(clippy::too_many_lines)]
    pub fn run(&mut self, mem: &mut AddressSpace, budget: u64) -> (u64, Trap) {
        let mut n = 0u64;
        let trap = 'outer: loop {
            if self.pc & 1 != 0 {
                break Trap::Illegal(0);
            }
            let code = match mem.code_at(self.pc) {
                Ok(c) => c,
                Err(f) => break Trap::Fault(f),
            };
            let slots = &*code.slots;
            let base = self.pc & !0xfff;
            let code_pn = base >> 12;
            // A memory access of a fast instruction: a fault ends the run.
            macro_rules! mem {
                ($e:expr) => {
                    match $e {
                        Ok(v) => v,
                        Err(f) => break 'outer Trap::Fault(f),
                    }
                };
            }
            loop {
                if n >= budget {
                    break 'outer Trap::Budget;
                }
                let pc = self.pc;
                let off = pc.wrapping_sub(base);
                if off >= 4096 || off & 1 != 0 {
                    continue 'outer;
                }
                let slot = &slots[(off >> 1) as usize & 2047];
                let mut raw = slot.get();
                if raw == 0 {
                    raw = decode(mem!(mem.page_rc(pc)).bytes(), off as usize);
                    slot.set(raw);
                }
                n += 1;
                let imm = i64::from(raw as u32 as i32) as u64;
                let rd = ((raw >> 40) & 31) as usize;
                let rs1 = ((raw >> 48) & 31) as usize;
                let rs2 = ((raw >> 56) & 31) as usize;
                let len = 2 + ((raw >> 46) & 2);
                let next = pc.wrapping_add(len);
                let a = self.x[rs1];
                let b = self.x[rs2];
                match (raw >> 32) as u8 {
                    k::NOP => {}
                    k::LUI => self.x[rd] = imm,
                    k::AUIPC => self.x[rd] = pc.wrapping_add(imm),
                    k::JAL => {
                        self.set(rd, next);
                        self.pc = pc.wrapping_add(imm);
                        continue;
                    }
                    k::JALR => {
                        self.set(rd, next);
                        self.pc = a.wrapping_add(imm) & !1;
                        continue;
                    }
                    kind @ k::BEQ..=k::BGEU => {
                        let taken = match kind {
                            k::BEQ => a == b,
                            k::BNE => a != b,
                            k::BLT => (a as i64) < (b as i64),
                            k::BGE => (a as i64) >= (b as i64),
                            k::BLTU => a < b,
                            _ => a >= b,
                        };
                        self.pc = if taken { pc.wrapping_add(imm) } else { next };
                        continue;
                    }
                    k::LB => {
                        self.x[rd] =
                            i64::from(i8::from_le_bytes(mem!(mem.read(a.wrapping_add(imm))))) as u64
                    }
                    k::LH => {
                        self.x[rd] =
                            i64::from(i16::from_le_bytes(mem!(mem.read(a.wrapping_add(imm)))))
                                as u64
                    }
                    k::LW => {
                        self.x[rd] =
                            i64::from(i32::from_le_bytes(mem!(mem.read(a.wrapping_add(imm)))))
                                as u64
                    }
                    k::LD => self.x[rd] = u64::from_le_bytes(mem!(mem.read(a.wrapping_add(imm)))),
                    k::LBU => {
                        self.x[rd] =
                            u64::from(u8::from_le_bytes(mem!(mem.read(a.wrapping_add(imm)))))
                    }
                    k::LHU => {
                        self.x[rd] =
                            u64::from(u16::from_le_bytes(mem!(mem.read(a.wrapping_add(imm)))))
                    }
                    k::LWU => {
                        self.x[rd] =
                            u64::from(u32::from_le_bytes(mem!(mem.read(a.wrapping_add(imm)))))
                    }
                    k::FLD => self.f[rd] = u64::from_le_bytes(mem!(mem.read(a.wrapping_add(imm)))),
                    kind @ k::SB..=k::FSD => {
                        let addr = a.wrapping_add(imm);
                        let width = match kind {
                            k::SB => {
                                mem!(mem.write(addr, (b as u8).to_le_bytes()));
                                1
                            }
                            k::SH => {
                                mem!(mem.write(addr, (b as u16).to_le_bytes()));
                                2
                            }
                            k::SW => {
                                mem!(mem.write(addr, (b as u32).to_le_bytes()));
                                4
                            }
                            k::SD => {
                                mem!(mem.write(addr, b.to_le_bytes()));
                                8
                            }
                            _ => {
                                mem!(mem.write(addr, self.f[rs2].to_le_bytes()));
                                8
                            }
                        };
                        self.pc = next;
                        if wrote_code(addr, width, code_pn) {
                            continue 'outer;
                        }
                        continue;
                    }
                    k::ADDI => self.x[rd] = a.wrapping_add(imm),
                    k::SLTI => self.x[rd] = u64::from((a as i64) < (imm as i64)),
                    k::SLTIU => self.x[rd] = u64::from(a < imm),
                    k::XORI => self.x[rd] = a ^ imm,
                    k::ORI => self.x[rd] = a | imm,
                    k::ANDI => self.x[rd] = a & imm,
                    k::SLLI => self.x[rd] = a << (imm & 63),
                    k::SRLI => self.x[rd] = a >> (imm & 63),
                    k::SRAI => self.x[rd] = ((a as i64) >> (imm & 63)) as u64,
                    k::ADDIW => {
                        self.x[rd] = i64::from((a as u32).wrapping_add(imm as u32) as i32) as u64
                    }
                    k::SLLIW => self.x[rd] = i64::from(((a as u32) << (imm & 31)) as i32) as u64,
                    k::SRLIW => self.x[rd] = i64::from(((a as u32) >> (imm & 31)) as i32) as u64,
                    k::SRAIW => self.x[rd] = i64::from((a as i32) >> (imm & 31)) as u64,
                    k::ADD => self.x[rd] = a.wrapping_add(b),
                    k::SUB => self.x[rd] = a.wrapping_sub(b),
                    k::SLL => self.x[rd] = a << (b & 63),
                    k::SLT => self.x[rd] = u64::from((a as i64) < (b as i64)),
                    k::SLTU => self.x[rd] = u64::from(a < b),
                    k::XOR => self.x[rd] = a ^ b,
                    k::SRL => self.x[rd] = a >> (b & 63),
                    k::SRA => self.x[rd] = ((a as i64) >> (b & 63)) as u64,
                    k::OR => self.x[rd] = a | b,
                    k::AND => self.x[rd] = a & b,
                    k::MUL => self.x[rd] = a.wrapping_mul(b),
                    k::ADDW => {
                        self.x[rd] = i64::from((a as u32).wrapping_add(b as u32) as i32) as u64
                    }
                    k::SUBW => {
                        self.x[rd] = i64::from((a as u32).wrapping_sub(b as u32) as i32) as u64
                    }
                    k::SLLW => self.x[rd] = i64::from(((a as u32) << (b & 31)) as i32) as u64,
                    k::SRLW => self.x[rd] = i64::from(((a as u32) >> (b & 31)) as i32) as u64,
                    k::SRAW => self.x[rd] = i64::from((a as i32) >> (b & 31)) as u64,
                    k::MULW => {
                        self.x[rd] = i64::from((a as u32).wrapping_mul(b as u32) as i32) as u64
                    }
                    _ => {
                        // Everything else takes the general path.
                        let lo = u16::from_le_bytes(mem!(mem.read(pc)));
                        let insn = if lo & 3 != 3 {
                            expand(lo)
                        } else {
                            let hi = mem!(mem.read::<2>(pc + 2));
                            u32::from(lo) | u32::from(u16::from_le_bytes(hi)) << 16
                        };
                        match self.exec(mem, insn, pc, len, code_pn) {
                            Ok(()) => {}
                            Err(Stop::Reload) => continue 'outer,
                            Err(Stop::Trap(t)) => break 'outer t,
                        }
                        continue;
                    }
                }
                self.pc = next;
            }
        };
        (n, trap)
    }

    #[inline]
    fn set(&mut self, rd: usize, v: u64) {
        if rd != 0 {
            self.x[rd] = v;
        }
    }

    fn fs(&self, r: usize) -> f32 {
        let v = self.f[r];
        f32::from_bits(if v & BOX == BOX { v as u32 } else { CANON_F32 })
    }

    fn set_fs(&mut self, r: usize, v: f32) {
        let bits = if v.is_nan() { CANON_F32 } else { v.to_bits() };
        self.f[r] = BOX | u64::from(bits);
    }

    fn fd(&self, r: usize) -> f64 {
        f64::from_bits(self.f[r])
    }

    fn set_fd(&mut self, r: usize, v: f64) {
        self.f[r] = if v.is_nan() { CANON_F64 } else { v.to_bits() };
    }

    fn rm(&self, insn: u32) -> u32 {
        let rm = (insn >> 12) & 7;
        if rm == 7 { (self.fcsr >> 5) & 7 } else { rm }
    }

    #[inline]
    fn store<const N: usize>(
        &mut self,
        mem: &mut AddressSpace,
        addr: u64,
        val: [u8; N],
        next: u64,
        code_pn: u64,
    ) -> Result<(), Stop> {
        mem.write(addr, val)?;
        self.pc = next;
        if wrote_code(addr, N as u64, code_pn) {
            Err(Stop::Reload)
        } else {
            Ok(())
        }
    }

    #[allow(clippy::too_many_lines)]
    fn exec(
        &mut self,
        mem: &mut AddressSpace,
        insn: u32,
        pc: u64,
        len: u64,
        code_pn: u64,
    ) -> Result<(), Stop> {
        let rd = ((insn >> 7) & 31) as usize;
        let rs1 = ((insn >> 15) & 31) as usize;
        let rs2 = ((insn >> 20) & 31) as usize;
        let f3 = (insn >> 12) & 7;
        let f7 = insn >> 25;
        let next = pc.wrapping_add(len);
        let imm_i = i64::from(insn as i32 >> 20) as u64;
        let illegal = Err(Stop::Trap(Trap::Illegal(insn)));

        match insn & 0x7f {
            // LOAD
            0x03 => {
                let addr = self.x[rs1].wrapping_add(imm_i);
                let v = match f3 {
                    0 => i64::from(i8::from_le_bytes(mem.read(addr)?)) as u64,
                    1 => i64::from(i16::from_le_bytes(mem.read(addr)?)) as u64,
                    2 => i64::from(i32::from_le_bytes(mem.read(addr)?)) as u64,
                    3 => u64::from_le_bytes(mem.read(addr)?),
                    4 => u64::from(u8::from_le_bytes(mem.read(addr)?)),
                    5 => u64::from(u16::from_le_bytes(mem.read(addr)?)),
                    6 => u64::from(u32::from_le_bytes(mem.read(addr)?)),
                    _ => return illegal,
                };
                self.set(rd, v);
            }
            // LOAD-FP
            0x07 => {
                let addr = self.x[rs1].wrapping_add(imm_i);
                match f3 {
                    2 => self.f[rd] = BOX | u64::from(u32::from_le_bytes(mem.read(addr)?)),
                    3 => self.f[rd] = u64::from_le_bytes(mem.read(addr)?),
                    _ => return illegal,
                }
            }
            // MISC-MEM: fence, fence.i
            0x0f => {}
            // OP-IMM
            0x13 => {
                let a = self.x[rs1];
                let sh = (insn >> 20) & 63;
                let v = match f3 {
                    0 => a.wrapping_add(imm_i),
                    1 if f7 >> 1 == 0 => a << sh,
                    2 => u64::from((a as i64) < (imm_i as i64)),
                    3 => u64::from(a < imm_i),
                    4 => a ^ imm_i,
                    5 if f7 >> 1 == 0 => a >> sh,
                    5 if f7 >> 1 == 0x10 => ((a as i64) >> sh) as u64,
                    6 => a | imm_i,
                    7 => a & imm_i,
                    _ => return illegal,
                };
                self.set(rd, v);
            }
            // AUIPC
            0x17 => self.set(
                rd,
                pc.wrapping_add(i64::from((insn & 0xffff_f000) as i32) as u64),
            ),
            // OP-IMM-32
            0x1b => {
                let a = self.x[rs1] as u32;
                let sh = (insn >> 20) & 31;
                let v = match (f3, f7) {
                    (0, _) => a.wrapping_add(imm_i as u32),
                    (1, 0) => a << sh,
                    (5, 0) => a >> sh,
                    (5, 0x20) => ((a as i32) >> sh) as u32,
                    _ => return illegal,
                };
                self.set(rd, i64::from(v as i32) as u64);
            }
            // STORE
            0x23 => {
                let imm = i64::from(((insn as i32 >> 25) << 5) | ((insn >> 7) & 31) as i32) as u64;
                let addr = self.x[rs1].wrapping_add(imm);
                let v = self.x[rs2];
                return match f3 {
                    0 => self.store(mem, addr, (v as u8).to_le_bytes(), next, code_pn),
                    1 => self.store(mem, addr, (v as u16).to_le_bytes(), next, code_pn),
                    2 => self.store(mem, addr, (v as u32).to_le_bytes(), next, code_pn),
                    3 => self.store(mem, addr, v.to_le_bytes(), next, code_pn),
                    _ => illegal,
                };
            }
            // STORE-FP
            0x27 => {
                let imm = i64::from(((insn as i32 >> 25) << 5) | ((insn >> 7) & 31) as i32) as u64;
                let addr = self.x[rs1].wrapping_add(imm);
                let v = self.f[rs2];
                return match f3 {
                    2 => self.store(mem, addr, (v as u32).to_le_bytes(), next, code_pn),
                    3 => self.store(mem, addr, v.to_le_bytes(), next, code_pn),
                    _ => illegal,
                };
            }
            // AMO
            0x2f => return self.atomic(mem, insn, next, code_pn),
            // OP
            0x33 => {
                let (a, b) = (self.x[rs1], self.x[rs2]);
                let v = match (f7, f3) {
                    (0, 0) => a.wrapping_add(b),
                    (0x20, 0) => a.wrapping_sub(b),
                    (0, 1) => a << (b & 63),
                    (0, 2) => u64::from((a as i64) < (b as i64)),
                    (0, 3) => u64::from(a < b),
                    (0, 4) => a ^ b,
                    (0, 5) => a >> (b & 63),
                    (0x20, 5) => ((a as i64) >> (b & 63)) as u64,
                    (0, 6) => a | b,
                    (0, 7) => a & b,
                    (1, 0) => a.wrapping_mul(b),
                    (1, 1) => ((i128::from(a as i64) * i128::from(b as i64)) >> 64) as u64,
                    (1, 2) => ((i128::from(a as i64) * i128::from(b)) >> 64) as u64,
                    (1, 3) => ((u128::from(a) * u128::from(b)) >> 64) as u64,
                    (1, 4) => {
                        if b == 0 {
                            u64::MAX
                        } else {
                            (a as i64).wrapping_div(b as i64) as u64
                        }
                    }
                    (1, 5) => a.checked_div(b).unwrap_or(u64::MAX),
                    (1, 6) => {
                        if b == 0 {
                            a
                        } else {
                            (a as i64).wrapping_rem(b as i64) as u64
                        }
                    }
                    (1, 7) => a.checked_rem(b).unwrap_or(a),
                    _ => return illegal,
                };
                self.set(rd, v);
            }
            // LUI
            0x37 => self.set(rd, i64::from((insn & 0xffff_f000) as i32) as u64),
            // OP-32
            0x3b => {
                let (a, b) = (self.x[rs1] as u32, self.x[rs2] as u32);
                let v = match (f7, f3) {
                    (0, 0) => a.wrapping_add(b),
                    (0x20, 0) => a.wrapping_sub(b),
                    (0, 1) => a << (b & 31),
                    (0, 5) => a >> (b & 31),
                    (0x20, 5) => ((a as i32) >> (b & 31)) as u32,
                    (1, 0) => a.wrapping_mul(b),
                    (1, 4) => {
                        if b == 0 {
                            u32::MAX
                        } else {
                            (a as i32).wrapping_div(b as i32) as u32
                        }
                    }
                    (1, 5) => a.checked_div(b).unwrap_or(u32::MAX),
                    (1, 6) => {
                        if b == 0 {
                            a
                        } else {
                            (a as i32).wrapping_rem(b as i32) as u32
                        }
                    }
                    (1, 7) => a.checked_rem(b).unwrap_or(a),
                    _ => return illegal,
                };
                self.set(rd, i64::from(v as i32) as u64);
            }
            // FMADD, FMSUB, FNMSUB, FNMADD
            op @ (0x43 | 0x47 | 0x4b | 0x4f) => {
                let rs3 = (insn >> 27) as usize;
                match (insn >> 25) & 3 {
                    0 => {
                        let (a, b, c) = (self.fs(rs1), self.fs(rs2), self.fs(rs3));
                        let v = match op {
                            0x43 => libm::fmaf(a, b, c),
                            0x47 => libm::fmaf(a, b, -c),
                            0x4b => libm::fmaf(-a, b, c),
                            _ => libm::fmaf(-a, b, -c),
                        };
                        self.set_fs(rd, v);
                    }
                    1 => {
                        let (a, b, c) = (self.fd(rs1), self.fd(rs2), self.fd(rs3));
                        let v = match op {
                            0x43 => libm::fma(a, b, c),
                            0x47 => libm::fma(a, b, -c),
                            0x4b => libm::fma(-a, b, c),
                            _ => libm::fma(-a, b, -c),
                        };
                        self.set_fd(rd, v);
                    }
                    _ => return illegal,
                }
            }
            // OP-FP
            0x53 => {
                if !self.float(insn) {
                    return illegal;
                }
            }
            // BRANCH
            0x63 => {
                let (a, b) = (self.x[rs1], self.x[rs2]);
                let taken = match f3 {
                    0 => a == b,
                    1 => a != b,
                    4 => (a as i64) < (b as i64),
                    5 => (a as i64) >= (b as i64),
                    6 => a < b,
                    7 => a >= b,
                    _ => return illegal,
                };
                if taken {
                    let imm = ((insn as i32 >> 31) << 12)
                        | (((insn >> 7) & 1) << 11) as i32
                        | (((insn >> 25) & 0x3f) << 5) as i32
                        | (((insn >> 8) & 0xf) << 1) as i32;
                    self.pc = pc.wrapping_add(i64::from(imm) as u64);
                    return Ok(());
                }
            }
            // JALR
            0x67 => {
                let target = self.x[rs1].wrapping_add(imm_i) & !1;
                self.set(rd, next);
                self.pc = target;
                return Ok(());
            }
            // JAL
            0x6f => {
                let imm = ((insn as i32 >> 31) << 20)
                    | (((insn >> 12) & 0xff) << 12) as i32
                    | (((insn >> 20) & 1) << 11) as i32
                    | (((insn >> 21) & 0x3ff) << 1) as i32;
                self.set(rd, next);
                self.pc = pc.wrapping_add(i64::from(imm) as u64);
                return Ok(());
            }
            // SYSTEM
            0x73 => {
                if f3 == 0 {
                    return match insn >> 20 {
                        0 => Err(Stop::Trap(Trap::Ecall)),
                        1 => Err(Stop::Trap(Trap::Ebreak)),
                        _ => illegal,
                    };
                }
                let csr = insn >> 20;
                let old = match csr {
                    1 => self.fcsr & 0x1f,
                    2 => (self.fcsr >> 5) & 7,
                    3 => self.fcsr & 0xff,
                    // cycle, time, instret: not provided, read as zero.
                    0xc00..=0xc02 => 0,
                    _ => return illegal,
                };
                let src = if f3 & 4 != 0 {
                    rs1 as u32
                } else {
                    self.x[rs1] as u32
                };
                let new = match f3 & 3 {
                    1 => Some(src),
                    2 if rs1 != 0 => Some(old | src),
                    3 if rs1 != 0 => Some(old & !src),
                    2 | 3 => None,
                    _ => return illegal,
                };
                if let Some(new) = new {
                    match csr {
                        1 => self.fcsr = (self.fcsr & !0x1f) | (new & 0x1f),
                        2 => self.fcsr = (self.fcsr & !0xe0) | ((new & 7) << 5),
                        3 => self.fcsr = new & 0xff,
                        _ => {}
                    }
                }
                self.set(rd, u64::from(old));
            }
            _ => return illegal,
        }
        self.pc = next;
        Ok(())
    }

    fn atomic(
        &mut self,
        mem: &mut AddressSpace,
        insn: u32,
        next: u64,
        code_pn: u64,
    ) -> Result<(), Stop> {
        let rd = ((insn >> 7) & 31) as usize;
        let rs1 = ((insn >> 15) & 31) as usize;
        let rs2 = ((insn >> 20) & 31) as usize;
        let wide = match (insn >> 12) & 7 {
            2 => false,
            3 => true,
            _ => return Err(Stop::Trap(Trap::Illegal(insn))),
        };
        let addr = self.x[rs1];
        let load = |mem: &mut AddressSpace| -> Result<u64, Fault> {
            if wide {
                mem.read_u64(addr)
            } else {
                mem.read_u32(addr).map(|v| i64::from(v as i32) as u64)
            }
        };
        let src = self.x[rs2];
        let op = insn >> 27;
        let new = match op {
            // LR
            2 => {
                let v = load(mem)?;
                self.reservation = addr;
                self.set(rd, v);
                self.pc = next;
                return Ok(());
            }
            // SC
            3 => {
                if self.reservation != addr {
                    self.reservation = u64::MAX;
                    self.set(rd, 1);
                    self.pc = next;
                    return Ok(());
                }
                self.reservation = u64::MAX;
                self.set(rd, 0);
                src
            }
            _ => {
                let old = load(mem)?;
                let new = match (op, wide) {
                    (1, _) => src,
                    (0, _) => old.wrapping_add(src),
                    (4, _) => old ^ src,
                    (12, _) => old & src,
                    (8, _) => old | src,
                    (16, true) => (old as i64).min(src as i64) as u64,
                    (20, true) => (old as i64).max(src as i64) as u64,
                    (24, true) => old.min(src),
                    (28, true) => old.max(src),
                    (16, false) => i64::from((old as i32).min(src as i32)) as u64,
                    (20, false) => i64::from((old as i32).max(src as i32)) as u64,
                    (24, false) => u64::from((old as u32).min(src as u32)),
                    (28, false) => u64::from((old as u32).max(src as u32)),
                    _ => return Err(Stop::Trap(Trap::Illegal(insn))),
                };
                self.set(rd, old);
                new
            }
        };
        if wide {
            self.store(mem, addr, new.to_le_bytes(), next, code_pn)
        } else {
            self.store(mem, addr, (new as u32).to_le_bytes(), next, code_pn)
        }
    }

    /// Executes an OP-FP instruction. `false` if it is not a valid one.
    #[allow(clippy::too_many_lines)]
    fn float(&mut self, insn: u32) -> bool {
        let rd = ((insn >> 7) & 31) as usize;
        let rs1 = ((insn >> 15) & 31) as usize;
        let rs2 = ((insn >> 20) & 31) as usize;
        let f3 = (insn >> 12) & 7;
        let double = (insn >> 25) & 1 == 1;
        match insn >> 27 {
            // fadd, fsub, fmul, fdiv
            op @ 0..=3 => {
                if double {
                    let (a, b) = (self.fd(rs1), self.fd(rs2));
                    self.set_fd(
                        rd,
                        match op {
                            0 => a + b,
                            1 => a - b,
                            2 => a * b,
                            _ => a / b,
                        },
                    );
                } else {
                    let (a, b) = (self.fs(rs1), self.fs(rs2));
                    self.set_fs(
                        rd,
                        match op {
                            0 => a + b,
                            1 => a - b,
                            2 => a * b,
                            _ => a / b,
                        },
                    );
                }
            }
            // fsqrt
            0x0b => {
                if double {
                    self.set_fd(rd, libm::sqrt(self.fd(rs1)));
                } else {
                    self.set_fs(rd, libm::sqrtf(self.fs(rs1)));
                }
            }
            // fsgnj, fsgnjn, fsgnjx
            0x04 => {
                let (a, b, sign) = if double {
                    (self.f[rs1], self.f[rs2], 1u64 << 63)
                } else {
                    (
                        u64::from(self.fs(rs1).to_bits()),
                        u64::from(self.fs(rs2).to_bits()),
                        1u64 << 31,
                    )
                };
                let s = match f3 {
                    0 => b & sign,
                    1 => !b & sign,
                    2 => (a ^ b) & sign,
                    _ => return false,
                };
                let v = (a & !sign) | s;
                self.f[rd] = if double { v } else { BOX | v };
            }
            // fmin, fmax
            0x05 => {
                if f3 > 1 {
                    return false;
                }
                let max = f3 == 1;
                if double {
                    let v = min_max(self.fd(rs1), self.fd(rs2), max);
                    self.set_fd(rd, v);
                } else {
                    let v = min_max(f64::from(self.fs(rs1)), f64::from(self.fs(rs2)), max);
                    self.set_fs(rd, v as f32);
                }
            }
            // fcvt.s.d, fcvt.d.s
            0x08 => {
                if double {
                    self.set_fd(rd, f64::from(self.fs(rs1)));
                } else {
                    self.set_fs(rd, self.fd(rs1) as f32);
                }
            }
            // feq, flt, fle
            0x14 => {
                let (a, b) = if double {
                    (self.fd(rs1), self.fd(rs2))
                } else {
                    (f64::from(self.fs(rs1)), f64::from(self.fs(rs2)))
                };
                let v = match f3 {
                    2 => a == b,
                    1 => a < b,
                    0 => a <= b,
                    _ => return false,
                };
                self.set(rd, u64::from(v));
            }
            // fcvt.{w,wu,l,lu}.{s,d}
            0x18 => {
                let v = if double {
                    self.fd(rs1)
                } else {
                    f64::from(self.fs(rs1))
                };
                let r = round(v, self.rm(insn));
                let out = match rs2 {
                    0 if v.is_nan() => i64::from(i32::MAX) as u64,
                    0 => i64::from(r as i32) as u64,
                    1 if v.is_nan() => u64::MAX,
                    1 => i64::from(r as u32 as i32) as u64,
                    2 if v.is_nan() => i64::MAX as u64,
                    2 => r as i64 as u64,
                    3 if v.is_nan() => u64::MAX,
                    3 => r as u64,
                    _ => return false,
                };
                self.set(rd, out);
            }
            // fcvt.{s,d}.{w,wu,l,lu}
            0x1a => {
                let x = self.x[rs1];
                if double {
                    let v = match rs2 {
                        0 => f64::from(x as i32),
                        1 => f64::from(x as u32),
                        2 => x as i64 as f64,
                        3 => x as f64,
                        _ => return false,
                    };
                    self.set_fd(rd, v);
                } else {
                    let v = match rs2 {
                        0 => x as i32 as f32,
                        1 => x as u32 as f32,
                        2 => x as i64 as f32,
                        3 => x as f32,
                        _ => return false,
                    };
                    self.set_fs(rd, v);
                }
            }
            // fmv.x.{w,d}, fclass
            0x1c => {
                let v = match (f3, double) {
                    (0, true) => self.f[rs1],
                    (0, false) => i64::from(self.f[rs1] as u32 as i32) as u64,
                    (1, true) => {
                        let d = self.fd(rs1);
                        classify(
                            d.is_sign_negative(),
                            d.classify(),
                            self.f[rs1] & (1 << 51) != 0,
                        )
                    }
                    // By the single value itself: the smallest of them are
                    // subnormal as singles and normal as doubles.
                    (1, false) => {
                        let s = self.fs(rs1);
                        classify(
                            s.is_sign_negative(),
                            s.classify(),
                            s.to_bits() & (1 << 22) != 0,
                        )
                    }
                    _ => return false,
                };
                self.set(rd, v);
            }
            // fmv.{w,d}.x
            0x1e => {
                self.f[rd] = if double {
                    self.x[rs1]
                } else {
                    BOX | u64::from(self.x[rs1] as u32)
                };
            }
            _ => return false,
        }
        true
    }
}

fn min_max(a: f64, b: f64, max: bool) -> f64 {
    if a.is_nan() {
        return b;
    }
    if b.is_nan() {
        return a;
    }
    if a == b {
        // Distinguishes -0 from +0.
        let a_neg = a.is_sign_negative();
        return if a_neg == max { b } else { a };
    }
    if (a < b) != max { a } else { b }
}

fn round(v: f64, rm: u32) -> f64 {
    match rm {
        1 => libm::trunc(v),
        2 => libm::floor(v),
        3 => libm::ceil(v),
        4 => libm::round(v),
        _ => libm::rint(v),
    }
}

/// Whether a store of `width` bytes (8 at most, so two pages at most) at
/// `addr` wrote to the page `code_pn`, whose instructions are being run.
#[inline]
fn wrote_code(addr: u64, width: u64, code_pn: u64) -> bool {
    addr >> 12 == code_pn || addr.wrapping_add(width - 1) >> 12 == code_pn
}

/// What `fclass` gives for a value of the sign `neg` and the kind `class`.
fn classify(neg: bool, class: FpCategory, quiet: bool) -> u64 {
    let bit = match (class, neg) {
        (FpCategory::Nan, _) if quiet => 9,
        (FpCategory::Nan, _) => 8,
        (FpCategory::Infinite, true) => 0,
        (FpCategory::Infinite, false) => 7,
        (FpCategory::Zero, true) => 3,
        (FpCategory::Zero, false) => 4,
        (FpCategory::Subnormal, true) => 2,
        (FpCategory::Subnormal, false) => 5,
        (FpCategory::Normal, true) => 1,
        (FpCategory::Normal, false) => 6,
    };
    1 << bit
}

fn enc_i(imm: u32, rs1: u32, f3: u32, rd: u32, op: u32) -> u32 {
    (imm & 0xfff) << 20 | rs1 << 15 | f3 << 12 | rd << 7 | op
}

fn enc_s(imm: u32, rs2: u32, rs1: u32, f3: u32, op: u32) -> u32 {
    ((imm >> 5) & 0x7f) << 25 | rs2 << 20 | rs1 << 15 | f3 << 12 | (imm & 31) << 7 | op
}

fn enc_r(f7: u32, rs2: u32, rs1: u32, f3: u32, rd: u32, op: u32) -> u32 {
    f7 << 25 | rs2 << 20 | rs1 << 15 | f3 << 12 | rd << 7 | op
}

fn enc_b(imm: u32, rs2: u32, rs1: u32, f3: u32) -> u32 {
    ((imm >> 12) & 1) << 31
        | ((imm >> 5) & 0x3f) << 25
        | rs2 << 20
        | rs1 << 15
        | f3 << 12
        | ((imm >> 1) & 0xf) << 8
        | ((imm >> 11) & 1) << 7
        | 0x63
}

fn enc_j(imm: u32, rd: u32) -> u32 {
    ((imm >> 20) & 1) << 31
        | ((imm >> 1) & 0x3ff) << 21
        | ((imm >> 11) & 1) << 20
        | ((imm >> 12) & 0xff) << 12
        | rd << 7
        | 0x6f
}

/// Sign-extends the low `bits` bits of `v`.
fn sext(v: u32, bits: u32) -> u32 {
    let shift = 32 - bits;
    (((v << shift) as i32) >> shift) as u32
}

/// Expands a compressed instruction to its 32-bit form; 0 if it is not valid.
#[allow(clippy::too_many_lines)]
fn expand(c: u16) -> u32 {
    let c = u32::from(c);
    let bit = |n: u32| (c >> n) & 1;
    let bits = |hi: u32, lo: u32| (c >> lo) & ((1 << (hi - lo + 1)) - 1);
    let rd = bits(11, 7);
    let rs2 = bits(6, 2);
    let rdp = bits(4, 2) + 8;
    let rs1p = bits(9, 7) + 8;
    let imm6 = sext(bit(12) << 5 | bits(6, 2), 6);
    let shamt = bit(12) << 5 | bits(6, 2);
    // Offsets of the memory forms.
    let off_w = bits(12, 10) << 3 | bit(6) << 2 | bit(5) << 6;
    let off_d = bits(12, 10) << 3 | bits(6, 5) << 6;
    match (c & 3, bits(15, 13)) {
        (0, 0) => {
            let imm = bits(12, 11) << 4 | bits(10, 7) << 6 | bit(6) << 2 | bit(5) << 3;
            if imm == 0 {
                0
            } else {
                enc_i(imm, 2, 0, rdp, 0x13)
            }
        }
        (0, 1) => enc_i(off_d, rs1p, 3, rdp, 0x07),
        (0, 2) => enc_i(off_w, rs1p, 2, rdp, 0x03),
        (0, 3) => enc_i(off_d, rs1p, 3, rdp, 0x03),
        (0, 5) => enc_s(off_d, rdp, rs1p, 3, 0x27),
        (0, 6) => enc_s(off_w, rdp, rs1p, 2, 0x23),
        (0, 7) => enc_s(off_d, rdp, rs1p, 3, 0x23),
        (1, 0) => enc_i(imm6, rd, 0, rd, 0x13),
        (1, 1) => {
            if rd == 0 {
                0
            } else {
                enc_i(imm6, rd, 0, rd, 0x1b)
            }
        }
        (1, 2) => enc_i(imm6, 0, 0, rd, 0x13),
        (1, 3) => {
            if rd == 2 {
                let imm = sext(
                    bit(12) << 9 | bit(6) << 4 | bit(5) << 6 | bits(4, 3) << 7 | bit(2) << 5,
                    10,
                );
                if imm == 0 {
                    0
                } else {
                    enc_i(imm, 2, 0, 2, 0x13)
                }
            } else if imm6 == 0 {
                0
            } else {
                (imm6 << 12) | rd << 7 | 0x37
            }
        }
        (1, 4) => match bits(11, 10) {
            0 => enc_i(shamt, rs1p, 5, rs1p, 0x13),
            1 => enc_i(0x400 | shamt, rs1p, 5, rs1p, 0x13),
            2 => enc_i(imm6, rs1p, 7, rs1p, 0x13),
            _ => match (bit(12), bits(6, 5)) {
                (0, 0) => enc_r(0x20, rdp, rs1p, 0, rs1p, 0x33),
                (0, 1) => enc_r(0, rdp, rs1p, 4, rs1p, 0x33),
                (0, 2) => enc_r(0, rdp, rs1p, 6, rs1p, 0x33),
                (0, 3) => enc_r(0, rdp, rs1p, 7, rs1p, 0x33),
                (1, 0) => enc_r(0x20, rdp, rs1p, 0, rs1p, 0x3b),
                (1, 1) => enc_r(0, rdp, rs1p, 0, rs1p, 0x3b),
                _ => 0,
            },
        },
        (1, 5) => {
            let imm = sext(
                bit(12) << 11
                    | bit(11) << 4
                    | bits(10, 9) << 8
                    | bit(8) << 10
                    | bit(7) << 6
                    | bit(6) << 7
                    | bits(5, 3) << 1
                    | bit(2) << 5,
                12,
            );
            enc_j(imm, 0)
        }
        (1, f3 @ (6 | 7)) => {
            let imm = sext(
                bit(12) << 8 | bits(11, 10) << 3 | bits(6, 5) << 6 | bits(4, 3) << 1 | bit(2) << 5,
                9,
            );
            enc_b(imm, 0, rs1p, f3 - 6)
        }
        (2, 0) => enc_i(shamt, rd, 1, rd, 0x13),
        (2, 1) => enc_i(
            bit(12) << 5 | bits(6, 5) << 3 | bits(4, 2) << 6,
            2,
            3,
            rd,
            0x07,
        ),
        (2, 2) => {
            if rd == 0 {
                0
            } else {
                enc_i(
                    bit(12) << 5 | bits(6, 4) << 2 | bits(3, 2) << 6,
                    2,
                    2,
                    rd,
                    0x03,
                )
            }
        }
        (2, 3) => {
            if rd == 0 {
                0
            } else {
                enc_i(
                    bit(12) << 5 | bits(6, 5) << 3 | bits(4, 2) << 6,
                    2,
                    3,
                    rd,
                    0x03,
                )
            }
        }
        (2, 4) => match (bit(12), rd, rs2) {
            (0, 0, 0) => 0,
            (0, _, 0) => enc_i(0, rd, 0, 0, 0x67),
            (0, _, _) => enc_r(0, rs2, 0, 0, rd, 0x33),
            (_, 0, 0) => 0x0010_0073,
            (_, _, 0) => enc_i(0, rd, 0, 1, 0x67),
            _ => enc_r(0, rs2, rd, 0, rd, 0x33),
        },
        (2, 5) => enc_s(bits(12, 10) << 3 | bits(9, 7) << 6, rs2, 2, 3, 0x27),
        (2, 6) => enc_s(bits(12, 9) << 2 | bits(8, 7) << 6, rs2, 2, 2, 0x23),
        (2, 7) => enc_s(bits(12, 10) << 3 | bits(9, 7) << 6, rs2, 2, 3, 0x23),
        _ => 0,
    }
}

/// Kinds of decoded instruction. Zero is "not decoded yet".
mod k {
    pub const SLOW: u8 = 1;
    pub const NOP: u8 = 2;
    pub const LUI: u8 = 3;
    pub const AUIPC: u8 = 4;
    pub const JAL: u8 = 5;
    pub const JALR: u8 = 6;
    pub const BEQ: u8 = 7;
    pub const BNE: u8 = 8;
    pub const BLT: u8 = 9;
    pub const BGE: u8 = 10;
    pub const BLTU: u8 = 11;
    pub const BGEU: u8 = 12;
    pub const LB: u8 = 13;
    pub const LH: u8 = 14;
    pub const LW: u8 = 15;
    pub const LD: u8 = 16;
    pub const LBU: u8 = 17;
    pub const LHU: u8 = 18;
    pub const LWU: u8 = 19;
    pub const FLD: u8 = 20;
    pub const SB: u8 = 21;
    pub const SH: u8 = 22;
    pub const SW: u8 = 23;
    pub const SD: u8 = 24;
    pub const FSD: u8 = 25;
    pub const ADDI: u8 = 26;
    pub const SLTI: u8 = 27;
    pub const SLTIU: u8 = 28;
    pub const XORI: u8 = 29;
    pub const ORI: u8 = 30;
    pub const ANDI: u8 = 31;
    pub const SLLI: u8 = 32;
    pub const SRLI: u8 = 33;
    pub const SRAI: u8 = 34;
    pub const ADDIW: u8 = 35;
    pub const SLLIW: u8 = 36;
    pub const SRLIW: u8 = 37;
    pub const SRAIW: u8 = 38;
    pub const ADD: u8 = 39;
    pub const SUB: u8 = 40;
    pub const SLL: u8 = 41;
    pub const SLT: u8 = 42;
    pub const SLTU: u8 = 43;
    pub const XOR: u8 = 44;
    pub const SRL: u8 = 45;
    pub const SRA: u8 = 46;
    pub const OR: u8 = 47;
    pub const AND: u8 = 48;
    pub const MUL: u8 = 49;
    pub const ADDW: u8 = 50;
    pub const SUBW: u8 = 51;
    pub const SLLW: u8 = 52;
    pub const SRLW: u8 = 53;
    pub const SRAW: u8 = 54;
    pub const MULW: u8 = 55;
}

/// Decodes the instruction at `off` in the page `d` into a cache slot: the
/// immediate in the low half, then the kind, `rd` (with bit 7 set for a
/// 4-byte instruction), `rs1` and `rs2`, a byte each.
fn decode(d: &[u8; 4096], off: usize) -> u64 {
    let lo = u16::from_le_bytes([d[off], d[off + 1]]);
    let (insn, long) = if lo & 3 != 3 {
        (expand(lo), false)
    } else if off + 4 <= d.len() {
        (
            u32::from_le_bytes([d[off], d[off + 1], d[off + 2], d[off + 3]]),
            true,
        )
    } else {
        // Continues on the next page.
        (0, true)
    };
    let rd = (insn >> 7) & 31;
    let rs1 = (insn >> 15) & 31;
    let rs2 = (insn >> 20) & 31;
    let f3 = (insn >> 12) & 7;
    let f7 = insn >> 25;
    let imm_i = insn as i32 >> 20;
    let imm_s = ((insn as i32 >> 25) << 5) | ((insn >> 7) & 31) as i32;
    let upper = (insn & 0xffff_f000) as i32;
    let shamt = ((insn >> 20) & 63) as i32;
    // Writes to x0 are dropped, so such an instruction does nothing.
    let pure = |kind: u8, imm: i32| if rd == 0 { (k::NOP, 0) } else { (kind, imm) };
    let (kind, imm) = match insn & 0x7f {
        0x37 => pure(k::LUI, upper),
        0x17 => pure(k::AUIPC, upper),
        0x6f => (
            k::JAL,
            ((insn as i32 >> 31) << 20)
                | (((insn >> 12) & 0xff) << 12) as i32
                | (((insn >> 20) & 1) << 11) as i32
                | (((insn >> 21) & 0x3ff) << 1) as i32,
        ),
        0x67 if f3 == 0 => (k::JALR, imm_i),
        0x63 => {
            let imm = ((insn as i32 >> 31) << 12)
                | (((insn >> 7) & 1) << 11) as i32
                | (((insn >> 25) & 0x3f) << 5) as i32
                | (((insn >> 8) & 0xf) << 1) as i32;
            match f3 {
                0 => (k::BEQ, imm),
                1 => (k::BNE, imm),
                4 => (k::BLT, imm),
                5 => (k::BGE, imm),
                6 => (k::BLTU, imm),
                7 => (k::BGEU, imm),
                _ => (k::SLOW, 0),
            }
        }
        0x03 if rd != 0 && f3 != 7 => (k::LB + f3 as u8, imm_i),
        0x07 if f3 == 3 => (k::FLD, imm_i),
        0x23 if f3 < 4 => (k::SB + f3 as u8, imm_s),
        0x27 if f3 == 3 => (k::FSD, imm_s),
        0x13 => match f3 {
            0 => pure(k::ADDI, imm_i),
            2 => pure(k::SLTI, imm_i),
            3 => pure(k::SLTIU, imm_i),
            4 => pure(k::XORI, imm_i),
            6 => pure(k::ORI, imm_i),
            7 => pure(k::ANDI, imm_i),
            1 if f7 >> 1 == 0 => pure(k::SLLI, shamt),
            5 if f7 >> 1 == 0 => pure(k::SRLI, shamt),
            5 if f7 >> 1 == 0x10 => pure(k::SRAI, shamt),
            _ => (k::SLOW, 0),
        },
        0x1b => match (f3, f7) {
            (0, _) => pure(k::ADDIW, imm_i),
            (1, 0) => pure(k::SLLIW, shamt & 31),
            (5, 0) => pure(k::SRLIW, shamt & 31),
            (5, 0x20) => pure(k::SRAIW, shamt & 31),
            _ => (k::SLOW, 0),
        },
        0x33 => match (f7, f3) {
            (0, 0) => pure(k::ADD, 0),
            (0x20, 0) => pure(k::SUB, 0),
            (0, 1) => pure(k::SLL, 0),
            (0, 2) => pure(k::SLT, 0),
            (0, 3) => pure(k::SLTU, 0),
            (0, 4) => pure(k::XOR, 0),
            (0, 5) => pure(k::SRL, 0),
            (0x20, 5) => pure(k::SRA, 0),
            (0, 6) => pure(k::OR, 0),
            (0, 7) => pure(k::AND, 0),
            (1, 0) => pure(k::MUL, 0),
            _ => (k::SLOW, 0),
        },
        0x3b => match (f7, f3) {
            (0, 0) => pure(k::ADDW, 0),
            (0x20, 0) => pure(k::SUBW, 0),
            (0, 1) => pure(k::SLLW, 0),
            (0, 5) => pure(k::SRLW, 0),
            (0x20, 5) => pure(k::SRAW, 0),
            (1, 0) => pure(k::MULW, 0),
            _ => (k::SLOW, 0),
        },
        _ => (k::SLOW, 0),
    };
    u64::from(imm as u32)
        | u64::from(kind) << 32
        | u64::from(rd | u32::from(long) << 7) << 40
        | u64::from(rs1) << 48
        | u64::from(rs2) << 56
}

#[cfg(test)]
mod tests {
    use super::{Cpu, Trap, expand};
    use crate::mem::{AddressSpace, PageBudget};

    #[test]
    fn a_store_from_the_page_before_is_seen_by_the_page_that_runs() {
        const Q: u64 = 0x11000;
        let mut mem = AddressSpace::new(PageBudget::new(16, 16));
        mem.map(Q - 0x1000, 0x2000).expect("map");
        // addi a0,a0,1; sd t1,-4(t0); jal x0,-8
        for (i, insn) in [0x0015_0513u32, 0xfe62_be23, 0xff9f_f06f]
            .into_iter()
            .enumerate()
        {
            mem.write(Q + 4 * i as u64, insn.to_le_bytes())
                .expect("write");
        }
        let mut cpu = Cpu::new();
        cpu.pc = Q;
        cpu.x[5] = Q;
        // The upper half, which lands on the first instruction: ecall.
        cpu.x[6] = 0x0000_0073_0000_0013;
        let (n, trap) = cpu.run(&mut mem, 100);
        assert!(matches!(trap, Trap::Ecall), "{trap:?}");
        // The three, and the new one: the old one is not run again.
        assert_eq!((n, cpu.x[10], cpu.pc), (4, 1, Q));
    }

    #[test]
    fn a_single_is_classified_as_a_single() {
        let mut mem = AddressSpace::new(PageBudget::new(16, 16));
        mem.map(0x10000, 0x1000).expect("map");
        // fclass.s a0,fa0; ecall
        mem.write(0x10000, 0xe005_1553u32.to_le_bytes())
            .expect("write");
        mem.write(0x10004, 0x0000_0073u32.to_le_bytes())
            .expect("write");
        let cases: &[(u32, u64)] = &[
            (0xff80_0000, 1 << 0), // -inf
            (0xbf80_0000, 1 << 1), // -1
            (0x8000_0001, 1 << 2), // the smallest below 0
            (0x8000_0000, 1 << 3), // -0
            (0x0000_0000, 1 << 4), // 0
            (0x0000_0001, 1 << 5), // the smallest above 0
            (0x007f_ffff, 1 << 5), // the greatest that is not normal
            (0x0080_0000, 1 << 6), // the smallest that is
            (0x7f80_0000, 1 << 7), // inf
            (0x7f80_0001, 1 << 8), // a signalling NaN
            (0x7fc0_0000, 1 << 9), // a quiet NaN
        ];
        for &(bits, want) in cases {
            let mut cpu = Cpu::new();
            cpu.pc = 0x10000;
            cpu.f[10] = 0xffff_ffff_0000_0000 | u64::from(bits);
            let (_, trap) = cpu.run(&mut mem, 10);
            assert!(matches!(trap, Trap::Ecall), "{trap:?}");
            assert_eq!(cpu.x[10], want, "{bits:#010x}");
        }
    }

    // Pairs of (compressed, expanded) taken from an assembler's output.
    #[test]
    fn expands_compressed_forms() {
        let cases: &[(u16, u32)] = &[
            (0x1141, 0xff01_0113), // c.addi sp,-16      addi sp,sp,-16
            (0xe406, 0x0011_3423), // c.sdsp ra,8(sp)    sd ra,8(sp)
            (0x60a2, 0x0081_3083), // c.ldsp ra,8(sp)    ld ra,8(sp)
            (0x8082, 0x0000_8067), // c.jr ra            ret
            (0x4501, 0x0000_0513), // c.li a0,0          li a0,0
            (0x85aa, 0x00a0_05b3), // c.mv a1,a0         add a1,zero,a0
            (0x9002, 0x0010_0073), // c.ebreak           ebreak
            (0x0001, 0x0000_0013), // c.nop              nop
            (0x6105, 0x0201_0113), // c.addi16sp sp,32   addi sp,sp,32
            (0x0808, 0x0101_0513), // c.addi4spn a0,16   addi a0,sp,16
        ];
        for &(c, want) in cases {
            assert_eq!(expand(c), want, "{c:#06x}");
        }
    }
}
