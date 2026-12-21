# Edge runtime contracts

**Status:** Proposed
**Basis:** [`../research.md`](../research.md) (design research), RAVM contracts in `docs/ravm/contracts/` (cloud side)

The edge runtime runs WebAssembly containers on microcontrollers (ESP32 family first, Zephyr later) in the way Toit runs its containers: native firmware at the bottom, a privileged system manager and supervisor above it, isolated containers on top, and a fleet control plane in the cloud. The control plane is built on RAVM.

These documents say exactly what each part owes the others. The aim is the same as for RAVM's contracts: **a component can be written from its contract alone**, and two implementations that follow it interoperate.

Toit's designs are re-implemented from the research, not copied: no LGPL or "All rights reserved" source is used. Toit numbers and wire shapes are kept where they were good, because copyright does not cover them.

---

## The contracts

| # | Contract | What it fixes | Version |
|---|---|---|---|
| C1 | [Container manifest](01-manifest.md) | What a container declares: identity, module, trust, start rules, restart policy, limits, capabilities, services | manifest schema 1 |
| C2 | [Host API](02-host-api.md) | The imports a container may use, their signatures, errors, handles and the event loop; the capability checks behind them; buses, native timing modules (RMT, pulse counter, 1-Wire, I2S), ESP-NOW; where sensor drivers live and the `embedded-hal` mapping | host ABI 1 |
| C3 | [Service IPC](03-service-ipc.md) | Messages between containers: the data encoding, RPC frames, services, discovery with grants, resources, death; the shared MQTT client service | IPC 1 |
| C4 | [Lifecycle](04-lifecycle.md) | Image and container state machines, exit codes, restart and backoff, the supervisor, sleep, watchdogs, boot and safe mode | lifecycle 1 |
| C5 | [Deployment and OTA](05-deployment-ota.md) | Artifacts and their signatures, container and firmware updates, rollback, the development and factory channels | OTA 1 |
| C6 | [Cloud link](06-cloud-link.md) | The protocol between a device and the control plane, MQTT over WebSocket on the same topics, and how the control plane is built on RAVM actors | link 1 |

```
                    ┌─────────────────────────────── cloud (Cloudflare) ───────────────┐
                    │  Gateway Worker ── RAVM shards (Durable Objects)                  │
                    │     device twins · rollouts · topics · ERP connectors     (C6)    │
                    │  R2: bundles, firmware                                    (C5)    │
                    └──────────────▲────────────────────────────────────────────────────┘
                                   │ HTTPS / WebSocket, signed CBOR                (C6)
┌──────────────────────────────────┼──────────────────────────────── device ─────────────┐
│  containers  (Wasm instances)    │      manifest (C1), host API (C2), IPC (C3)         │
│  ─────────────────────────────── │ ─────────────────────────────────────────────────── │
│  supervisor (system trust)  ── link agent ── lifecycle policy (C4), updates (C5)       │
│  system manager: image store, discovery, mailboxes, handle tables       (C2, C3, C4)   │
│  WAMR · native drivers · RTOS (ESP-IDF / Zephyr) · bootloader with A/B   (C4, C5)       │
└────────────────────────────────────────────────────────────────────────────────────────┘
```

## Versions

Each contract has its own number, raised when it changes in a way the other side must know about. They are bound together by one pair, **`runtime_abi` = (major, minor)**, which the firmware states and every manifest names (C1 §3). It plays the role of Toit's SDK-version pin, without demanding an exact match:

- A device runs a container only if their `runtime_abi` majors are equal and the device's minor is at least the container's.
- A minor raise only adds: a new import, a new optional manifest field, a new event kind, a new message type in a reserved range. A container built for minor *n* runs unchanged on minor *n + k*.
- Anything else raises the major.

Version 1.0 of the runtime ABI is manifest schema 1, host ABI 1, IPC 1, lifecycle 1, OTA 1 and link 1.

## Terms used in all contracts

