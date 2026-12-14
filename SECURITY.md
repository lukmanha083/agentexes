# Security policy

RAVM is pre-release: no version is supported yet, and nothing is deployed.

To report a vulnerability, use **Report a vulnerability** on the repository's **Security** tab (private vulnerability reporting). Please do not open a public issue.

Especially relevant: anything that lets validated bytecode read or corrupt another actor's memory, forge a PID or capability, or escape the host-call boundary (see `docs/ravm/specification.md`, section 13).
