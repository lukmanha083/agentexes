# Security policy

RAVM is in early development (versions `0.x`). Only the latest release is supported, formats may change between releases, and nothing is deployed.

To report a vulnerability, use **Report a vulnerability** on the repository's **Security** tab (private vulnerability reporting). Please do not open a public issue.

Especially relevant now: any input that makes a decoder, the validator or the assembler in `ravm-format` panic, hang or accept something a contract forbids. Later, once the VM exists: anything that lets validated bytecode read or corrupt another actor's memory, forge a PID or capability, or escape the host-call boundary (see `docs/ravm/specification.md`, section 13).
