//! Code validation (contract 04 §3): phase 2 of module validation.
//!
//! A body that passes can never underflow or overflow its operand stack,
//! touch a slot outside its frame, use an index outside a table, or leave
//! its own code except by a call, a return or a raise.
//!
//! The checks run in a fixed order, each over the whole body in code order:
//! decoding and operands, labels and handler bounds, falling off the end,
//! tail calls under handlers, stack heights, and reachability. The first
//! failure is reported.

use alloc::vec::Vec;

use crate::instr::{Args, CodeError, Flow, Instr, Layout, Opcode};
use crate::module::{Function, ModuleParts};
use crate::wire::Reader;

/// Where and why code validation failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CodeFault {
    /// Index of the function whose body was rejected.
    pub function: u32,
    /// Code offset of the instruction (or handler bound) concerned.
    pub offset: u32,
    /// The rule that failed.
    pub reason: CodeError,
}

/// "No instruction starts here" in the offset table, and "no height yet".
const NONE: u32 = u32::MAX;

type Fault = (u32, CodeError);

/// Validates every function body of `parts`, which must already have passed
/// structural validation.
pub fn validate(parts: &ModuleParts) -> Result<(), CodeFault> {
    for (index, function) in parts.functions.iter().enumerate() {
        validate_function(parts, function).map_err(|(offset, reason)| CodeFault {
            function: u32::try_from(index).unwrap_or(u32::MAX),
            offset,
            reason,
        })?;
    }
    Ok(())
}

struct Body {
    /// Offset and decoded form of each instruction, in code order.
    instrs: Vec<(u32, Instr)>,
    /// For each code offset, the index of the instruction that starts
    /// there, or `NONE`.
    index_at: Vec<u32>,
}

impl Body {
    fn index_of(&self, offset: u32) -> Option<usize> {
        let index = *self.index_at.get(usize::try_from(offset).ok()?)?;
        if index == NONE {
            None
        } else {
            usize::try_from(index).ok()
        }
    }
}

fn table_len(len: usize) -> u32 {
    u32::try_from(len).unwrap_or(u32::MAX)
}

/// Checks the operands of one instruction against the module's tables and
/// returns the arity of the function or import a call names.
fn check_operands(parts: &ModuleParts, slots: u64, instr: &Instr) -> Result<u32, CodeError> {
    let within = |index: u32, len: usize| {
        if index < table_len(len) {
            Ok(())
        } else {
            Err(CodeError::BadIndex)
        }
    };
    let function_arity = |index: u32| {
        usize::try_from(index)
            .ok()
            .and_then(|i| parts.functions.get(i))
            .map(|f| u32::from(f.arity))
            .ok_or(CodeError::BadIndex)
    };
    match (instr.opcode().layout(), instr.args()) {
        (Layout::Slot, Args::One(slot)) => {
            if u64::from(*slot) >= slots {
                return Err(CodeError::BadSlot);
            }
        }
        (Layout::Atom, Args::One(index)) => within(*index, parts.atoms.len())?,
        (Layout::Const, Args::One(index)) => within(*index, parts.constants.len())?,
        (Layout::Func, Args::One(index)) => return function_arity(*index),
        (Layout::Import, Args::One(index)) => {
            return usize::try_from(*index)
                .ok()
                .and_then(|i| parts.imports.get(i))
                .map(|import| u32::from(import.arity))
                .ok_or(CodeError::BadIndex);
        }
        (Layout::FuncCount, Args::Two(index, captured)) => {
            if *captured > function_arity(*index)? {
                return Err(CodeError::BadClosureCapture);
            }
        }
        (Layout::HostCount, Args::Two(index, _)) => within(*index, parts.host_calls.len())?,
        (_, Args::SwitchAtom(cases, _)) => {
            for (atom, _) in cases {
                within(*atom, parts.atoms.len())?;
            }
        }
        _ => {}
    }
    Ok(0)
}

/// Validates one function body against the tables of its module.
pub fn validate_function(parts: &ModuleParts, function: &Function) -> Result<(), (u32, CodeError)> {
    stack_heights(parts, function).map(|_| ())
}

