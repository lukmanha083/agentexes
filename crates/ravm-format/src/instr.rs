//! The instructions of format version 1 (contract 04 §1–§2): opcodes, operand
//! layouts, stack effects, and the encoding of one instruction.
//!
//! What a whole function body must satisfy is in [`crate::validate`].

use alloc::vec::Vec;

use crate::wire::{self, ReadError, Reader};

/// Greatest `n` of `MAKE_TUPLE`, and greatest number of `SWITCH` entries.
pub const MAX_TUPLE_COUNT: u32 = 65_535;
/// Greatest number of pairs of `MAKE_MAP`.
pub const MAX_MAP_PAIRS: u32 = 32_767;
/// Greatest argument count of a closure call or host call, and greatest
/// number of terms `MAKE_CLOSURE` captures.
pub const MAX_ARGS: u32 = 255;

/// Why a function body was rejected (contract 04 §3.5). These refine the
/// module error `bad_code`; they are for tools and tests.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum CodeError {
    /// An unassigned opcode.
    #[error("unknown_opcode")]
    UnknownOpcode,
    /// The code ends inside an instruction.
    #[error("truncated_instruction")]
    TruncatedInstruction,
    /// A non-minimal `uleb` operand.
    #[error("non_canonical")]
    NonCanonical,
    /// A `uleb` operand beyond its width.
    #[error("out_of_range")]
    OutOfRange,
    /// A table index not less than its table's count.
    #[error("bad_index")]
    BadIndex,
    /// A slot outside the frame.
    #[error("bad_slot")]
    BadSlot,
    /// A count above the limit of its instruction, or a `SWITCH` without
    /// entries.
    #[error("bad_count")]
    BadCount,
    /// A class operand other than 0, 1 or 2.
    #[error("bad_class")]
    BadClass,
    /// A label that is not the offset of an instruction.
    #[error("bad_label")]
    BadLabel,
    /// `SWITCH` entries not strictly ascending.
    #[error("switch_not_sorted")]
    SwitchNotSorted,
    /// `MAKE_CLOSURE` capturing more than 255 terms or more than the
    /// function has parameters.
    #[error("bad_closure_capture")]
    BadClosureCapture,
    /// An instruction pops more than the stack holds.
    #[error("stack_underflow")]
    StackUnderflow,
    /// A height above the function's `max_stack`.
    #[error("stack_overflow")]
    StackOverflow,
    /// An instruction reached with two different heights.
    #[error("height_mismatch")]
    HeightMismatch,
    /// `RETURN` at a height other than 1.
    #[error("bad_return_height")]
    BadReturnHeight,
    /// A tail call with anything on the stack besides what it pops.
    #[error("bad_tail_call_height")]
    BadTailCallHeight,
    /// Control can run past the last instruction.
    #[error("falls_off_end")]
    FallsOffEnd,
    /// An instruction that cannot be reached.
    #[error("unreachable")]
    Unreachable,
    /// A tail call inside a handler's range.
    #[error("tail_call_in_handler")]
    TailCallInHandler,
    /// A handler bound that is not the offset of an instruction.
    #[error("handler_misaligned")]
    HandlerMisaligned,
}

impl From<ReadError> for CodeError {
    fn from(error: ReadError) -> Self {
        match error {
            ReadError::Truncated => Self::TruncatedInstruction,
            ReadError::NonCanonical => Self::NonCanonical,
            ReadError::OutOfRange => Self::OutOfRange,
        }
    }
}

/// The operands an opcode takes (contract 04 §1.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    /// No operand.
    None,
    /// A frame slot.
    Slot,
    /// An index into the Atoms table.
    Atom,
    /// An index into the Constants table.
    Const,
    /// An index into the Functions table.
    Func,
    /// An index into the Imports table.
    Import,
    /// A count.
    Count,
    /// A label.
    Label,
    /// An integer.
    Int,
    /// An exception class.
    Class,
    /// A count, then a label.
    CountLabel,
    /// A function index, then a count.
    FuncCount,
    /// A host call index, then a count.
    HostCount,
    /// Entries of (atom index, label), then a default label.
    SwitchAtom,
    /// Entries of (integer, label), then a default label.
    SwitchInt,
}

/// Where control goes after an instruction (contract 04 §3.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flow {
    /// The next instruction.
    Next,
    /// Its label only.
    Jump,
    /// The next instruction or its label.
    Branch,
    /// One of its labels.
    Switch,
    /// Nowhere in this function: return, tail call or raise.
    Stop,
}

