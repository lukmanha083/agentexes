---
id: spec-sync
name: Specification kept in sync
paths:
  - "crates/**"
mode: warning
report: platform
---

Pass if `docs/ravm_specification.md`, as it stands after this pull request, describes the VM behaviour the code changes (an instruction, term type, encoding, scheduling or persistence rule) and does not contradict it. An edit to the specification counts only if it describes this behaviour; an unrelated specification change does not satisfy the check. Fail if any changed VM behaviour is undescribed by, or contradicts, the resulting specification.
