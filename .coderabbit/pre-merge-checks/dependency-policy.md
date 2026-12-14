---
id: dependency-policy
name: Dependency policy
paths:
  - "**/Cargo.toml"
mode: warning
report: platform
---

Pass if every dependency added or upgraded is declared in `[workspace.dependencies]` and listed with a reason in `docs/engineering_setup.md` §4.2. Fail if a crate adds a dependency directly with a version, or if `ravm-format` or `ravm-core` gains a dependency that is not `no_std`.