macro_rules! opcodes {
    ($( $byte:literal $variant:ident $name:literal $layout:ident $pops:literal $pushes:literal $flow:ident; )*) => {
        /// An opcode of format version 1.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
        #[repr(u8)]
        pub enum Opcode {
            $( #[doc = concat!("`", $name, "`")] $variant = $byte, )*
        }

        impl Opcode {
            /// Every opcode, in ascending byte order.
            pub const ALL: &'static [Opcode] = &[ $( Opcode::$variant, )* ];

            /// The opcode a byte stands for, if the byte is assigned.
            #[must_use]
            pub fn from_byte(byte: u8) -> Option<Self> {
                match byte {
                    $( $byte => Some(Self::$variant), )*
                    _ => None,
                }
            }

            /// The name used in the contract and in assembly text.
            #[must_use]
            pub fn name(self) -> &'static str {
                match self { $( Self::$variant => $name, )* }
            }

            /// The operands that follow the opcode byte.
            #[must_use]
            pub fn layout(self) -> Layout {
                match self { $( Self::$variant => Layout::$layout, )* }
            }

            /// Where control goes afterwards.
            #[must_use]
            pub fn flow(self) -> Flow {
                match self { $( Self::$variant => Flow::$flow, )* }
            }

            /// Terms popped and pushed, not counting the part that depends
            /// on an operand (see [`Instr::effect`]). For a branch, the
            /// pushes are those of the path to the next instruction.
            fn fixed_effect(self) -> (u32, u32) {
                match self { $( Self::$variant => ($pops, $pushes), )* }
            }
        }
    };
}

