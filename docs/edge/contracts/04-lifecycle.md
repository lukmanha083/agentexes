# Contract C4 — Lifecycle

**Status:** Proposed
**Version:** lifecycle 1 (runtime ABI 1.0)
**Depends on:** C1 (start, restart, limits), C2 (stop event, handles, system calls), C3 (death), C5 (firmware validation)

This document fixes how a device boots, how images are stored, the states a container goes through and why it leaves each, what an exit code means, how the supervisor decides what runs and when the device sleeps, what survives a reboot, and what the device does when things keep failing.

As in Toit, **mechanism is native and policy is the supervisor's**. The system manager stores images, runs instances and reports exits; the supervisor, a `critical` container of `system` trust, decides everything else. If the supervisor dies the device restarts: that one rule makes the device self-healing.

---

## 0. Choices made here

| # | Choice | Section |
|---|---|---|
| L1 | **Magic-last install.** An image is valid only once the first four bytes of its header are written, and they are written last | §2 |
| L2 | **A container is a group.** A non-zero exit of any instance ends all of them with that code | §3.3 |
| L3 | **Exit codes say who ended a container**: the container, the supervisor, a quota, a trap, a violation or a watchdog. Toit cannot tell a stop from a clean exit; this can | §4 |
| L4 | **Failures are counted, backed off and escalated**, across reboots | §3.4 |
| L5 | **The supervisor is critical.** Its failure, or the system manager's, restarts the device | §1, §9 |
| L6 | **Sleep is decided in one place**, by one rule | §7 |

## 1. Boot

| Step | Who | What |
|---|---|---|
| 1 | Bootloader | Picks the OTA slot (C5 §7). Secure boot checks the firmware signature where enabled |
| 2 | Firmware | Starts the RTOS, drivers, WAMR. Reserves the **native floor** (radio stacks, TLS, the system manager): memory containers can never take. Computes the container memory budget from what is left |
| 3 | System manager | Scans the image store (§2), drops images with a bad header or digest, reads the RTC region (§8) |
| 4 | System manager | Starts the supervisor bundled in the firmware. It is not in the image store and cannot be uninstalled; it is updated with the firmware |
| 5 | Supervisor | Reads its state, decides the runlevel (§6.2) and safe mode (§9), connects (C6), validates new firmware if pending (C5 §7.3), and starts containers by their triggers (§6) |

The system manager's own failure (a panic, its task watchdog) and the supervisor's exit with any code restart the device (§9).

## 2. Image store

### 2.1 Layout

A partition of its own (on ESP-IDF of type `0x40`, the first that ESP-IDF leaves to applications, with the label `images`; a flash area on Zephyr), memory-mapped for XIP. An image takes whole flash erase units (pages of 4 KiB), in a row, and starts with a header of 64 bytes. Numbers are little-endian.

| Offset | Size | Field |
|---|---|---|
| 0 | 4 | Magic: the bytes `EDG1`. The `1` is the header version |
| 4 | 4 | CRC-32 over bytes 8–63, with the flags byte taken as `0xFF` |
| 8 | 1 | Kind: 1 = module, 2 = asset |
| 9 | 1 | Flags. Bit 1 is set while the image is staged (§2.4) and cleared when it is promoted; the other bits are ones. A flag is only ever cleared, which flash can do in place, and the CRC does not cover the byte, so clearing one leaves the header valid |
| 10 | 2 | Length of the manifest in bytes |
| 12 | 4 | Length of the module or asset in bytes |
| 16 | 16 | Container id |
| 32 | 32 | Digest (SHA-256) of the module or asset |
| 64 | … | Manifest (CBOR, ≤ 4 KiB) with its signature (COSE_Sign1), then padding to a 64-byte boundary, then the module or asset |

The lengths give the pages an image takes: the header, the padded manifest and the module, rounded up to whole pages.

### 2.2 Writing