/// Validates one function body, and gives for each of its instructions, in
/// the order of the code, the height of the operand stack under the
/// operands the instruction takes: the height before it, less what it
/// pops. It is what a frame's stack holds while a call it made is running,
/// or while its actor waits in front of a receive (contract 06 §4.2).
pub fn stack_heights(
    parts: &ModuleParts,
    function: &Function,
) -> Result<Vec<u32>, (u32, CodeError)> {
    let code = &function.code;
    let code_length = table_len(code.len());
    let slots = u64::from(function.arity) + u64::from(function.locals);

    // 1. Decoding and operands.
    let mut body = Body {
        instrs: Vec::new(),
        index_at: alloc::vec![NONE; code.len() + 1],
    };
    let mut arities: Vec<u32> = Vec::new();
    let mut reader = Reader::new(code);
    while reader.remaining() > 0 {
        let position = reader.position();
        let offset = table_len(position);
        let instr = Instr::decode(&mut reader).map_err(|error| (offset, error))?;
        arities.push(check_operands(parts, slots, &instr).map_err(|error| (offset, error))?);
        if let Some(entry) = body.index_at.get_mut(position) {
            *entry = table_len(body.instrs.len());
        }
        body.instrs.push((offset, instr));
    }

    // 2. Labels and handler bounds fall on instructions.
    for (offset, instr) in &body.instrs {
        let mut aligned = true;
        instr.for_each_label(|label| aligned &= body.index_of(label).is_some());
        if !aligned {
            return Err((*offset, CodeError::BadLabel));
        }
    }
    for handler in &function.handlers {
        let end_aligned = handler.end == code_length || body.index_of(handler.end).is_some();
        if body.index_of(handler.start).is_none() {
            return Err((handler.start, CodeError::HandlerMisaligned));
        }
        if !end_aligned {
            return Err((handler.end, CodeError::HandlerMisaligned));
        }
        if body.index_of(handler.target).is_none() {
            return Err((handler.target, CodeError::HandlerMisaligned));
        }
    }

    // 3. Control cannot run past the last instruction.
    match body.instrs.last() {
        Some((offset, last)) if matches!(last.opcode().flow(), Flow::Next | Flow::Branch) => {
            return Err((*offset, CodeError::FallsOffEnd));
        }
        Some(_) => {}
        None => return Err((0, CodeError::FallsOffEnd)),
    }

    // 4. No tail call inside a handler's range. `depth` counts, per offset,
    //    how many handler ranges begin or end there.
    let mut depth = alloc::vec![0i64; code.len() + 1];
    for handler in &function.handlers {
        for (bound, change) in [(handler.start, 1), (handler.end, -1)] {
            if let Some(entry) = usize::try_from(bound).ok().and_then(|i| depth.get_mut(i)) {
                *entry += change;
            }
        }
    }
    let mut covering = 0i64;
    let mut instrs = body.instrs.iter().peekable();
    for (position, change) in depth.iter().enumerate() {
        covering += change;
        if let Some((offset, instr)) = instrs.next_if(|(o, _)| *o == table_len(position))
            && covering > 0
            && instr.opcode().is_tail_call()
        {
            return Err((*offset, CodeError::TailCallInHandler));
        }
    }

    // 5. Stack heights.
    let mut flow = Heights {
        heights: alloc::vec![NONE; body.instrs.len()],
        pending: Vec::new(),
        max_stack: function.max_stack,
        body: &body,
    };
    flow.reach_index(0, 0)?;
    for handler in &function.handlers {
        flow.reach_label(handler.target, 2)?;
    }
    while let Some(index) = flow.pending.pop() {
        let (Some((offset, instr)), Some(height), Some(arity)) = (
            body.instrs.get(index),
            flow.heights.get(index),
            arities.get(index),
        ) else {
            continue;
        };
        let (offset, height) = (*offset, u64::from(*height));
        let (pops, pushes) = instr.effect(*arity);
        let opcode = instr.opcode();
        if opcode == Opcode::Return && height != 1 {
            return Err((offset, CodeError::BadReturnHeight));
        }
        if opcode.is_tail_call() && height != pops {
            return Err((offset, CodeError::BadTailCallHeight));
        }
        if height < pops {
            return Err((offset, CodeError::StackUnderflow));
        }
        let after_label = height - pops;
        let after_next = after_label + pushes;
        match opcode.flow() {
            Flow::Stop => {}
            Flow::Next => flow.reach_index(index + 1, after_next)?,
            Flow::Branch => {
                flow.reach_index(index + 1, after_next)?;
                flow.reach_labels(instr, after_label)?;
            }
            Flow::Jump | Flow::Switch => flow.reach_labels(instr, after_label)?,
        }
    }

    // 6. Everything is reachable.
    for ((offset, _), height) in body.instrs.iter().zip(&flow.heights) {
        if *height == NONE {
            return Err((*offset, CodeError::Unreachable));
        }
    }
    Ok(body
        .instrs
        .iter()
        .zip(&flow.heights)
        .zip(&arities)
        .map(|(((_, instr), height), arity)| {
            let pops = u32::try_from(instr.effect(*arity).0).unwrap_or(NONE);
            height.saturating_sub(pops)
        })
        .collect())
}