opcodes! {
    // Stack and locals
    0x01 Nil "NIL" None 0 1 Next;
    0x02 Int "INT" Int 0 1 Next;
    0x03 Atom "ATOM" Atom 0 1 Next;
    0x04 Const "CONST" Const 0 1 Next;
    0x05 Dup "DUP" None 1 2 Next;
    0x06 Pop "POP" None 1 0 Next;
    0x07 Swap "SWAP" None 2 2 Next;
    0x08 LoadLocal "LOAD_LOCAL" Slot 0 1 Next;
    0x09 StoreLocal "STORE_LOCAL" Slot 1 0 Next;
    // Arithmetic
    0x10 Add "ADD" None 2 1 Next;
    0x11 Sub "SUB" None 2 1 Next;
    0x12 Mul "MUL" None 2 1 Next;
    0x13 Div "DIV" None 2 1 Next;
    0x14 Rem "REM" None 2 1 Next;
    0x15 Neg "NEG" None 1 1 Next;
    0x16 IntToFloat "INT_TO_FLOAT" None 1 1 Next;
    0x17 FloatToInt "FLOAT_TO_INT" None 1 1 Next;
    0x18 Band "BAND" None 2 1 Next;
    0x19 Bor "BOR" None 2 1 Next;
    0x1A Bxor "BXOR" None 2 1 Next;
    0x1B Bnot "BNOT" None 1 1 Next;
    0x1C Bsl "BSL" None 2 1 Next;
    0x1D Bsr "BSR" None 2 1 Next;
    // Comparison
    0x20 Eq "EQ" None 2 1 Next;
    0x21 Ne "NE" None 2 1 Next;
    0x22 Lt "LT" None 2 1 Next;
    0x23 Le "LE" None 2 1 Next;
    0x24 Gt "GT" None 2 1 Next;
    0x25 Ge "GE" None 2 1 Next;
    0x26 Not "NOT" None 1 1 Next;
    // Construction
    0x30 MakeTuple "MAKE_TUPLE" Count 0 1 Next;
    0x31 Cons "CONS" None 2 1 Next;
    0x32 MakeMap "MAKE_MAP" Count 0 1 Next;
    0x33 MapPut "MAP_PUT" None 3 1 Next;
    0x34 MapRemove "MAP_REMOVE" None 2 1 Next;
    0x35 SetElement "SET_ELEMENT" Count 2 1 Next;
    0x36 BinaryConcat "BINARY_CONCAT" None 2 1 Next;
    0x37 BinaryFromList "BINARY_FROM_LIST" None 1 1 Next;
    0x38 MakeClosure "MAKE_CLOSURE" FuncCount 0 1 Next;
    0x39 AtomToBinary "ATOM_TO_BINARY" None 1 1 Next;
    0x3A MapFromList "MAP_FROM_LIST" None 1 1 Next;
    // Access
    0x40 Size "SIZE" None 1 1 Next;
    0x41 Length "LENGTH" None 1 1 Next;
    0x42 GetElement "GET_ELEMENT" Count 1 1 Next;
    0x43 Element "ELEMENT" None 2 1 Next;
    0x44 Head "HEAD" None 1 1 Next;
    0x45 Tail "TAIL" None 1 1 Next;
    0x46 MapGet "MAP_GET" Label 2 1 Branch;
    0x47 MapToList "MAP_TO_LIST" None 1 1 Next;
    0x48 BinarySlice "BINARY_SLICE" None 3 1 Next;
    0x49 BinaryAt "BINARY_AT" None 2 1 Next;
    // Type tests and switches
    0x50 IsInt "IS_INT" Label 1 0 Branch;
    0x51 IsFloat "IS_FLOAT" Label 1 0 Branch;
    0x52 IsAtom "IS_ATOM" Label 1 0 Branch;
    0x53 IsNil "IS_NIL" Label 1 0 Branch;
    0x54 IsList "IS_LIST" Label 1 0 Branch;
    0x55 IsTuple "IS_TUPLE" Label 1 0 Branch;
    0x56 TestArity "TEST_ARITY" CountLabel 1 0 Branch;
    0x57 IsMap "IS_MAP" Label 1 0 Branch;
    0x58 IsBinary "IS_BINARY" Label 1 0 Branch;
    0x59 IsPid "IS_PID" Label 1 0 Branch;
    0x5A IsRef "IS_REF" Label 1 0 Branch;
    0x5B IsClosure "IS_CLOSURE" Label 1 0 Branch;
    0x5C IsCap "IS_CAP" Label 1 0 Branch;
    0x5D SwitchAtom "SWITCH_ATOM" SwitchAtom 1 0 Switch;
    0x5E SwitchInt "SWITCH_INT" SwitchInt 1 0 Switch;
    // Control flow
    0x60 Jump "JUMP" Label 0 0 Jump;
    0x61 JumpIfTrue "JUMP_IF_TRUE" Label 1 0 Branch;
    0x62 JumpIfFalse "JUMP_IF_FALSE" Label 1 0 Branch;
    0x63 Call "CALL" Func 0 1 Next;
    0x64 TailCall "TAIL_CALL" Func 0 0 Stop;
    0x65 CallExt "CALL_EXT" Import 0 1 Next;
    0x66 TailCallExt "TAIL_CALL_EXT" Import 0 0 Stop;
    0x67 CallClosure "CALL_CLOSURE" Count 1 1 Next;
    0x68 TailCallClosure "TAIL_CALL_CLOSURE" Count 1 0 Stop;
    0x69 Return "RETURN" None 1 0 Stop;
    0x6A Raise "RAISE" Class 1 0 Stop;
    0x6B Reraise "RERAISE" None 2 0 Stop;
    // Actors
    0x70 SelfPid "SELF" None 0 1 Next;
    0x71 MakeRef "MAKE_REF" None 0 1 Next;
    0x72 Spawn "SPAWN" None 4 1 Next;
    0x73 SpawnLink "SPAWN_LINK" None 4 1 Next;
    0x74 SpawnMonitor "SPAWN_MONITOR" None 4 1 Next;
    0x75 Send "SEND" None 2 0 Next;
    0x76 Receive "RECEIVE" Label 1 1 Branch;
    0x77 ReceiveRef "RECEIVE_REF" Label 2 1 Branch;
    0x78 Link "LINK" None 1 0 Next;
    0x79 Unlink "UNLINK" None 1 0 Next;
    0x7A Monitor "MONITOR" None 1 1 Next;
    0x7B Demonitor "DEMONITOR" None 1 0 Next;
    0x7C SetTrapExit "SET_TRAP_EXIT" None 1 0 Next;
    0x7D ExitSignal "EXIT_SIGNAL" None 2 0 Next;
    0x7E Register "REGISTER" None 2 0 Next;
    0x7F Unregister "UNREGISTER" None 1 0 Next;
    0x80 Whereis "WHEREIS" None 1 1 Next;
    0x81 Yield "YIELD" None 0 0 Next;
    0x82 HostCall "HOST_CALL" HostCount 0 1 Next;
    0x83 Rebind "REBIND" None 1 1 Next;
}

