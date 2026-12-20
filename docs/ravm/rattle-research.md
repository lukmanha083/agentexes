# Research: Rattle and AnTT, and what RAVM and its source language take from them

**Status:** research, not a decision. Nothing here binds the design; the specification and the contracts do. It is kept for the design of the source language (decision D16), which is written after M6, and for the tests of RAVM.

**Read on** 20 December 2026, from the repository `anthropics/rattle` at commit `3237c1496bb7` (17 December 2026). Everything in §1 to §3 is what that project says of itself in its own documents. Nothing was built or run, and no outside account was read. The figures are theirs, and they mark several as preliminary.

## 1. What it is

Rattle is a research preview, not maintained, under Apache-2.0. It has three parts:

| Part | What it is |
|---|---|
| Rattle | A systems language in the manner of Rust, with dependent types. A function has `requires` and `ensures` contracts, and the compiler turns each function into proof obligations |
| AnTT | A proof assistant (Cartesian cubical type theory), written in Rust. Contracts and proofs are written in it; it is not only for the compiler |
| The x86 model | A formal model of x86-64 processors and of a Linux process, in Lean and in AnTT. The proofs end there |

How a program is verified:

1. The front end lowers source to MIR, the compiler's intermediate form. **This step is trusted, not proved.**
2. MIR has defined semantics. Contracts become proof obligations over MIR. The borrow checker discharges the routine ones; a tactic or a proof written by hand discharges the rest. `unsafe` blocks are verified as everything else is.
3. The backend lowers MIR to an x86-64 Linux executable, and each backend is proved to keep the program's meaning, down to the bytes on the machine model.
4. The compiler is written in Rattle and is first built by AnTT, which runs a small compiler written in AnTT. It then builds itself, and the last two builds must match byte for byte.

What a verified build claims: no undefined behaviour, `main`'s contract is met, and the program ends if `main` is total. It states plainly what it does not claim: a verified program may still run out of stack or heap, the executable `rattle` itself is not verified, foreign functions enter as axioms, and only x86-64 Linux is supported.

## 2. How its bugs are found

The proofs hold what is stated. By the project's own account most faults were found by other means, and these are what can be copied without a proof assistant:

| Means | What it does |
|---|---|
| A small checker over an untrusted producer | The elaborator, the borrow checker and the proof generator are not trusted: a small kernel checks what they give. A second, slow kernel can check an important result again |
| Runs held against a reference | The backend is fuzzed against an interpreter of MIR. A program is built unoptimized, with fuel and at O3, and the three runs are compared. The front end was held against an independent compiler on about 26,000 generated programs |
| Planted faults | A tool puts known faults into a copy of the checker and scores which guard sees each. The tests of the kernel caught 4,710 of 7,081 |
| Reject cases that pin their reason | A program that must be refused names the kind of error and the definition it must arise in. Refused for another reason is a failure, since such a case has tested nothing. Each has a twin, nearly the same, that must be accepted |
| Random programs, pruned | A generator that knows nothing of scopes or types prints programs that are mostly wrong; the lines the compiler refuses are blanked until the rest is accepted |
| A record of wrong answers | Every wrong answer that was found is a row, by cause, with whether it is open |
| A fixed point | The compiler built by itself twice gives the same bytes |

## 3. Where its bugs were

| Part | Proved? | What was found |
|---|---|---|
| The backend | Yes | No miscompilation in a verified build without foreign code |
| The front end | No, trusted | About 40 bugs, among them programs compiled silently to something else |
| How a contract is read | No | Over a dozen ways for a statement to say less than its text |
| The cache of the checker | No | Over half of the false statements AnTT is known to have accepted came through stale files |

**What follows from it:** the part that was proved held, and the edges around it that were not (parsing, lowering, the cache, how a statement is read) did not. A proof moves the risk to whatever is still trusted, and that is where the tests belong.

## 4. For RAVM as it is

RAVM proves nothing and does not plan to. Its tests already do some of §2: the simulations compare runs natively and on Wasm, `Shard::check_stored` holds the shard against its store at every step, and the validator checks every module before it runs. What is missing:

| What | State |
|---|---|
| Planted faults over the shard, the validator and the decoders, to measure what the tests miss | Issue #141, in M6 |
| Reject cases that name the error and where it arises, each with an accepted twin | Not looked at: how many of our cases already do it is not counted |
| A record of every silent wrong answer of RAVM, by cause | Not started |
| Bounded proofs that a decoder does not panic for any input up to a length (a tool such as Kani) | Our own thought, not Rattle's, and not tried on these crates |

## 5. For the source language

These bear on the design that D16 leaves for after M6. They are proposals to weigh then.

- **The compiler is not trusted for safety.** The validator of a module (contracts 03 and 04) is our kernel: what the safety of a shard rests on is checked there, on the module, whoever made it. A bug of the compiler may then give a wrong program and never an unsafe one. The types of the language are erased when a module is compiled (D16), so the validator cannot check them; whether a module should carry enough for it to check more is a question for the design.
- **The VM is the oracle.** An interpreter of the source language, small and slow, is written first. Generated programs are run by it and by compile-then-run on RAVM, and the results are compared from the first day. Rattle's front end had no such defined meaning to be held against, and that is where its miscompilations were.
- **The intermediate form has a defined meaning.** If the compiler has a form between source and bytecode, what a program of that form does is written down and runnable, so that each step of the compiler can be held against the one before.
- **Reject cases from the start.** Every error of the compiler has a program that must give it, at a stated place, and a twin that must compile. This fits D16: a compiler that is strict and says what is wrong and where.
- **A generator of programs.** Random programs pruned by the compiler itself cost little and need no knowledge of the type system in the generator.
- **No cache where a verdict rests on it**, until one is needed; then a build from nothing must give the same answer.
- **Contracts.** `requires` and `ensures` on a function, checked by proof, need a proof assistant and are not proposed. Checked when the program runs, in tests and simulations, they would cost little; whether the language has them is open.

## 6. What is not taken

Dependent types, a proof assistant and a model of the machine are years of work, and Rattle's own documents list soundness holes that are open after it. RAVM's guarantees are determinism and durability, and for those, tests that hold one run against another give more for the same work. Rattle is also no tool for RAVM as it is: it has no Wasm target and none without an operating system.

## 7. Where to read further

In `anthropics/rattle`: `rattle/docs/GUIDE.md` (the language), `rattle/docs/THREAT_MODEL.md` and `THREAT_MODEL_DETAILS.md` (what is trusted, and how it was tested), `rattle/compiler/backend/refinement/README.md` (the backend's theorem), `rattle/bootstrap/README.md`, `antt/docs/primer.md`, `antt/docs/soundness-record.md`, `antt/fixtures/README.md`, and `antt/tools/match-faults` and `statement-faults` (the planted faults).