1. `install_open` verifies the manifest's signature and rules (C1 §11) and finds a free run of pages. Free pages are erased (§2.6). It writes the header **except its magic**, which stays erased (all ones), then the manifest.
2. The module arrives in chunks; the system manager writes and hashes them as they come.
3. `install_commit` checks length and SHA-256 against the header, then writes the magic. Only then is the image valid.

The header, with its lengths and its CRC, is on flash before the first byte that the sender of the module chose. That order is what §2.6 rests on.

### 2.3 XIP

An `aot` module with `xip: true` runs in place from the mapped partition. The writer checks `wasm_runtime_is_xip_file` on the first chunk and refuses one that is not (V4 of C1). A non-XIP AOT module or a `wasm` module is loaded into RAM, which counts against the container memory budget.

### 2.4 States of an image

| State | Meaning | Next |
|---|---|---|
| `WRITING` | Pages reserved, magic not written | `INSTALLED` on commit; erased on failure or at the next boot |
| `INSTALLED` | Committed, may run | `DELETED` on uninstall |
| `STAGED` | Committed with flag bit 1: a new version of an installed container waiting for its swap (C5 §6) | `INSTALLED` when promoted (the old version becomes `DELETED`); `DELETED` when rolled back |
| `DELETED` | Magic overwritten with zeros; its pages are erased at once, and are then free | — |

At most two images of one container id exist: the installed one and one staged.

**Promotion** deletes the installed image first, then clears the staged flag of the new one. A power cut between the two leaves a staged image with no installed one beside it, which only this order produces, and which the next boot promotes.

### 2.5 Uninstall

Stops the container (§5.2, reason `uninstall`), waits for its instances to end, deletes its image, its assets and its flash KV. Its RTC KV is dropped at the next write of the RTC region.

### 2.6 After a power cut

At boot the system manager reads the store page by page. At each page it finds one of:

| The page starts with | It is | The scan |
|---|---|---|
| A header whose CRC is right and whose magic is `EDG1` | A committed image | Checks its digest, and steps over its pages |
| A header whose CRC is right and whose magic is anything else | What is left of an image: one being written (magic erased), one deleted (magic zero), or one whose magic a cut left half written | Steps over its pages and erases them |
| Bytes that are no header, not all erased | What a cut left of the write or the erase of a header | Erases the page |
| An erased page | Free | Goes on |

It then drops every image whose digest is wrong, and promotes a staged image that stands alone (§2.4).

Three rules make this safe at any byte:

1. **The magic is written last** (§2.2), so an image is committed or it is not.
2. **The pages of a dead image are erased from the last to the first.** The header, which gives the image its length, is the last to go: a cut leaves either a header the scan still steps over, or nothing.
3. **Nothing is written into a page that is not erased.**

Rules 2 and 3 are there for more than tidiness. A module is bytes its author chose, and may hold, at the start of a page, a valid header with a valid magic: an image nobody verified. The scan never looks inside a region that a header covers, and a region loses its header only after every other page of it is erased, so such bytes are never read as a header. A header whose bytes rot in flash would expose the pages after it; verifying the manifest's signature again at boot (C5 §3) closes that too, and is done when signatures are (Edge M5).

One case is left to chance. A deleted image has its magic at zero, and an erase that is cut sets bits: it could set exactly the bits of the magic and leave the rest of the header and, for an image of one page, the module as they were, and the image would be back. Nothing a module's author does makes that more likely, and it takes thirty-two bits to fall one way while thousands of others do not move; the store does not guard against it.

The store does not move images, so free pages may be in several runs and an image needs one run: an install may be refused `NO_SPACE` while as many pages are free in pieces. The supervisor reports the longest run with the free pages (C6 §5.2).

These rules are tested with a flash in memory that loses power after any number of bytes written or pages erased, in the middle of the operation or before it: after every cut the store holds what it held before the interrupted operation or what it holds after it (`crates/edge-core`).

## 3. Container states

### 3.1 States