impl Opcode {
    /// The opcode byte.
    #[must_use]
    pub fn byte(self) -> u8 {
        self as u8
    }

    /// The opcode with the given contract name.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|opcode| opcode.name() == name)
    }

    /// Whether this is `TAIL_CALL`, `TAIL_CALL_EXT` or `TAIL_CALL_CLOSURE`.
    #[must_use]
    pub fn is_tail_call(self) -> bool {
        matches!(
            self,
            Self::TailCall | Self::TailCallExt | Self::TailCallClosure
        )
    }
}

/// The operand values of one instruction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Args {
    /// No operand.
    None,
    /// One `uleb` operand: a slot, an index, a count or a label.
    One(u32),
    /// Two `uleb` operands, in encoding order.
    Two(u32, u32),
    /// An integer.
    Int(i64),
    /// An exception class: 0, 1 or 2.
    Class(u8),
    /// `SWITCH_ATOM`: (atom index, label) entries and the default label.
    SwitchAtom(Vec<(u32, u32)>, u32),
    /// `SWITCH_INT`: (integer, label) entries and the default label.
    SwitchInt(Vec<(i64, u32)>, u32),
}

/// One instruction: an opcode with operands of the shape its layout needs
/// and within the limits that depend on the instruction alone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Instr {
    opcode: Opcode,
    args: Args,
}

fn strictly_ascending<K: Ord + Copy>(cases: &[(K, u32)]) -> bool {
    cases
        .windows(2)
        .all(|pair| matches!(pair, [a, b] if a.0 < b.0))
}

impl Instr {
    /// Builds an instruction. Fails with the error the validator would give
    /// if the operands do not have the shape of the opcode's layout
    /// (`bad_count`) or break a limit that needs no table to check.
    pub fn new(opcode: Opcode, args: Args) -> Result<Self, CodeError> {
        let limit = |value: u32, max: u32, error: CodeError| {
            if value <= max { Ok(()) } else { Err(error) }
        };
        match (opcode.layout(), &args) {
            (Layout::None, Args::None)
            | (
                Layout::Slot
                | Layout::Atom
                | Layout::Const
                | Layout::Func
                | Layout::Import
                | Layout::Label,
                Args::One(_),
            )
            | (Layout::CountLabel, Args::Two(..))
            | (Layout::Int, Args::Int(_)) => {}
            (Layout::Count, Args::One(count)) => match opcode {
                Opcode::MakeTuple => limit(*count, MAX_TUPLE_COUNT, CodeError::BadCount)?,
                Opcode::MakeMap => limit(*count, MAX_MAP_PAIRS, CodeError::BadCount)?,
                Opcode::CallClosure | Opcode::TailCallClosure => {
                    limit(*count, MAX_ARGS, CodeError::BadCount)?;
                }
                _ => {}
            },
            (Layout::FuncCount, Args::Two(_, captured)) => {
                limit(*captured, MAX_ARGS, CodeError::BadClosureCapture)?;
            }
            (Layout::HostCount, Args::Two(_, count)) => {
                limit(*count, MAX_ARGS, CodeError::BadCount)?;
            }
            (Layout::Class, Args::Class(class)) => {
                limit(u32::from(*class), 2, CodeError::BadClass)?;
            }
            (Layout::SwitchAtom, Args::SwitchAtom(cases, _)) => check_switch(cases)?,
            (Layout::SwitchInt, Args::SwitchInt(cases, _)) => check_switch(cases)?,
            _ => return Err(CodeError::BadCount),
        }
        Ok(Self { opcode, args })
    }

    /// The opcode.
    #[must_use]
    pub fn opcode(&self) -> Opcode {
        self.opcode
    }

    /// The operands.
    #[must_use]
    pub fn args(&self) -> &Args {
        &self.args
    }

