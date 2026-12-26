# Library suite

RASM programs that call the library, with the result each must give, run
by `tests/library.rs`.

Every exported function of arity 0 is one case. The comment on its `func`
line says what it must do:

| Comment | The function must |
|---|---|
| `; = TERM` | return `TERM` |
| `; ! CLASS TERM` | end with an uncaught exception of that class (`error`, `exit`, `throw`) and reason |
| `; ! signal TERM` | be ended by an exit signal with that reason |

Each case is an actor in a shard of its own, which holds the library and
every file of the suite: it can spawn others, and time passes when nothing
else can happen. Each is run in whole slices, one reduction at a time,
seven at a time, and with every actor collecting before every shard slice;
all must agree.

The cases of `large.rasm` work over long lists and a large map. They are
run once, in whole slices, and must take many of them: library code is cut
and taken up again like any other.

A function that takes arguments, or is not exported, is no case: closures
and what a case spawns are written so. An actor a case spawns is a function
with arguments, exported so that it can be spawned.

The actor of a case ends with its result as its reason, which is not
`normal`: an actor the case is still linked with ends with it, and one that
traps exits is told.

The cases of `capabilities.rasm` are the exported functions of arity 1 of
that file instead: each is started from outside with the resource `clock`
granted (contract 09 §2.6), takes the map of its capabilities, and ends
with its result as its reason, so its line says `; ! exit TERM`. It gives
the capability on to an actor of the library. No other function of that
file is exported with one argument.

Every exported function of the library must be called by name somewhere in
the file of the suite that is for its module; a test checks that. The
functions in which an actor begins (`server:enter/2`) are not called and
are listed in the test.