| State | Meaning |
|---|---|
| `IDLE` | Installed, not running, waiting for a trigger |
| `STARTING` | A gid is assigned and watchers registered; the first instance is being instantiated |
| `RUNNING` | At least one instance runs |
| `STOPPING` | Asked to stop; within the grace time |
| `BACKOFF` | Failed; waiting until a restart time |
| `FAILED` | Failed past its budget with `escalate: stop`; runs again only after an install, an operator command or a reboot in safe mode clears it |
| `DISABLED` | Held off by the goal (C6 §4.3) or by the runlevel; not started by triggers |

`EXITED` is not a state: an exit moves the container to `IDLE`, `BACKOFF` or `FAILED` at once, and is recorded as an event (§3.5).

### 3.2 Transitions

| From | Event | To | Action |
|---|---|---|---|
| `IDLE` | trigger fires, runlevel allows, budget allows | `STARTING` | New gid; register for death events before instantiating (Toit's race fix) |
| `STARTING` | instance created | `RUNNING` | |
| `STARTING` | instantiation fails | as an exit with 242 (memory) or 244 (link refused) | |
| `RUNNING` | all instances exit 0 | `IDLE` | Triggers continue; `policy: always` restarts at once |
| `RUNNING` | an instance exits non-zero | (group kill, then) `BACKOFF`, `IDLE` or `FAILED` | §3.3, §3.4 |
| `RUNNING` | supervisor stop | `STOPPING` | `STOP` event with grace (§5.2) |
| `STOPPING` | all ended within grace | `IDLE` (or `DISABLED`) | Exit recorded as 240 if any instance had to be killed, else as their code |
| `STOPPING` | grace passes | `IDLE` (or `DISABLED`) | Remaining instances killed: exit 240 |
| `BACKOFF` | restart time reached | `STARTING` | |
| `BACKOFF` | trigger fires | `BACKOFF` | Ignored: the restart time stands |
| any | goal disables, runlevel drops | `STOPPING` then `DISABLED` | |
| `DISABLED` | goal enables, runlevel rises | `IDLE` | Its `boot` trigger does not fire again until the next boot |
| `FAILED` | install of a new version, operator `reset` | `IDLE` | Failure count cleared |

`start` of a container that is not `IDLE` or `DISABLED` fails with `ALREADY_IN_USE`.

### 3.3 Group rules

- A container ends when its last instance ends.
- If an instance exits with a code other than 0, the system manager kills every other instance of the group at once (exit 240 for them) and the container's exit code is the first non-zero code.
- If several instances exit with 0, the container's code is 0.

### 3.4 Failures, backoff and escalation

An exit is a **failure** if its code is not 0 and not 240. On a failure the supervisor:

1. appends the time to the container's failure list in RTC (§8), dropping entries older than `restart.window`. The list holds 8 times, which is why `restart.max_failures` is at most 7 (C1 §6);
2. if the list has more than `restart.max_failures` entries: **escalates** by `restart.escalate`: `stop` → `FAILED`; `reboot` → restart the device; `safe_mode` → restart in safe mode (§9). A `critical` container whose escalation is `stop` makes the device run without it and report it (C6 §5.3);
3. otherwise, if `policy` is `on_failure` or `always`: `BACKOFF` until `now + min(backoff × 2^(n−1), backoff_max)`, where n is the number of entries, with ±10 % random jitter; if `policy` is `never`: `IDLE`, and its next trigger starts it.

A run that lasts longer than `restart.window` without failing clears the list. A device reboot does not.

### 3.5 Lifecycle events

Every start, exit (with code and reason), escalation and state change is an event the supervisor keeps in a ring of 64 in RAM, and the last 8 failures in RTC. They are reported to the cloud (C6 §5.3).

## 4. Exit codes

| Code | Name | Set by | Failure? |
|---|---|---|---|
| 0 | clean | container | no |
| 1 | uncaught error | container (libraries map a panic or an uncaught exception to 1) | yes |
| 2–239 | application | container | yes |
| 240 | stopped | supervisor stop, or killed as a sibling of a failed instance | no |
| 241 | CPU quota | host: `run_slice`, `cpu_share` or `instructions` passed (C1 §8) | yes |
| 242 | memory quota | host: instantiation without memory, a linear memory above `limits.memory` (C2 §7), host-side memory of the instance exhausted | yes |
| 243 | trap | host: a Wasm trap (unreachable, out-of-bounds, stack overflow, division by zero). The trap kind and the call stack go with the event: the innermost function first with its offset in the code, at most five functions, each by its export name or as `f<index>` (`unreachable at f2+0x0054 < f3 < _start`) | yes |
| 244 | violation | host: a module that does not load or has no `_start` that takes and returns nothing, import refused at link, too many refused calls, an instance record missing (C2 §5.2, §8) | yes |
| 245 | watchdog | supervisor: a software watchdog of the container was late (§10) | yes |
| 246 | lost | supervisor, at boot: the container was running when the device restarted for a reason other than a clean sleep or reset | yes, unless the reset was asked for |
| 247–255 | reserved | | |

## 5. Starting, stopping, killing

### 5.1 Start

The supervisor calls `sys.start(id, reason)` with reason `trigger`, `restart`, `operator` or `service`. The system manager checks the memory budget (§6.3), instantiates with the manifest's limits, attaches the instance record, and calls `_start` on a task of its own (§5.4).

### 5.2 Stop

`sys.stop(gid, grace_ms, reason)` with reason `operator` (1), `runlevel` (2), `update` (3), `uninstall` (4), `goal` (5) or `sleep` (6); the number is what the event carries. Each instance gets a `STOP` event (C2 §4.4) with the grace time and the reason; default grace 2,000 ms, at most 10,000. After the grace the rest are killed, and so is at once an instance that cannot hear the event (C2 §4.4).

### 5.3 Ending an instance

In this order, for any cause:

1. `wasm_runtime_terminate` if it is still running; wait until its task leaves WAMR;
2. death handling of C3 §8: handles closed, listens removed, watchers told, pending callers answered;
3. instance memory and host memory freed;
4. the exit reported to the supervisor (`sys.events`).

### 5.4 Tasks and CPU

- Each instance runs on an RTOS task of its own with the container's priority: `system` above `trusted` above `untrusted`, all below the network and radio tasks.
- The host measures time between waiting calls. When `run_slice` passes, it terminates the instance (exit 241).
- `wasm_runtime_terminate` stops interpreted code at the next instruction. AOT code is stopped at the next check WAMR compiles in (function entries and loop back-edges when built with thread-manager support). P0 must measure the worst case; if it is not bounded under 100 ms, `untrusted` containers run interpreted only (README, open questions).

## 6. The supervisor's scheduling

### 6.1 Triggers

The supervisor keeps, per container, its next due time (`interval`) and the wake sources it needs (`gpio`, `touch`). At boot it fires `boot`; after an install it fires `install`; when a `cloud` message arrives for a subscribed topic of a stopped container it starts it, and the link holds the message until the container subscribes or 30 s pass.

### 6.2 Runlevels

| Runlevel | Runs | Used when |
|---|---|---|
| 0 `STOP` | Only the supervisor | Shutting down, before sleep or reset |
| 1 `CRITICAL` | Critical containers | Safe mode; firmware pending validation; offline for 3× `max_offline` (C6 §3.3); a firmware update in progress |
| 2 `PRIORITY` | Runlevel ≤ 2 | Offline for 2× `max_offline`; low battery if the goal says so |
| 3 `NORMAL` | All | Otherwise |

Lowering the runlevel stops the containers above it one at a time (reason `runlevel`). Raising it makes them `IDLE`; their `interval` triggers fire as due; `boot` triggers fire only if they have not run since this boot.

### 6.3 Memory admission

Before a start the supervisor checks that the sum of `memory` (C1 §8) plus host memory of all running containers plus the new one is within the budget the firmware reported. If not: a container with a lower runlevel number takes precedence; a start that still does not fit is postponed and reported (`QUOTA_EXCEEDED`). Nothing is ever started into the native floor: a container whose instance, with its memory allocated and what it may still grow by set aside, leaves less free than the floor is not run (exit 242).

## 7. Sleep

The supervisor deep-sleeps the device when:

- no container that is not `background` is `RUNNING`, `STARTING` or `STOPPING`, **and**
- the goal does not keep the device awake (`max_offline: 0`, C6 §4.2), **and**
- the link is not in the middle of a sync or download.

It then:

1. computes the wake time: the earliest of every `IDLE` container's next `interval`, every `BACKOFF` restart time, and the next sync (C6 §3.3); at most 24 h;
2. arms every `gpio` and `touch` trigger of containers that may run at the current runlevel;
3. stops `background` containers (reason `sleep`);
4. writes its state to RTC (§8) and marks the shutdown clean;
5. calls `sleep.deep`.

After wake, the boot of §1 runs; the supervisor finds the wake cause and fires the matching triggers, not `boot` triggers with reason `wake`. Containers with a `boot` trigger run on every wake, as Toit's do; a container that should run only at power-on checks `edge:core@1.info` for the reset reason.

## 8. What survives

| Store | Survives | Holds |
|---|---|---|
| RTC region (supervisor, ~2 KiB) | Deep sleep, soft reset | Version byte; clean-shutdown flag; safe-mode flag; boot count; per container: next due time, failure list (≤ 8 times), state if `DISABLED`/`FAILED`; last sync time; monotonic offset; firmware-clean flag |
| RTC KV of containers (≤ 256 B each) | Deep sleep, soft reset | Container data (C2 §6.6) |
| Flash KV of the supervisor | Everything but a flash erase | Goal hash, current state hash, installed versions, update checkpoint, device identity (C5 §2) |
| Flash KV of containers | Everything but uninstall | Container data |

- The RTC region has a CRC. If it does not check (power loss, first boot, a firmware change that moved it), the supervisor starts with a fresh state and counts it as a boot with unknown cause.
- Unlike Artemis, failure lists are written **at each failure**, not only at clean shutdown, so a crash loop that resets the device is still counted.

## 9. Device-level failure and safe mode

| Situation | Device does |
|---|---|
| Supervisor exits 0 | Not expected; treated as a failure |
| Supervisor exits with any code, or the system manager fails | Restart. If new firmware is pending validation: restart without validating, so the bootloader rolls back (C5 §7.3) |
| A critical container escalates with `reboot` | Restart |
| Three restarts in 10 minutes that were not asked for (counted in RTC) | Next boot in **safe mode** |
| An escalation with `safe_mode` | Next boot in safe mode |
| Hardware watchdog fires | Restart; counted as above |

**Safe mode** is a one-shot RTC flag. In safe mode the supervisor runs at runlevel 1, starts no container that is `FAILED` or that escalated within the last hour, syncs at once (C6 §3), and tries the recovery URLs if the broker cannot be reached. It clears the flag after the first successful sync; the goal then decides. A failed sync in safe mode restarts the device after a delay that doubles up to 1 h.

## 10. Watchdogs

| Layer | Who feeds | What happens when late |
|---|---|---|
| Hardware watchdog (chip), 30 s | Supervisor only, and only while every layer below is on time | Restart (§9) |
| Supervisor's own dogs: scheduler loop 10 s, link sync `max(5 × max_offline, 2 h)` | Supervisor's tasks | Supervisor exits with an error: restart |
| Container dogs (C2 §6.12) | Containers | That container is killed with exit 245 and handled as a failure (§3.4); the device goes on |
| System manager task watchdog | System manager | Restart |

A container cannot feed or reconfigure the hardware watchdog, so one container cannot keep a hung device alive or reset it, which Toit's shared watchdog allows.