    /// Reads one instruction.
    pub fn decode(reader: &mut Reader<'_>) -> Result<Self, CodeError> {
        let opcode = Opcode::from_byte(reader.u8()?).ok_or(CodeError::UnknownOpcode)?;
        let args = match opcode.layout() {
            Layout::None => Args::None,
            Layout::Slot
            | Layout::Atom
            | Layout::Const
            | Layout::Func
            | Layout::Import
            | Layout::Count
            | Layout::Label => Args::One(reader.uleb32()?),
            Layout::CountLabel | Layout::FuncCount | Layout::HostCount => {
                let first = reader.uleb32()?;
                Args::Two(first, reader.uleb32()?)
            }
            Layout::Int => Args::Int(wire::unzigzag(reader.uleb64()?)),
            Layout::Class => Args::Class(reader.u8()?),
            Layout::SwitchAtom => {
                let count = switch_count(reader)?;
                let mut cases = Vec::with_capacity(count);
                for _ in 0..count {
                    let atom = reader.uleb32()?;
                    cases.push((atom, reader.uleb32()?));
                }
                Args::SwitchAtom(cases, reader.uleb32()?)
            }
            Layout::SwitchInt => {
                let count = switch_count(reader)?;
                let mut cases = Vec::with_capacity(count);
                for _ in 0..count {
                    let value = wire::unzigzag(reader.uleb64()?);
                    cases.push((value, reader.uleb32()?));
                }
                Args::SwitchInt(cases, reader.uleb32()?)
            }
        };
        Self::new(opcode, args)
    }

    /// Appends the encoding of this instruction.
    pub fn encode(&self, out: &mut Vec<u8>) {
        out.push(self.opcode.byte());
        match &self.args {
            Args::None => {}
            Args::One(a) => wire::write_uleb(out, u64::from(*a)),
            Args::Two(a, b) => {
                wire::write_uleb(out, u64::from(*a));
                wire::write_uleb(out, u64::from(*b));
            }
            Args::Int(n) => wire::write_uleb(out, wire::zigzag(*n)),
            Args::Class(class) => out.push(*class),
            Args::SwitchAtom(cases, default) => {
                wire::write_uleb(out, cases.len() as u64);
                for (atom, label) in cases {
                    wire::write_uleb(out, u64::from(*atom));
                    wire::write_uleb(out, u64::from(*label));
                }
                wire::write_uleb(out, u64::from(*default));
            }
            Args::SwitchInt(cases, default) => {
                wire::write_uleb(out, cases.len() as u64);
                for (value, label) in cases {
                    wire::write_uleb(out, wire::zigzag(*value));
                    wire::write_uleb(out, u64::from(*label));
                }
                wire::write_uleb(out, u64::from(*default));
            }
        }
    }

    /// Calls `visit` with every label of this instruction, in encoding order.
    pub fn for_each_label(&self, mut visit: impl FnMut(u32)) {
        match (self.opcode.layout(), &self.args) {
            (Layout::Label, Args::One(label)) | (Layout::CountLabel, Args::Two(_, label)) => {
                visit(*label);
            }
            (_, Args::SwitchAtom(cases, default)) => {
                cases.iter().for_each(|(_, label)| visit(*label));
                visit(*default);
            }
            (_, Args::SwitchInt(cases, default)) => {
                cases.iter().for_each(|(_, label)| visit(*label));
                visit(*default);
            }
            _ => {}
        }
    }

    /// Terms popped and pushed. `arity` is the arity of the function or
    /// import a call names, and is ignored by other instructions. For a
    /// branch, the pushes are those of the path to the next instruction;
    /// the path to the label pushes nothing.
    #[must_use]
    pub fn effect(&self, arity: u32) -> (u64, u64) {
        let (pops, pushes) = self.opcode.fixed_effect();
        let variable = match (self.opcode, &self.args) {
            (Opcode::MakeTuple | Opcode::CallClosure | Opcode::TailCallClosure, Args::One(n)) => {
                u64::from(*n)
            }
            (Opcode::MakeMap, Args::One(pairs)) => 2 * u64::from(*pairs),
            (Opcode::MakeClosure | Opcode::HostCall, Args::Two(_, n)) => u64::from(*n),
            (
                Opcode::Call | Opcode::TailCall | Opcode::CallExt | Opcode::TailCallExt,
                Args::One(_),
            ) => u64::from(arity),
            _ => 0,
        };
        (u64::from(pops) + variable, u64::from(pushes))
    }
}

fn check_switch<K: Ord + Copy>(cases: &[(K, u32)]) -> Result<(), CodeError> {
    if cases.is_empty() || cases.len() as u64 > u64::from(MAX_TUPLE_COUNT) {
        return Err(CodeError::BadCount);
    }
    if !strictly_ascending(cases) {
        return Err(CodeError::SwitchNotSorted);
    }
    Ok(())
}

