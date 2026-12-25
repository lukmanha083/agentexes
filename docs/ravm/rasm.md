# RASM — the text form of a module

RASM is how a person writes and reads a RAVM module before a source language exists (decision D16). It is a notation for the module format of [contract 03](contracts/03-module-format.md) and the instructions of [contract 04](contracts/04-instructions.md), nothing more: it adds no macros, no expressions and no optimisation.

It is implemented in `ravm_format::rasm`:

- `assemble(text, max_bytes)` gives a validated module, or an error with a line number.
- `disassemble(module)` gives text.

**Assembling the disassembly of a module gives the same bytes.** The text form therefore loses nothing, and a module's identity survives a round trip.

RASM is tooling, not a contract: its syntax may change between releases without changing any module.

## Names instead of numbers

A module file refers to atoms, functions, imports and host calls by index, and to code positions by byte offset. In RASM all of these are names:

| In the file | In RASM |
|---|---|
| Atom index | The atom's name |
| Function index | `name/arity` |
| Import index | `module:name/arity` |
| Host call index | The host function's name |
| Code offset | A label |

The assembler collects every name, sorts the tables as contract 03 requires and works out the indices. So the order of declarations and functions in the text does not matter, except for constants, which are numbered in the order written.

## Lines

One declaration, label or instruction per line. A `;` starts a comment that runs to the end of the line. Blank lines are ignored.

| Line | Meaning |
|---|---|
| `module NAME abi N` | The module's name and host ABI version. Required, once |
| `atom NAME` | Puts an atom in the atom table. Needed only for an atom nothing else mentions |
| `const TERM` | Appends a constant. The first is constant 0 |
| `import MODULE:NAME/ARITY` | Declares an import. Needed only if no `CALL_EXT` or `TAIL_CALL_EXT` names it |
| `host NAME` | Declares a host call. Needed only if no `HOST_CALL` names it |
| `debug HEX` | The Debug section, as hexadecimal digits. `debug` alone is a present, empty section |
| `func NAME/ARITY [export] locals N stack N` | Starts a function: local slots beyond the parameters, and `max_stack` |
| `end` | Ends the function |

Inside a function:

| Line | Meaning |
|---|---|
| `LABEL:` | Names the offset of the next instruction, or of the end of the code |
| `LABEL: at N` | The same, with a hint that the label is at offset `N` (see *Label layout*) |
| `INSTRUCTION operands` | One instruction, by its contract name |
| `handler @START @END @TARGET` | One handler table entry. Entries keep the order written, so inner handlers come before outer ones |
| `slots NAME NAME …` | Names the function's slots, from slot 0 on: the parameters first, then the locals. More lines go on where the last ended. A name is used where a slot is expected, after this line |

## Operands

| Instruction takes | Written as | Example |
|---|---|---|
| A slot, count or constant index | A number | `LOAD_LOCAL 0`, `MAKE_TUPLE 3`, `CONST 1` |
| A slot | Also a name given by `slots` | `LOAD_LOCAL acc` |
| An integer | A number, possibly negative | `INT -5` |
| An atom | Its name | `ATOM ok` |
| A function | `name/arity` | `CALL add1/1` |
| An import | `module:name/arity` | `CALL_EXT lists:reverse/1` |
| A label | `@name` | `JUMP @loop` |
| A class | `error`, `exit` or `throw` | `RAISE error` |
| A count and a label | Both | `TEST_ARITY 2 @no` |
| A function and a count | Both | `MAKE_CLOSURE add/2 1` |
| A host call and a count | Both | `HOST_CALL clock.now 1` |
| Switch entries | `value @label,` for each, then `_ @label` for the default | `SWITCH_ATOM ok @a, error @b, _ @c` |

Switch entries may be written in any order; the assembler sorts them.

## Slot names

A function of a library has more slots than a reader keeps apart by number. `slots` gives them names for the text of that function:

```
func fold/3 export locals 0 stack 3
    slots list acc step
    LOAD_LOCAL list
```

The names are not in the module: a slot is its number there, and the disassembler writes numbers. A name starts with a letter or `_`. It is an error to name two slots alike, or to use a name that no `slots` line above it has given.

## Label layout

A label operand is written in as few bytes as its offset needs, so the size of an instruction can depend on where its label ends up, which in turn depends on the sizes of the instructions before it. The assembler lays the code out repeatedly until nothing moves, starting every label at offset 0. That gives the **smallest** layout.

A function can have other consistent layouts: a label at offset 128 needs a two-byte operand, and it may be at 128 only *because* the operand is two bytes; with one byte it would be at 127. Both are valid modules, with different bytes and therefore different identities.

`LABEL: at N` starts the layout with that label at offset `N`. If the hinted layout is consistent, the assembler keeps it. The disassembler writes hints on every label of a module whose layout is not the smallest one, and on none otherwise, so hand-written code never needs them. A wrong hint is corrected by the layout; if the layout does not settle, the assembler reports an error.

## Atoms and terms

An atom is written bare if it starts with a lowercase ASCII letter and continues with letters, digits, `_`, `@` or `.`; otherwise in single quotes. Inside quotes, `\'`, `\\`, `\n` and `\u{HEX}` are escapes.

A constant is a term in Erlang-like notation:

| Term | Example |
|---|---|
| Integer | `42`, `-7` |
| Float | `1.5`, `-2.5e-7` (a `.` or an exponent makes it a float) |
| Atom | `ok`, `'hello world'` |
| Tuple | `{ok, 1}` |
| List | `[1, 2, 3]`, `[]` |
| Map | `#{a => 1, b => 2}` |
| Binary | `<<104,105>>` |

Only plain data can be a constant (contract 02 §5), so there is no notation for a Pid, Reference, Capability or Closure.

## Example

```
module demo abi 1

func add1/1 export locals 0 stack 2
    LOAD_LOCAL 0
    INT 1
    ADD
    RETURN
end

func safe_div/2 export locals 0 stack 2
try:
    LOAD_LOCAL 0
    LOAD_LOCAL 1
    DIV
    RETURN
caught:                 ; entered with the class and the reason
    POP
    POP
    ATOM error
    RETURN
    handler @try @caught @caught
end
```

`add1/1` assembles to the six bytes of contract 04 §4.

## Errors

An error names the line it was found on and what is wrong: a syntax error, an undefined or duplicate name, or an operand that breaks a limit of contract 04. An error found by validating the code of the assembled module (contract 04 §3: a stack that is too high or too low, an instruction that cannot be reached) names the line of the instruction it is at, or of its function. A stack that is too high is found at the instruction that is reached with it: the line after the one that pushed too much, or the target of a jump. Other errors of validation (contract 03) are of the module as a whole and have line 0.
