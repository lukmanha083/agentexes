# Semantic suite

RASM programs with their expected results, run by `tests/semantic.rs`.

Every exported function of arity 0 is one case. The comment on its `func`
line says what it must do:

| Comment | The function must |
|---|---|
| `; = TERM` | return `TERM` |
| `; ! CLASS TERM` | end with an uncaught exception of that class (`error`, `exit`, `throw`) and reason |
| `; ! heap_limit` | run out of memory (the suite gives a process 4,096 words) |

Each case is run in one piece, one reduction at a time, seven at a time, and
with a collection before every slice; all must agree. All modules are loaded
into one release, so a case may call into another file.

The suite must contain every instruction of contract 04 outside §2.8 (the
actor instructions) and every error those instructions raise; a test checks
that.