| Term | Meaning |
|---|---|
| **Device** | One microcontroller running the edge runtime, with one identity (C5 §2) |
| **Firmware** | The native image the bootloader starts: RTOS, drivers, WAMR, the system manager and, bundled in it, the supervisor |
| **System manager** | Native code of the firmware that owns the image store, the instances, mailboxes, handle tables and discovery. It is the only code that calls WAMR |
| **Supervisor** | The component with `system` trust that holds the policy of C4: triggers, runlevels, restart, sleep, watchdogs, updates. It contains the **link agent** of C6 |
| **Module** | A WebAssembly binary (`.wasm`) or a WAMR AOT file compiled from one, identified by the SHA-256 of its bytes |
| **Image** | A module installed in the image store with its manifest (C4 §2) |
| **Container** | A running (or startable) image: one or more instances that share a group id, limits and grants. Toit's process group |
| **Instance** | One WAMR module instance: its own linear memory, stack, mailbox and handle table. Toit's process |
| **gid** | Group id: a 32-bit number naming one start of a container. A new start gets a new gid. Never 0 |
| **pid** | Instance id: a 32-bit number naming one instance, never reused until the device restarts. Never 0. Pid 1 is the system manager |
| **Container id** | The UUID in a manifest (C1). It names the container across versions and restarts; a gid names one run of it |
| **Control plane** | The cloud side of C6, built on RAVM |

The words **must**, **must not**, **should** and **may** have their usual meaning. "Refused" means the operation does nothing and returns the error named.

## Conventions

- **Byte order:** little-endian for every fixed-layout structure in Wasm memory and in flash.
- **Identifiers:** UUIDs are 16 bytes (RFC 9562, version 4 or 7). Digests are SHA-256, 32 bytes.
- **Documents:** every structured document (manifest, goal, state, IPC payload) is CBOR under the **Edge Data Model** of C3 §2: a strict, deterministic subset of RFC 8949 whose values map onto RAVM terms without loss (C6 §7). YAML or JSON is an authoring form only; tools convert it before anything is signed.
- **Signatures:** COSE_Sign1 (RFC 9052) with Ed25519 (C5 §3).
- **Time:** durations in milliseconds as integers unless a field says otherwise. Wall time is Unix milliseconds. Devices may not know wall time; nothing on the device depends on it except signature expiry checks, which are skipped until time is known (C5 §3.4).

## Shared error codes

Every contract uses one table. A host call returns them negated (C2 §2.2); an RPC error reply carries them as they are (C3 §4.2). Codes 1–99 are the runtime's; 100–999 are reserved; services define their own from 1000.

| Code | Name | Meaning |
|---|---|---|
| 0 | `OK` | Success |
| 1 | `PERMISSION_DENIED` | The caller's grants do not allow this |
| 2 | `INVALID_ARGUMENT` | An argument is malformed or out of range, or a guest pointer is outside the caller's memory |
| 3 | `NO_SUCH_RESOURCE` | A handle, key or name does not exist, or is stale |
| 4 | `ALREADY_IN_USE` | An exclusive resource (a pin, a bus address, a service id) is held by another container |
| 5 | `QUOTA_EXCEEDED` | A limit of the caller's manifest would be passed |
| 6 | `WOULD_BLOCK` | Nothing is ready now; wait for an event |
| 7 | `TIMEOUT` | A deadline passed |
| 8 | `NO_SUCH_PROCESS` | The pid or container does not exist or has ended |
| 9 | `NOT_SUPPORTED` | This device or firmware does not have it |
| 10 | `IO_ERROR` | The hardware or network failed |
| 11 | `BUFFER_TOO_SMALL` | The result does not fit; the needed length is reported |
| 12 | `CLOSED` | The other side closed |
| 13 | `VERSION_MISMATCH` | Versions of two sides cannot work together |
| 14 | `CANCELLED` | The operation was cancelled by its caller |
| 15 | `NO_SPACE` | Flash or storage is full |
| 16 | `BAD_SIGNATURE` | A signature or digest does not verify |
| 17 | `BUSY` | The receiver cannot take more now (queue full); try later |
| 18 | `INTERNAL` | A bug in the runtime. Always logged |

## What is not decided here

| Question | Where it will be decided |
|---|---|
| RAM per instance on ESP32 and the default limits that follow from it | Phase P0 measurements; C1 §8 holds placeholders until then |
| Whether untrusted containers may run AOT code | P0: kill latency of AOT code in tight loops (C4 §5.4) |
| Delta firmware patches | OTA 1.1 (C5 §7.5) |
| Zero-copy buffer transfer between containers | IPC 2 (C3 §9) |
| Whether an MQTT connection object can answer PINGREQ while hibernating, and what a held connection costs | A Cloudflare experiment before link 1 is final (C6 §6.4, §11) |
| Which chips get which timing modules (`rmt`, `pcnt`, `i2s`), and ESP-NOW v2 payload sizes | Per chip in P1; reported by `edge:core@1.info` |
| Moving these contracts into the agentexes monorepo as `docs/edge/` | When the first edge crate exists |
