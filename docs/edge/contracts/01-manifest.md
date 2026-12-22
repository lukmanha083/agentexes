# Contract C1 — Container manifest

**Status:** Proposed
**Version:** manifest schema 1 (runtime ABI 1.0)
**Depends on:** C2 (capability names), C3 (Edge Data Model, service UUIDs), C4 (start and restart semantics), C5 (signing)

A manifest is what a container says about itself: what it is, what code it runs, when it runs, what it may touch and how much it may use. The device enforces the manifest; nothing a container does at run time can widen it. It merges Toit's image flags, Artemis's pod container fields and Ocre's OCI config, and adds what Toit lacks: grants, quotas and a restart policy.

---

## 0. Choices made here

| # | Choice | Section |
|---|---|---|
| M1 | **The manifest is the only source of authority.** A host call, a service listen or a discovery not allowed by it is refused, whatever the container's code asks | §7, §9 |
| M2 | **Signed together with the module digest.** The manifest names the module by SHA-256; the signature covers the manifest; so it covers the code | §3, C5 §3 |
| M3 | **Three trust levels**, fixed per container, never raised at run time | §4 |
| M4 | **Every limit has a default by trust level**, so a manifest without `limits` is still bounded | §8 |
| M5 | **Unknown fields are refused** in schema 1, except under the key `x` (extensions, ignored by the device) | §11 |
| M6 | **Text keys** in the CBOR map, short and fixed. The size cost on device is small and it keeps the authoring form and the device form the same shape | §1 |

## 1. Form

- On the device and in a bundle (C5 §4) the manifest is one CBOR map under the Edge Data Model (C3 §2), with text keys, encoded deterministically (C3 §2.3).
- The authoring form is YAML or JSON with the same keys and values. Durations may be written `"30s"`, `"5m"`, `"2h"` or `"500ms"`; sizes `"32KiB"`. Tools convert to integers (milliseconds, bytes) before signing. A UUID is written as its 32 hexadecimal digits, with or without hyphens, and a digest as `sha256:` and 64 digits; tools convert both to bytes. `module` is not written by hand: the tool fills it in from the module file. Under `config` and `x` nothing is converted: they are the author's data. The device never parses YAML or JSON.
- The encoded manifest is at most **4 KiB** and holds at most **512 values**, the nested ones counted: a manifest of many small values would take a device far more memory to read than its bytes.

## 2. Identity

| Key | Type | Required | Rule |
|---|---|---|---|
| `schema` | int | yes | `1` |
| `name` | text | yes | 1–31 bytes, `[a-z][a-z0-9-]*`. Unique among the images installed on one device |
| `id` | bytes(16) | yes | UUID of the container. The same across all versions of it. Unique on a device |
| `version` | text | yes | SemVer 2.0, at most 32 bytes. Informative; ordering for anti-rollback uses `seq` |
| `seq` | int | yes | ≥ 1. Monotonic per `id`: a device refuses to install a bundle whose `seq` is lower than the installed one's, unless the goal says `allow_downgrade` (C5 §6.4) |

## 3. Module

| Key | Type | Required | Rule |
|---|---|---|---|
| `runtime_abi` | [int, int] | yes | `[major, minor]`. Runs only if major equals the firmware's and minor ≤ the firmware's (README, Versions) |
| `module` | map | yes | Below |

`module`:

| Key | Type | Required | Rule |
|---|---|---|---|
| `digest` | bytes(32) | yes | SHA-256 of the module file as stored |
| `size` | int | yes | Bytes of the module file |
| `format` | text | yes | `wasm` (bytecode, run by WAMR's fast interpreter) or `aot` (WAMR AOT file) |
| `target` | text | if `aot` | Target the AOT file was compiled for: `xtensa-esp32`, `xtensa-esp32s3`, `riscv32-esp32c3`, `riscv32-esp32c6`, `thumbv8m-zephyr`, … The device refuses a target it is not |
| `aot_version` | int | if `aot` | WAMR AOT file version the compiler emitted. The device refuses one its WAMR does not read |
| `xip` | bool | no, default `false` | The AOT file is XIP-clean and runs in place from flash (C4 §2.3) |

A bundle may carry several modules for one manifest version, one per target (C5 §4). Each has its own manifest that differs only in `module`.

## 4. Trust

`trust`: text, required. One of:

| Level | For | Who may sign it (C5 §3) | What it may be granted |
|---|---|---|---|
| `system` | The supervisor, and system services shipped with the firmware | The firmware key only | Everything, including `sys`, `sleep`, `power`, `containers`, `firmware` |
| `trusted` | Your own application containers | A release key | Peripherals, network, cloud, storage, watchdogs. Not the system capabilities |
| `untrusted` | Third-party or user-supplied code | A release key, and the goal must allow untrusted code on the device | Only what the matrix of C2 §5 allows: no raw network, no peripherals except those listed per device in the goal (C6 §4.2, `untrusted_pins`), interpreted code only until P0 says otherwise |

The trust level of a running container never changes. A new trust level is a new install.

## 5. Start

`start`: map, optional. Says when the supervisor runs the container (C4 §6).

| Key | Type | Default | Rule |
|---|---|---|---|
| `critical` | bool | `false` | Runs at all times from boot. Restarted by its restart policy; its failure budget escalates by default to a reboot (§6). A critical container has no `triggers` and is not `background` |
| `background` | bool | `false` | Does not keep the device awake: the supervisor may deep-sleep while it runs (C4 §7). A container may set or clear this at run time for itself through `edge:core@1.set_background` (C2) |
| `runlevel` | int | `3` | 1 = critical, 2 = priority, 3 = normal. The container runs only while the supervisor's runlevel is ≥ this (C4 §6.2). A `critical` container has runlevel 1, whatever is written |
| `triggers` | list | see below | When a non-critical container is started |

A trigger is a map with a `kind`:

| `kind` | Other keys | Fires |
|---|---|---|
| `boot` | — | At every boot of the device, including wake from deep sleep |
| `install` | — | Once, after the container is installed or updated |
| `interval` | `period` (int, ms, ≥ 1,000); `delay` (int, ms, 0 … 86,400,000, optional, default 0) | `period` after the container last **ended**. While it runs, the trigger does not fire. The first run after a boot comes `delay` after it (at once by default); a container that also has a `boot` trigger runs at boot whatever `delay` says |
| `gpio` | `pin` (int), `level` (`high` / `low`) | When the pin reaches the level, also from deep sleep where the chip supports it as a wake source |
| `touch` | `pin` (int), `threshold` (int, optional) | When the touch pad is touched, also from deep sleep |
| `cloud` | `topic` (text) | When a message arrives for the device on that cloud topic (C6 §6). Needs the `cloud` capability with `subscribe` for it |
| `service` | `uuid` (bytes(16)) | When another container asks to discover that service and no provider runs (C3 §6.4). The container must `provide` it |

- A non-critical container without `triggers` has `[{kind: boot}, {kind: install}]`, as in Artemis. One with an empty list has none: only an operator starts it.
- A trigger that fires while the container runs does nothing.
- Pins named in `gpio` and `touch` triggers must also be granted by a `gpio` or `touch` capability (§7); otherwise the manifest is refused.

`run_boot` of Toit is the `boot` trigger; `critical` is the same flag.

## 6. Restart

`restart`: map, optional. Says what the supervisor does when the container **fails** (C4 §3: an exit with a code other than 0 and other than 240). A clean exit restarts a container only under the policy `always`; otherwise its triggers start it again.

| Key | Type | Default (critical / other) | Rule |
|---|---|---|---|
| `policy` | text | `always` / `never` | `never`: wait for the next trigger. `on_failure`: restart after a failure. `always`: restart after a failure and after a clean exit (only for `critical`; refused otherwise) |
| `backoff` | int ms | 1,000 | First delay before a restart |
| `backoff_max` | int ms | 300,000 | The delay doubles per failure up to this |
| `max_failures` | int, 1 … 7 | 5 | Failures allowed within `window`. At most 7: the failure list that survives a reboot holds 8 times (C4 §8), and escalation needs one entry more than this |
| `window` | int ms | 600,000 | The sliding window failures are counted in |
| `escalate` | text | `reboot` / `stop` | When `max_failures` is passed: `stop` leaves the container FAILED until its next install or an operator command (C4 §3); `reboot` restarts the device; `safe_mode` restarts the device in safe mode (C4 §9). `reboot` and `safe_mode` are allowed only to `trusted` and `system` containers |

The supervisor keeps failure counts across reboots in RTC memory (C4 §8), so a container that crashes the device cannot escape its budget by rebooting it.

## 7. Capabilities

`capabilities`: list of maps, optional, default empty. Each entry grants one import module of C2 with parameters that narrow it. The full list, with parameters and the trust levels allowed, is C2 §5; the shape is:

```yaml
capabilities:
  - cap: gpio
    pins: [4, 5]
    modes: [input, output]
  - cap: i2c
    bus: 0
    addresses: [0x76]
  - cap: net
    tcp_out: ["api.example.com:443"]
    tls: true
  - cap: kv
    scope: flash
    quota: 8KiB
  - cap: cloud
    publish: ["telemetry/#"]
    subscribe: ["cmd/{device}/#"]
  - cap: watchdog
    dogs: 1
  - cap: mqtt                # checked by the edge-sys-mqtt service (C3 §7.1)
    brokers: [site, cloud]   # broker names from the goal
    publish: ["greenhouse/+/env"]
    subscribe: ["greenhouse/+/vent"]
  - cap: espnow
    ports: [7]
    broadcast: false
  - cap: rmt                 # a WS2812 status strip
    pins: [18]
    directions: [tx]
```

- `log`, `time`, `random`, `core` and `ipc` are granted to every container and are not listed; a manifest that lists one is refused (V2), as is one with a parameter its capability does not have.
- A capability listed twice with different parameters is the union of both: of two `kv` grants the larger quota, and both scopes; of two `gpio` grants each pin with the modes of the grant that lists it (C2 §5.3).
- V6 is also about the module: one that imports a function of `edge:<cap>@<n>` without `<cap>` in `capabilities` is refused (C2 §5.1).
- A module that imports a capability module not granted here is **refused at load** (C2 §5.1), before it runs.

## 8. Limits

`limits`: map, optional. Every key has a default by trust level, used when the key is absent. The values below are **placeholders until P0** measures what an instance costs on ESP32; they follow the defaults proposed for Toit's untrusted containers (128 KB heap, 32 KB mailbox, 8 KB message). `memory` is already set from a measurement: on an ESP32 without PSRAM (WAMR 2.4.6, fast interpreter) a module with an 8 KiB stack costs 9.7 KB per instance when its memory is shrunk, against 70.5 KB with one full 64 KiB page.

| Key | Unit | untrusted | trusted | system | Enforced by |
|---|---|---|---|---|---|
| `memory` | bytes | 16,384 | 65,536 | 262,144 | Linear memory of one instance, as the host allocates it (C2 §7): the shrunk size for a module that cannot grow, else initial pages × 64 KiB. More at load: refused. `memory.grow` past it fails |
| `stack` | bytes | 8,192 | 16,384 | 32,768 | WAMR stack size; overflow traps (exit 243). At least 1,024: less runs no function |
| `host_heap` | bytes | 8,192 | 16,384 | 32,768 | WAMR app heap (`malloc` of the module, when the module uses the host allocator) |
| `instances` | count | 1 | 4 | 8 | Instances one container may run at once (`edge:core@1.spawn`, trusted and system only) |
| `mailbox_bytes` | bytes | 16,384 | 32,768 | 65,536 | Bytes queued for one instance; a send past it is refused `BUSY` (C3 §3.3) |
| `mailbox_count` | messages | 32 | 64 | 256 | Messages queued for one instance |
| `message_bytes` | bytes | 4,096 | 8,192 | 65,536 | One message, sent or received |
| `handles` | count | 16 | 64 | 256 | Open handles of one instance (C2 §3) |
| `watches` | count | 16 | 64 | 256 | Instances one instance watches at once (C3 §8). A `watch` past it is refused `QUOTA_EXCEEDED` |
| `pending_calls` | count | 16 | 64 | 256 | Requests one instance has sent and not yet had answered (C3 §4). A request past it is refused `QUOTA_EXCEEDED` |
| `kv_bytes` | bytes | 4,096 | 32,768 | 131,072 | Flash KV of the container, over all its keys (C2 §6.6) |
| `run_slice` | ms | 2,000 | 5,000 | 10,000 | Longest time an instance may compute without calling `poll` or another call that waits. Passed: the instance is killed with exit 241 (C4 §5.4) |
| `cpu_share` | permille | 200 | 500 | 1,000 | Share of CPU over 10 s windows. Passed for two windows in a row: killed with exit 241 |
| `instructions` | count per `poll` | 2,000,000 | none | none | Interpreted modules only (WAMR instruction metering). Passed: exit 241 |

- A manifest may lower any limit, to 1 at the least, `stack` to 1,024. It may raise one up to the default of the next trust level at most; `system` may set any value. `instructions` has no default above `untrusted`, so an untrusted container may set any.
- `memory` is in bytes, not 64 KiB pages: a page is far more than a small container uses, and a host that shrinks memory (C2 §7) allocates only what the module needs. A module that may grow its memory pays in whole pages, so under the untrusted default it cannot grow at all.
- The sum of `memory` of all containers set to run at once must fit the device's container memory budget, which the firmware reports (C2 §6.9). The supervisor refuses to start a container that would pass it (C4 §6.3) rather than let the radio stacks starve.

## 9. Services

`services`: map, optional. Grants for C3. Without an entry here, a container can neither provide nor use any service except the system's discovery.

`provides`: list of maps:

| Key | Type | Rule |
|---|---|---|
| `uuid` | bytes(16) | The interface |
| `major`, `minor` | int | The version provided |
| `name` | text | Implementation name, ≤ 31 bytes, shown in discovery |
| `priority` | int | 0–255. At most 99 for `untrusted`, 199 for `trusted` |
| `tags` | list of text | ≤ 8 tags, each ≤ 15 bytes |
| `concurrency` | int | Requests the provider is given at once. Default 16 |
| `queue` | int | Requests queued beyond that. Default 64. Past it the caller gets `BUSY` |

`consumes`: list of maps:

| Key | Type | Rule |
|---|---|---|
| `uuid` | bytes(16) | The interface |
| `major` | int | The major version used |
| `min_minor` | int | Default 0 |
| `provider` | bytes(16) | Optional: the container id that must provide it. Discovery shows no other provider (C3 §6.2). Default for `untrusted`: providers of `system` or `trusted` trust only |

A provider of a UUID that the system manager reserves for its own services (C3 §7) is refused unless the container is `system`.

## 10. Arguments, configuration and assets

| Key | Type | Rule |
|---|---|---|
| `args` | list of text | ≤ 16 entries. Read with `edge:core@1.args` |
| `config` | map | Any Edge Data Model value, ≤ 2 KiB encoded. Read with `edge:core@1.config`. The goal may override it per device (C6 §4.3) without a new signature, because it is data, not authority |
| `assets` | list of maps | `{name: text ≤ 31, digest: bytes(32), size: int}`. Blobs shipped in the bundle and installed beside the module; read-only through `edge:core@1.asset_open` |
| `x` | map | Extensions. Kept, signed, and ignored by the device |

## 11. Validation

A device refuses a manifest, with the rule's number in the error it reports (C6 §5.3), when:

| Rule | The manifest… |
|---|---|
| V1 | is not valid CBOR of the Edge Data Model, is not deterministic, or is over 4 KiB or 512 values |
| V2 | has a key not defined here outside `x`, misses a required key, or has a value of the wrong type or range |
| V3 | names a `runtime_abi` this firmware does not run |
| V4 | names a `format`, `target` or `aot_version` this firmware does not run, or `xip: true` for a file that `wasm_runtime_is_xip_file` says is not |
| V5 | has `module.digest` or `size` that do not match the module bytes |
| V6 | grants a capability, a parameter or a service priority its trust level does not allow (C2 §5) |
| V7 | combines `critical` with `triggers`, `background` or `policy: never`; or uses `always` without `critical` |
| V8 | has a trigger on a pin it is not granted |
| V9 | has a limit above what §8 allows |
| V10 | was not signed by a key its trust level needs (C5 §3) |
| V11 | has a `seq` lower than the installed one, without `allow_downgrade` |
| V12 | has a `name` or `id` used by another installed container |

## 12. Example

```yaml
schema: 1
name: env-sensor
id: 7f1c2c0e-55a4-4f5e-9b1d-3e0c8a9f6b21
version: 1.4.0
seq: 14
runtime_abi: [1, 0]
module:
  digest: sha256:9a3f…
  size: 48213
  format: aot
  target: xtensa-esp32s3
  aot_version: 5
  xip: true
trust: trusted
start:
  runlevel: 3
  triggers:
    - kind: interval
      period: 5m
    - kind: gpio
      pin: 4
      level: high
restart:
  policy: on_failure
  max_failures: 3
  escalate: stop
capabilities:
  - cap: i2c
    bus: 0
    addresses: [0x76]
  - cap: gpio
    pins: [4]
    modes: [input]
  - cap: cloud
    publish: ["telemetry/env"]
  - cap: kv
    scope: rtc
    quota: 256
limits:
  memory: 16384
services:
  consumes:
    - uuid: 0b6e…   # system time service
      major: 1
config:
  sample_count: 8
  units: metric
```