/// The height of the operand stack before each instruction, as far as it is
/// known, and the instructions whose successors are still to be visited.
struct Heights<'a> {
    heights: Vec<u32>,
    pending: Vec<usize>,
    max_stack: u32,
    body: &'a Body,
}

impl Heights<'_> {
    /// Records that the instruction at `index` is reached with `height`.
    fn reach_index(&mut self, index: usize, height: u64) -> Result<(), Fault> {
        let (Some((offset, _)), Some(known)) =
            (self.body.instrs.get(index), self.heights.get_mut(index))
        else {
            // Only the instruction after the last one has no entry, and
            // step 3 has ruled that out.
            return Ok(());
        };
        if height > u64::from(self.max_stack) {
            return Err((*offset, CodeError::StackOverflow));
        }
        let height = u32::try_from(height).unwrap_or(NONE);
        if *known == NONE {
            *known = height;
            self.pending.push(index);
        } else if *known != height {
            return Err((*offset, CodeError::HeightMismatch));
        }
        Ok(())
    }

    fn reach_label(&mut self, label: u32, height: u64) -> Result<(), Fault> {
        // Step 2 has shown that every label names an instruction.
        match self.body.index_of(label) {
            Some(index) => self.reach_index(index, height),
            None => Ok(()),
        }
    }

    fn reach_labels(&mut self, instr: &Instr, height: u64) -> Result<(), Fault> {
        let mut result = Ok(());
        instr.for_each_label(|label| {
            if result.is_ok() {
                result = self.reach_label(label, height);
            }
        });
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::module::{Handler, Import};
    use crate::term::{Atom, Term};

    /// A module with two atoms, one constant, one import of arity 2, one
    /// host call, and the function under test at index 0 next to a helper
    /// of arity 2 at index 1.
    fn check_with(
        arity: u8,
        locals: u32,
        max_stack: u32,
        code: &[u8],
        handlers: &[(u32, u32, u32)],
    ) -> Result<(), Fault> {
        let function =
            |name, arity, locals, max_stack, code: &[u8], handlers: &[(u32, u32, u32)]| Function {
                name,
                arity,
                exported: false,
                locals,
                max_stack,
                code: code.to_vec(),
                handlers: handlers
                    .iter()
                    .map(|&(start, end, target)| Handler { start, end, target })
                    .collect(),
            };
        let parts = ModuleParts {
            atoms: ["a", "b"]
                .iter()
                .filter_map(|name| Atom::new(name))
                .collect(),
            name: 0,
            abi_version: 1,
            constants: alloc::vec![Term::Nil],
            imports: alloc::vec![Import {
                module: 0,
                function: 1,
                arity: 2
            }],
            host_calls: alloc::vec![0],
            functions: alloc::vec![
                function(0, arity, locals, max_stack, code, handlers),
                function(1, 2, 0, 1, &[0x01, 0x69], &[]),
            ],
            debug: None,
        };
        validate_function(&parts, &parts.functions[0])
    }

    fn check(max_stack: u32, code: &[u8]) -> Result<(), Fault> {
        check_with(1, 0, max_stack, code, &[])
    }

    fn reason(result: Result<(), Fault>) -> Option<CodeError> {
        result.err().map(|(_, reason)| reason)
    }

    /// `add1/1` of contract 04 §4.
    const ADD1: [u8; 6] = [0x08, 0x00, 0x02, 0x02, 0x10, 0x69];

    #[test]
    fn the_contract_example_and_its_rejected_variants() {
        use CodeError as E;
        assert_eq!(check(2, &ADD1), Ok(()));
        assert_eq!(reason(check(2, &ADD1[..5])), Some(E::FallsOffEnd));
        assert_eq!(reason(check(1, &ADD1)), Some(E::StackOverflow));
        assert_eq!(
            reason(check(2, &[0x08, 0x01, 0x02, 0x02, 0x10, 0x69])),
            Some(E::BadSlot)
        );
        assert_eq!(
            reason(check(2, &[0x08, 0x00, 0x02, 0x02, 0x10, 0x10, 0x69])),
            Some(E::StackUnderflow)
        );
        assert_eq!(
            reason(check(2, &[0x08, 0x00, 0x02, 0x82, 0x00, 0x10, 0x69])),
            Some(E::NonCanonical)
        );
        assert_eq!(
            reason(check(2, &[0x08, 0x00, 0x02, 0x02, 0x10, 0x6A, 0x03])),
            Some(E::BadClass)
        );
    }

    #[test]
    fn operands_are_checked_against_the_tables() {
        use CodeError as E;
        // ATOM 2, CONST 1, CALL 2, CALL_EXT 1, HOST_CALL 1: one past the end.
        for code in [
            &[0x03, 0x02, 0x69][..],
            &[0x04, 0x01, 0x69],
            &[0x63, 0x02, 0x69],
            &[0x65, 0x01, 0x69],
            &[0x82, 0x01, 0x00, 0x69],
            &[0x38, 0x02, 0x00, 0x69],
            &[0x01, 0x5D, 0x01, 0x02, 0x00, 0x00],
        ] {
            assert_eq!(reason(check(4, code)), Some(E::BadIndex), "{code:02X?}");
        }
        // The same instructions with the last valid index.
        assert_eq!(check(4, &[0x03, 0x01, 0x69]), Ok(()));
        assert_eq!(check(4, &[0x04, 0x00, 0x69]), Ok(()));
        assert_eq!(check(4, &[0x82, 0x00, 0x00, 0x69]), Ok(()));
        // The frame of the function under test has one slot.
        assert_eq!(
            reason(check(4, &[0x01, 0x09, 0x01, 0x01, 0x69])),
            Some(E::BadSlot)
        );
        assert_eq!(
            check_with(1, 1, 4, &[0x01, 0x09, 0x01, 0x01, 0x69], &[]),
            Ok(())
        );
        // MAKE_CLOSURE over function 1 (arity 2): at most two captured.
        assert_eq!(check(4, &[0x01, 0x01, 0x38, 0x01, 0x02, 0x69]), Ok(()));
        assert_eq!(
            reason(check(4, &[0x01, 0x01, 0x01, 0x38, 0x01, 0x03, 0x69])),
            Some(E::BadClosureCapture)
        );
    }

    #[test]
    fn calls_use_the_arity_of_their_target() {
        // CALL 1 and CALL_EXT 0 both take two arguments and push one result.
        assert_eq!(check(2, &[0x01, 0x01, 0x63, 0x01, 0x69]), Ok(()));
        assert_eq!(check(2, &[0x01, 0x01, 0x65, 0x00, 0x69]), Ok(()));
        assert_eq!(
            reason(check(2, &[0x01, 0x63, 0x01, 0x69])),
            Some(CodeError::StackUnderflow)
        );
        // A tail call needs exactly its arguments.
        assert_eq!(check(2, &[0x01, 0x01, 0x64, 0x01]), Ok(()));
        assert_eq!(
            reason(check(3, &[0x01, 0x01, 0x01, 0x64, 0x01])),
            Some(CodeError::BadTailCallHeight)
        );
        assert_eq!(
            reason(check(3, &[0x01, 0x64, 0x01])),
            Some(CodeError::BadTailCallHeight)
        );
        // TAIL_CALL_CLOSURE 1: one argument and the closure.
        assert_eq!(check(2, &[0x01, 0x01, 0x68, 0x01]), Ok(()));
    }

    #[test]
    fn return_needs_exactly_one_term() {
        assert_eq!(reason(check(2, &[0x69])), Some(CodeError::BadReturnHeight));
        assert_eq!(
            reason(check(2, &[0x01, 0x01, 0x69])),
            Some(CodeError::BadReturnHeight)
        );
    }

    #[test]
    fn labels_must_name_instructions() {
        // JUMP into the operand of INT.
        assert_eq!(
            reason(check(2, &[0x60, 0x03, 0x02, 0x02, 0x69])),
            Some(CodeError::BadLabel)
        );
        // JUMP past the end.
        assert_eq!(
            reason(check(2, &[0x60, 0x09, 0x01, 0x69])),
            Some(CodeError::BadLabel)
        );
    }

    #[test]
    fn joins_must_agree_on_the_height() {
        // 0: NIL; 1: IS_NIL -> 5; 3: NIL; 4: NIL; 5: YIELD; 6: JUMP 5
        // Falling through reaches 5 with height 2, the branch with 0.
        let code = [0x01, 0x53, 0x05, 0x01, 0x01, 0x81, 0x60, 0x05];
        assert_eq!(reason(check(3, &code)), Some(CodeError::HeightMismatch));
        // 0: NIL; 1: IS_NIL -> 6; 3: NIL; 4: JUMP 7; 6: NIL; 7: RETURN
        let code = [0x01, 0x53, 0x06, 0x01, 0x60, 0x07, 0x01, 0x69];
        assert_eq!(check(1, &code), Ok(()));
    }

    #[test]
    fn branches_with_two_outcomes_push_only_on_the_fall_through() {
        // 0: NIL; 1: NIL; 2: MAP_GET -> 5; 4: RETURN; 5: NIL; 6: RETURN
        assert_eq!(
            check(2, &[0x01, 0x01, 0x46, 0x05, 0x69, 0x01, 0x69]),
            Ok(())
        );
        // 0: NIL; 1: RECEIVE -> 4; 3: RETURN; 4: NIL; 5: RETURN
        assert_eq!(check(1, &[0x01, 0x76, 0x04, 0x69, 0x01, 0x69]), Ok(()));
        // 0: NIL; 1: NIL; 2: RECEIVE_REF -> 5; 4: RETURN; 5: NIL; 6: RETURN
        assert_eq!(
            check(2, &[0x01, 0x01, 0x77, 0x05, 0x69, 0x01, 0x69]),
            Ok(())
        );
    }

    #[test]
    fn a_loop_is_valid_when_its_height_is_stable() {
        // 0: YIELD; 1: JUMP 0
        assert_eq!(check(0, &[0x81, 0x60, 0x00]), Ok(()));
        // 0: NIL; 1: JUMP 0 grows the stack on every turn.
        assert_eq!(
            reason(check(9, &[0x01, 0x60, 0x00])),
            Some(CodeError::HeightMismatch)
        );
    }

    #[test]
    fn switches_reach_every_label_and_never_fall_through() {
        // 0: NIL; 1: SWITCH_ATOM {a -> 7} default 9; 7: NIL; 8: RETURN; 9: NIL; 10: RETURN
        let code = [
            0x01, 0x5D, 0x01, 0x00, 0x07, 0x09, 0xFF, 0x01, 0x69, 0x01, 0x69,
        ];
        assert_eq!(reason(check(1, &code)), Some(CodeError::UnknownOpcode));
        let code = [0x01, 0x5D, 0x01, 0x00, 0x06, 0x08, 0x01, 0x69, 0x01, 0x69];
        assert_eq!(check(1, &code), Ok(()));
        // A switch as the last instruction does not fall off the end.
        let code = [0x01, 0x69, 0x01, 0x5E, 0x01, 0x00, 0x00, 0x00];
        assert_eq!(reason(check(1, &code)), Some(CodeError::Unreachable));
    }

    #[test]
    fn unreachable_code_is_rejected() {
        assert_eq!(
            reason(check(1, &[0x01, 0x69, 0x01, 0x69])),
            Some(CodeError::Unreachable)
        );
    }

    #[test]
    fn handlers_enter_with_class_and_reason() {
        // 0: NIL; 1: POP; 2: NIL; 3: RETURN; 4: POP; 5: RETURN
        let code = [0x01, 0x06, 0x01, 0x69, 0x06, 0x69];
        assert_eq!(check_with(0, 0, 2, &code, &[(0, 2, 4)]), Ok(()));
        assert_eq!(check_with(0, 0, 2, &code, &[(0, 1, 4), (0, 2, 4)]), Ok(()));
        // The handler makes the otherwise unreachable tail reachable.
        assert_eq!(
            reason(check_with(0, 0, 2, &code, &[])),
            Some(CodeError::Unreachable)
        );
        // Entering with two terms needs max_stack 2.
        assert_eq!(
            reason(check_with(0, 0, 1, &code, &[(0, 2, 4)])),
            Some(CodeError::StackOverflow)
        );
        // RERAISE consumes exactly what a handler receives.
        let code = [0x01, 0x69, 0x6B];
        assert_eq!(check_with(0, 0, 2, &code, &[(0, 1, 2)]), Ok(()));
        // A handler target that normal flow reaches with another height.
        let code = [0x01, 0x69];
        assert_eq!(
            reason(check_with(0, 0, 2, &code, &[(0, 1, 0)])),
            Some(CodeError::HeightMismatch)
        );
    }

    #[test]
    fn handler_bounds_must_fall_on_instructions() {
        // 0: INT 1 (two bytes); 2: RETURN; 3: POP; 4: RETURN
        let code = [0x02, 0x02, 0x69, 0x06, 0x69];
        let misaligned = Some(CodeError::HandlerMisaligned);
        assert_eq!(check_with(0, 0, 2, &code, &[(0, 2, 3)]), Ok(()));
        assert_eq!(reason(check_with(0, 0, 2, &code, &[(1, 2, 3)])), misaligned);
        assert_eq!(reason(check_with(0, 0, 2, &code, &[(0, 1, 3)])), misaligned);
        assert_eq!(reason(check_with(0, 0, 2, &code, &[(0, 2, 1)])), misaligned);
        // The end may equal the code length.
        let code = [0x01, 0x69, 0x6B];
        assert_eq!(check_with(0, 0, 2, &code, &[(0, 3, 2)]), Ok(()));
    }

    #[test]
    fn no_tail_call_under_a_handler() {
        // 0: NIL; 1: NIL; 2: TAIL_CALL 1; 4: RERAISE
        let code = [0x01, 0x01, 0x64, 0x01, 0x6B];
        let under = Some(CodeError::TailCallInHandler);
        assert_eq!(reason(check_with(0, 0, 2, &code, &[(0, 4, 4)])), under);
        assert_eq!(reason(check_with(0, 0, 2, &code, &[(2, 4, 4)])), under);
        // The range ends just before the tail call.
        assert_eq!(check_with(0, 0, 2, &code, &[(0, 2, 4)]), Ok(()));
        // Instructions of three bytes before it: the tail call is judged by
        // the ranges over its own offset, not over its place in the body.
        // 0: INT 64; 3: INT 64; 6: TAIL_CALL 1; 8: RERAISE
        let code = [0x02, 0x80, 0x01, 0x02, 0x80, 0x01, 0x64, 0x01, 0x6B];
        assert_eq!(check_with(0, 0, 2, &code, &[(0, 6, 8)]), Ok(()));
        assert_eq!(reason(check_with(0, 0, 2, &code, &[(6, 8, 8)])), under);
    }

    #[test]
    fn arbitrary_bytes_are_judged_without_panicking() {
        // A cheap sweep: every pair of bytes as a two-byte body.
        for first in 0..=255u8 {
            for second in 0..=255u8 {
                let _ = check(4, &[first, second]);
            }
        }
    }
}