/// Reads a `SWITCH` entry count and checks it against the bytes that remain
/// before anything is reserved for it: an entry is at least two bytes.
fn switch_count(reader: &mut Reader<'_>) -> Result<usize, CodeError> {
    let count = reader.uleb32()?;
    if count == 0 || count > MAX_TUPLE_COUNT {
        return Err(CodeError::BadCount);
    }
    if 2 * u64::from(count) > reader.remaining() as u64 {
        return Err(CodeError::TruncatedInstruction);
    }
    usize::try_from(count).map_err(|_| CodeError::TruncatedInstruction)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode(bytes: &[u8]) -> Result<Instr, CodeError> {
        Instr::decode(&mut Reader::new(bytes))
    }

    #[test]
    fn there_are_98_opcodes_with_unique_names_and_bytes() {
        assert_eq!(Opcode::ALL.len(), 98);
        for pair in Opcode::ALL.windows(2) {
            assert!(pair[0].byte() < pair[1].byte());
        }
        for opcode in Opcode::ALL {
            assert_eq!(Opcode::from_byte(opcode.byte()), Some(*opcode));
            assert_eq!(Opcode::from_name(opcode.name()), Some(*opcode));
        }
        assert_eq!(Opcode::from_byte(0x00), None);
        assert_eq!(Opcode::from_byte(0x0A), None);
        assert_eq!(Opcode::from_byte(0x84), None);
    }

    #[test]
    fn flow_matches_the_successor_table() {
        use Opcode as O;
        for opcode in Opcode::ALL {
            let expected = match opcode {
                O::Jump => Flow::Jump,
                O::SwitchAtom | O::SwitchInt => Flow::Switch,
                O::Return
                | O::TailCall
                | O::TailCallExt
                | O::TailCallClosure
                | O::Raise
                | O::Reraise => Flow::Stop,
                O::JumpIfTrue | O::JumpIfFalse | O::MapGet | O::Receive | O::ReceiveRef => {
                    Flow::Branch
                }
                other if (0x50..=0x5C).contains(&other.byte()) => Flow::Branch,
                _ => Flow::Next,
            };
            assert_eq!(opcode.flow(), expected, "{}", opcode.name());
        }
    }

    #[test]
    fn instructions_round_trip() {
        let cases: &[&[u8]] = &[
            &[0x01],
            &[0x02, 0x02],
            &[
                0x02, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x01,
            ],
            &[0x08, 0x00],
            &[0x30, 0xFF, 0xFF, 0x03],
            &[0x38, 0x01, 0x02],
            &[0x56, 0x03, 0x10],
            &[0x5D, 0x02, 0x00, 0x05, 0x03, 0x09, 0x0C],
            &[0x5E, 0x02, 0x01, 0x05, 0x02, 0x09, 0x0C],
            &[0x6A, 0x02],
            &[0x82, 0x00, 0xFF, 0x01],
        ];
        for bytes in cases {
            let instr = decode(bytes).expect("valid instruction");
            let mut out = Vec::new();
            instr.encode(&mut out);
            assert_eq!(&out, bytes);
        }
    }

    #[test]
    fn malformed_instructions_are_rejected() {
        use CodeError as E;
        let cases: &[(&[u8], E)] = &[
            (&[0x00], E::UnknownOpcode),
            (&[0x0A], E::UnknownOpcode),
            (&[0x08], E::TruncatedInstruction),
            (&[0x02, 0x82, 0x00], E::NonCanonical),
            (&[0x08, 0xFF, 0xFF, 0xFF, 0xFF, 0x10], E::OutOfRange),
            (&[0x30, 0x80, 0x80, 0x04], E::BadCount),
            (&[0x32, 0x80, 0x80, 0x02], E::BadCount),
            (&[0x67, 0x80, 0x02], E::BadCount),
            (&[0x82, 0x00, 0x80, 0x02], E::BadCount),
            (&[0x38, 0x00, 0x80, 0x02], E::BadClosureCapture),
            (&[0x6A, 0x03], E::BadClass),
            (&[0x5D, 0x00, 0x00], E::BadCount),
            (
                &[0x5D, 0x02, 0x03, 0x00, 0x03, 0x00, 0x00],
                E::SwitchNotSorted,
            ),
            // Integers compare by value: -1 (zigzag 1) before 1 (zigzag 2).
            (
                &[0x5E, 0x02, 0x02, 0x00, 0x01, 0x00, 0x00],
                E::SwitchNotSorted,
            ),
            (&[0x5D, 0x7F, 0x00], E::TruncatedInstruction),
        ];
        for (bytes, error) in cases {
            assert_eq!(decode(bytes), Err(*error), "{bytes:02X?}");
        }
    }

    #[test]
    fn new_rejects_operands_of_the_wrong_shape() {
        assert_eq!(
            Instr::new(Opcode::Nil, Args::One(1)),
            Err(CodeError::BadCount)
        );
        assert_eq!(
            Instr::new(Opcode::Raise, Args::Class(3)),
            Err(CodeError::BadClass)
        );
        assert!(Instr::new(Opcode::Raise, Args::Class(1)).is_ok());
    }

    #[test]
    fn effects_include_the_operand_dependent_part() {
        let effect = |bytes: &[u8], arity| decode(bytes).expect("instruction").effect(arity);
        assert_eq!(effect(&[0x30, 0x03], 0), (3, 1));
        assert_eq!(effect(&[0x32, 0x02], 0), (4, 1));
        assert_eq!(effect(&[0x38, 0x00, 0x02], 0), (2, 1));
        assert_eq!(effect(&[0x63, 0x00], 3), (3, 1));
        assert_eq!(effect(&[0x64, 0x00], 3), (3, 0));
        assert_eq!(effect(&[0x67, 0x02], 0), (3, 1));
        assert_eq!(effect(&[0x68, 0x02], 0), (3, 0));
        assert_eq!(effect(&[0x82, 0x00, 0x02], 0), (2, 1));
        assert_eq!(effect(&[0x10], 9), (2, 1));
        // Two terms for each pair of a map, not two more than the pairs.
        assert_eq!(effect(&[0x32, 0x03], 0), (6, 1));
    }

    #[test]
    fn every_label_of_a_switch_is_visited() {
        let labels = |bytes: &[u8]| {
            let mut seen = Vec::new();
            decode(bytes)
                .expect("instruction")
                .for_each_label(|label| seen.push(label));
            seen
        };
        assert_eq!(
            labels(&[0x5D, 0x02, 0x00, 0x05, 0x03, 0x09, 0x0C]),
            [5, 9, 12]
        );
        assert_eq!(
            labels(&[0x5E, 0x02, 0x01, 0x05, 0x02, 0x09, 0x0C]),
            [5, 9, 12]
        );
    }

    #[test]
    fn a_switch_has_between_one_case_and_the_limit() {
        let cases = |count: u32| (0..count).map(|key| (key, 0)).collect::<Vec<_>>();
        let switch = |count| Instr::new(Opcode::SwitchAtom, Args::SwitchAtom(cases(count), 0));
        assert_eq!(switch(0), Err(CodeError::BadCount));
        assert!(switch(1).is_ok());
        assert!(switch(MAX_TUPLE_COUNT).is_ok());
        assert_eq!(switch(MAX_TUPLE_COUNT + 1), Err(CodeError::BadCount));
        assert_eq!(
            Instr::new(Opcode::SwitchInt, Args::SwitchInt(Vec::new(), 0)),
            Err(CodeError::BadCount)
        );

        // A decoder says that the count is too large before it asks for the
        // bytes of the entries: 65,535 is a count, 65,536 is not.
        assert_eq!(
            decode(&[0x5D, 0xFF, 0xFF, 0x03]),
            Err(CodeError::TruncatedInstruction)
        );
        assert_eq!(decode(&[0x5D, 0x80, 0x80, 0x04]), Err(CodeError::BadCount));
        // Two bytes for each entry are asked for and no more: one entry in
        // two bytes is read, and its key is what is wrong with it. Three
        // entries in two bytes are not read at all.
        assert_eq!(
            decode(&[0x5D, 0x01, 0x80, 0x00]),
            Err(CodeError::NonCanonical)
        );
        assert_eq!(
            decode(&[0x5D, 0x03, 0x80, 0x00]),
            Err(CodeError::TruncatedInstruction)
        );
        let mut most = vec![0x5D, 0xFF, 0xFF, 0x03];
        for key in 0..MAX_TUPLE_COUNT {
            wire::write_uleb(&mut most, u64::from(key));
            most.push(0x00);
        }
        most.push(0x00);
        assert!(decode(&most).is_ok());
    }
}
