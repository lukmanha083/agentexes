# The experiments Worker (RAVM M6a)

A Worker with a Durable Object over SQLite that runs one experiment for each request: the tests of the platform facts of `docs/ravm/specification.md` §18.

What it is, how to deploy and run it, the form of a result and what was found are in [`docs/ravm/platform.md`](../../docs/ravm/platform.md).

It is not part of the Cargo workspace or of CI, and it is deployed by hand. No account id, token or address of a deployment belongs in this folder: `.lab.env` and `.dev.vars` are ignored by git.
