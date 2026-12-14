---
id: spec-sync
name: Specification kept in sync
paths:
  - "crates/**"
mode: warning
report: platform
---

Pass if the change implements behaviour already described in `docs/ravm_specification.md`, or if the same pull request updates the specification. Fail if the code introduces VM behaviour (an instruction, term type, encoding, scheduling or persistence rule) that the specification does not describe or contradicts.
