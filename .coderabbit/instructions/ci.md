---
id: ci-workflows
paths:
  - ".github/**"
---

Workflows must keep `permissions: contents: read` unless a job needs more, and must never print secrets. The four CI job names are required status checks in the `main` ruleset: renaming one breaks merging until the ruleset is updated.
