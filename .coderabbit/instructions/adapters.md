---
id: host-and-adapters
paths:
  - "crates/ravm-host/**"
  - "crates/ravm-cf/**"
  - "cloudflare/**"
---

Host and platform code. Check that:

- No Cloudflare or platform type leaks into `ravm-core` or `ravm-format`.
- Effects are performed only after the turn's storage transaction is durable (spec §8.3).
- Every host call is capability-checked (spec §12.2).
- Secrets and full message payloads are never logged.
