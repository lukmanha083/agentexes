# edge — Wasm containers on microcontrollers

The device side of agentexes: firmware for small devices (ESP32 first, Zephyr later) that runs sandboxed WebAssembly containers in [WAMR](https://github.com/bytecodealliance/wasm-micro-runtime), on the model of Toit's containers, services and supervisor, and that reports to RAVM in the cloud as a fleet. The design is in [`docs/edge/contracts/`](../docs/edge/contracts/README.md) (C1 manifest, C2 host API, C3 service IPC, C4 lifecycle, C5 deployment and OTA, C6 cloud link); the research it rests on is [`docs/edge/research.md`](../docs/edge/research.md).

## Status

| Step | What | State |
|---|---|---|
| 2 | Toolchain; the flash loop on a real ESP32 | Done |
| 3a | Wi-Fi from development credentials; its cost in RAM | Done |
| 3b | WAMR in the firmware: one embedded module, two instances side by side, `edge.log` as the only host call | Done |
| 4 | Development agent, first part (Edge M4): `edge run` pushes a module over Wi-Fi in place of the one running, also one in a loop, and prints its logs; every request signed | Done |
| 5 | The image store, first part of Edge M1 (C4 §2): `edge install` writes a module to flash, where it survives a power cut at any byte, and the installed containers start at every boot, several at once | Done |
| 4, rest | `edge pair` over USB, mDNS, `edge watch`, a log stream, signed modules (C5 §3) | |
| 5, rest | The rest of Edge M1: the first host calls of C2 (`edge:core@1` `abi`, `poll`, `exit`, `close`; `edge:time@1` `monotonic_us`, `timer`, `delay_us`; `edge:log@1` `write`), the handle table, the limits on memory, handles and compute time, a stop with a grace time, `edge_on_stop`, the exit codes of C4 §4 and the call stack of a trap | Done |
| 6 | Manifests, first part of Edge M2 (C1): a container is pushed with a manifest, which the device checks against every rule of C1 §11 it can check without signatures, stores with the image, and enforces: its name and identity, its limits, and whether a boot or its install starts it | Done |
| 7 | Capabilities and more of the host API, second part of Edge M2 (C2 §5, §6): a module may import only what its manifest grants, and each call is checked against the grant; `self`, `args`, `config` and `info` of `edge:core@1`, `edge:random@1`, the key-value store of `edge:kv@1` in flash, and the pins of `edge:gpio@1` with `PIN` events | Done |
| 7, messages | Messages and services, third part of Edge M2 (C3 §3, §6, §8; `edge:ipc@1`): a container sends bytes to another, which the host copies into a bounded mailbox and stamps with the sender; a container listens for a service its manifest `provides`, and one that `consumes` it finds it by discovery; an `OPEN` is checked against both manifests; when a container ends, those that watched it are told and its unanswered calls are answered for it | Done |
| 7, services | Fourth part of Edge M2: the system manager is pid 1 and provides the first services of the system (C3 §7: time, containers, network); a stopped provider with a `service` trigger is started when a container looks for its service (C3 §6.4); a provider takes the requests its `concurrency` and `queue` have room for; `sdk`, a Rust library for containers with the host calls and the service frames of C3 §4 and §5, and two containers that use it | Done |
| 7, rest | The buses of C2 (`i2c`, `spi`, `uart`, `adc`, `pwm`), the network, the services `edge-sys-cloud` and `edge-sys-mqtt` (with Edge M5), `spawn` | |
| 8 | The supervisor (C4 §3: states, triggers, restarts, backoff) | |

Measured on an ESP32 rev 3.1 without PSRAM (ESP-IDF 5.5.5, WAMR 2.4.6, fast interpreter):

| | Bytes |
|---|---|
| Free heap at boot / with Wi-Fi connected | 309,628 / 255,540 (internal) |
| WAMR runtime / one loaded module | 216 / 3,244 |
| One instance, memory shrunk (C2 §7) / with one full 64 KiB page | 9,688 / 70,576 |
| One running container's thread (native stack and Wasm stack) | about 28 KB |
| One small container running, all of it (the timer container, 666 bytes of module) | about 39 KB |
| Native stack a container's thread used at most, of its 16 KiB | about 3 KB |
| The development agent (HTTP server, announcements, log buffer) | about 19 KB |
| Free heap with Wi-Fi and the agent, no container / one small container running | about 191 KB / 155 KB |

From `edge run` to the module running takes 170 to 330 ms on a local network; stopping a container that is in a loop first adds less than 100 ms. Fifty runs in a row leave the free heap where it was. `edge install` of a module of 60 KB, written to flash and running, takes about 400 ms; reading the store at boot, 240 pages with two images, about 300 ms.

A container that waits in `poll` ends 50 to 120 ms after `edge stop`, as seen from the laptop; one without an event loop that exports `edge_on_stop` and calls the host every 100 ms, 260 to 360 ms after it; one that hears the stop and does not end is killed when its 2,000 ms of grace are over; one in a loop is ended by the host 2,026 ms after it started, its `run_slice` being 2,000. A `poll` with a timeout of 1,500 ms returns after 1,520; `delay_us` of 100 ms takes 109, of 500 µs takes 600. Fifty runs of containers that trap or leave handles open, next to one that keeps running, leave the free heap within about 2 KB of where it was.

A container is started only while 60 KB of heap stay free for the radio, the agent and a sync of the cloud link (C4 §6.3), which on this board is two small containers at once.

Findings that shape the runtime:

- **A container's thread is made with `pthread_create`, not `std::thread`.** With the esp toolchain 1.100, every thread that Rust's standard library starts leaves 176 bytes behind for good, also an empty one that is joined. A device that starts a thread for every run of every container would run out of memory in days. A thread made by `pthread_create` or a FreeRTOS task leaves nothing.
- **WAMR's allocator for ESP-IDF loses a block's content when the block moves.** Its `os_realloc` (WAMR 2.4.6, `espidf_malloc.c`) keeps a block 8-byte aligned with 4 or 8 bytes before it, and does not see that the moved block may need the other number: the content is then 4 bytes off. The loader grows its block stack that way for a function with more than eight nested blocks. Such a module, the timer container was the first, sometimes failed to load ("br_table targets must all use same result type") and sometimes loaded and corrupted the heap, which restarted the board. The firmware's WAMR component builds `firmware/components/wamr/edge_malloc.c` in its place. Not yet reported upstream.
- **WAMR's thread manager cuts a guest's stack into five.** One part for the instance and four for threads it might start, so a container with 8 KiB of stack had 1.6, and one with less than 1.3 KiB was refused as out of memory. `WASM_ENABLE_HEAP_AUX_STACK_ALLOCATION` turns the split off; no contract lets a guest start a thread.
- **A pointer argument is checked by the host function, not by WAMR's signature.** With `*~` in a native's signature WAMR checks the pointer itself and traps the guest when it is bad; C2 §2.3 has the call fail with `INVALID_ARGUMENT` instead.
- **Stopping a container that is in a loop needs WAMR's thread manager.** Without it `wasm_runtime_terminate` only marks the instance, and the interpreter does not look until the guest calls the host. The component WAMR ships for ESP-IDF turns the thread manager on only together with the guest pthread library, which no contract allows a guest, so the firmware has its own component file, `firmware/components/wamr/CMakeLists.txt`.

- **A container's thread has the lowest priority, on the second core.** A thread made by `pthread_create` gets priority 5 on any core. A container in a loop at that priority kept the main task from running and the board dropped off the network. Now containers hold up nothing but each other (C4 §5.4). One in a loop still keeps its core's idle task from running, so that core's idle watchdog is off; the `run_slice` quota of C1 §8 is what will end such a container.
- **An image is committed by its first four bytes, and erased from its last page to its first.** The store was reset in the middle of installs on the board, eight times: five times the half-written image was erased at boot and the old version kept, three times the swap was finished at boot. Why the order of erasing matters is in C4 §2.6.

## Layout

```
edge/
  firmware/        ESP-IDF application in Rust (esp-idf-svc), WAMR as an ESP-IDF component
  guests/hello/    the container run at boot, no_std Rust for wasm32-unknown-unknown
  guests/spin/     a container that never returns, to show that the host ends it
  guests/tick/     a container that keeps running: a timer, the event loop, an orderly end when stopped
  guests/blink/    a container that uses what its manifest grants: a pin it drives, a store that outlives it
  guests/env/      a container that provides a service, started when another looks for it
  guests/reader/   a container that uses services: the one of `env`, and those of the system manager
  guests/climate/  a container that sends readings to the cloud, a batch each minute
  sdk/             the library for containers in Rust: host calls, events, messages, service frames
  third_party/     WAMR, a git submodule pinned at the tag WAMR-2.4.6
crates/
  edge-core/       what runs anywhere: the image store, over a flash the platform supplies;
                   the manifest and the data model it is written in; a running container's record
  edge-proto/      the development channel as both ends see it: request signing, the announcement
  edge-cli/        the `edge` command
```

The design documents are in `docs/edge/`, as for every component. `firmware/` and the containers in `guests/` are **not members of the Cargo workspace**: each has its own `[workspace]`, lock file and lints. The firmware cannot follow the workspace's rules: it is built for `xtensa-esp32-espidf` with Espressif's toolchain and `build-std`, and every call into ESP-IDF or WAMR is `unsafe`. So that most of the code still runs under the workspace's rules and tests, the firmware is kept thin: whatever can run on a laptop (manifest validation, the data model, the container state machine, goal reconciliation) belongs in crates under `crates/`, and the firmware is glue to ESP-IDF and WAMR. `crates/edge-proto` is the first: the firmware and the `edge` command both build on it, so they cannot disagree about how a request is signed. `crates/edge-core` is the second: the image store, whose tests cut the power at every byte, which no board can do, and what the host keeps of a running container (its handles, timers, pending events and compute time), which the firmware only wraps in host calls. CI for `edge/` is `.github/workflows/edge.yml`, which runs only when `edge/` or one of the two crates changes; the crates are tested with the workspace.

## Setting up

Once per machine:

```sh
git submodule update --init edge/third_party/wasm-micro-runtime
cargo install espup ldproxy espflash
espup install --targets esp32 --toolchain-version 1.100.0.0   # writes ~/export-esp.sh
```

In every shell that builds the firmware, load the toolchain's environment: `. ~/export-esp.sh` in bash or zsh. In fish, which cannot source that file, a function that reads it and sets the same variables does it. ESP-IDF itself (5.5) is downloaded into `~/.espressif` by the first build, which takes several minutes.

Development Wi-Fi credentials and the pairing token go in `firmware/dev.local.toml`, which git ignores. Without an `ssid` the firmware runs with no network; without a `token` it does not start the development agent. They are compiled into the image, so a development image must not leave the bench. Provisioning and `edge pair` (C5 §8.1, `edgecfg`) replace this.

For the link to the cloud (`docs/edge/device-link.md`) the same file has `gateway`, the address of a sync (`https://…/v1/link`), `gateway_key`, the server's public key (64 digits of hex), `device`, the device's id (32), and, for a certificate that is not a public one, `gateway_certificate`, the path of its PEM file. Without a `gateway` there is no link, and `publish` answers `NOT_SUPPORTED`. The public key of the device, to be registered with the gateway, is in the log at the start and in the agent's `/v1/info` as `link_key`.

```toml
ssid = "network-name"
password = "…"
# 64 hexadecimal digits: openssl rand -hex 32
token = "…"
```

## Building and flashing

```sh
cd edge/guests/hello && cargo build --release   # the container that the firmware runs at boot
cd ../../firmware && cargo run --release        # build, flash, then the serial monitor
```

`cargo run` uses `firmware/flash.sh` as its runner: `espflash` makes one merged image, with the partition table of `firmware/partitions.csv`, and `esptool` (through `uvx`) writes it at 115200 baud, then `espflash monitor` shows the log. `espflash` alone could not flash the first board (its stub flasher timed out, and without it the write failed at the end). The port is `ESPPORT`, default `/dev/ttyUSB0`, and the user needs to be in the group that owns it (`uucp` on Arch, `dialout` on Debian). If a write fails, run it again; a flaky USB cable is the usual cause.

A board must never have its security eFuses (secure boot, flash encryption) burned during development: that cannot be undone.

## Running a container over Wi-Fi

The firmware serves the development channel of contract C5 §8 on port 9000, and `edge` is its command line:

```sh
cargo install --path crates/edge-cli            # or: cargo run -p edge-cli --
cd edge/guests/spin && cargo build --release
edge run target/wasm32-unknown-unknown/release/spin.wasm --detach
edge ps                                         # name=run state=running run=2
edge run ../hello/target/wasm32-unknown-unknown/release/hello.wasm
```

`edge run` stops the module it ran before, starts this one in its place and prints what it logs until it ends; its exit code is the container's (C4 §4: 0, what the container gave to `exit`, 240 when stopped, 241 when it computed for 2 s without waiting, 243 for a trap, with its call stack in the log). Nothing of it is left after a restart.

```sh
edge install target/wasm32-unknown-unknown/release/spin.wasm    # as `spin`; --name gives another
edge ps                                         # name=spin state=running run=3 installed=yes …
edge stop spin && edge start spin
edge uninstall spin
```

`edge install` writes the module to the image store and starts it, and the device starts it again at every boot. Installing under a name that is taken replaces that container: the new module is stored while the old one still runs, and if the new one does not start it is deleted and the old one runs again. The other commands are `scan`, `info` and `logs`; `edge --help` lists the options. A module is at most 64 KiB for now, because the device holds a request in RAM, and must export `_start`.

A board flashed before the image store existed needs one flash over USB, for the partition table; after that the firmware finds the store empty or as it left it.

**Manifests.** A container is pushed with a manifest (C1): its name and identity, its trust level, its limits, when it starts and what it may use. Without `--manifest`, `edge` makes the least one: untrusted, every default, named after the file, started at boot and at install. One written by hand is JSON, with times and sizes in units; `guests/tick/manifest.json` is an example:

```json
{
  "name": "tick",
  "id": "5d0c6a52-8f0e-4c1b-9a37-2e4f1b7c9d10",
  "version": "0.1.0",
  "seq": 1,
  "trust": "untrusted",
  "start": { "triggers": [ { "kind": "boot" }, { "kind": "install" } ] },
  "limits": { "memory": "12KiB", "stack": "8KiB", "handles": 2, "run_slice": "500ms" }
}
```

```sh
cd edge/guests/tick && cargo build --release
edge check target/wasm32-unknown-unknown/release/tick.wasm --manifest manifest.json     # what would be pushed, or why not; asks no device
edge install target/wasm32-unknown-unknown/release/tick.wasm --manifest manifest.json
edge ps     # name=tick state=running run=2 installed=yes version=0.1.0 seq=1 trust=untrusted …
```

The same reader checks a manifest in `edge` and on the device (`crates/edge-core`), and a refusal names the rule of C1 §11:

```
V9: `limits.memory` is 1048576, over the 65536 a container of trust `untrusted` may ask for
```

What the device enforces of a manifest today: the name and identity (a second container of a name, or a second name for an identity, is refused, as is a `seq` lower than the installed one's); the limits on memory, stack, handles and compute time; and the `boot` and `install` triggers, so a container with neither is stored and started by `edge start` only. What it reads and checks and does not act on yet: the other triggers and the restart policy, which are the supervisor's; the capabilities the host has no import module for yet; services and assets. YAML is not read yet, only JSON. A container installed by firmware from before manifests is listed with `manifest=unread` and does not start: install it again.

**Which device.** A device broadcasts who it is to UDP port 1990 every 2 s, and `edge` uses the one device it hears. A firewall on the developer's computer usually drops these: either allow them (with ufw, `sudo ufw allow 1990/udp`), or name the device with `--device <address>` or `EDGE_DEVICE`. The firmware logs its address at boot.

**Which token.** `edge` signs every request with the token of the device (C5 §8.3). It reads it from `--token-file`, from `EDGE_TOKEN`, or from `dev.local.toml` in the current directory or in `edge/firmware/`.

What this first part does not do yet, against C5 §8: the token comes from `dev.local.toml` and not from `edge pair`; a pushed module is not signed with a developer key, so the token alone decides who may run code; discovery is the broadcast without mDNS; logs are polled, not streamed; a manifest is not signed either, and the token stands in for its signature (so it may say `trusted`, and never `system`); and there is no `firmware` or `state` request. A request is signed, not encrypted: anyone on the network can read a module and its logs.

## Writing a container

The host offers these functions of contract C2:

| Import module | Functions | Needs in the manifest |
|---|---|---|
| `edge:core@1` | `abi`, `poll`, `exit`, `close`, `self`, `args`, `config`, `info` | nothing |
| `edge:time@1` | `monotonic_us`, `timer`, `delay_us`; `wall_ms` answers `NOT_SUPPORTED` until the device learns the time | nothing |
| `edge:log@1` | `write` | nothing |
| `edge:random@1` | `fill` | nothing |
| `edge:kv@1` | `open`, `get`, `set`, `delete`, `keys` | the capability `kv` with `scope: flash` |
| `edge:gpio@1` | `open`, `set`, `get`, `watch` | the capability `gpio` with the pin and the mode |
| `edge:ipc@1` | `send`, `recv`, `listen`, `unlisten`, `discover`, `watch` | `services.provides` to listen, `services.consumes` to discover and to open |

`guests/tick` uses the first as a container that keeps running does: it sets a timer, waits in `poll`, and returns when it gets a `STOP` event. `guests/blink` uses a pin and the store, which its `manifest.json` grants:

```json
"trust": "trusted",
"capabilities": [
  { "cap": "gpio", "pins": [2], "modes": ["output"] },
  { "cap": "kv", "scope": "flash", "quota": "64B" }
]
```

```sh
cd edge/guests/blink && cargo build --release
edge install target/wasm32-unknown-unknown/release/blink.wasm --manifest manifest.json
edge logs     # blink: start 1; and start 2 after `edge stop blink` and `edge start blink`
```

**What is checked, and when.** A module that imports a function of `edge:kv@1` without the capability `kv` in its manifest is refused when it is pushed, and by `edge check` before that (`V6: its module imports \`edge:kv\`, and the manifest does not grant the capability \`kv\``). A call that the grant does not cover, a pin that is not listed or a mode that is not, fails with `PERMISSION_DENIED` (-1); the 101st such call in a minute ends the container with exit 244. Which pins an untrusted container may have, the goal of the device will say (C6 §4.2): until there is one it may have none, and a container that uses pins is `trusted`.

**The key-value store** is the container's own: it is found by the container's identity, so no container names another's keys, and it stays over restarts, a reboot and a new version, and goes when the container is uninstalled. That of a container that was only run goes with the next `edge run` of another or the next boot. A key has 1 to 31 bytes of UTF-8, a value up to 1,024 bytes, and all of a container's keys and values together at most its `quota` (or `limits.kv_bytes`); a `set` is whole or not there after a power cut. The stores are in the NVS partition of the firmware, of 24 KiB, which they share with the Wi-Fi settings: all containers together have some 10 KiB until the flash layout gives them a partition of their own, and a `set` that finds it full fails with `NO_SPACE`. The store in RTC memory (`scope: rtc`) comes with deep sleep.

**Pins.** A pin is one container's at a time (`ALREADY_IN_USE` for the next), and is no longer driven, and free, when its handle is closed or the container ends for any reason. No container gets the pins of the console (1, 3) or of the flash chip (6 to 11), and pins 34 to 39 only read. A pin that drives is read as well, so `get` says what is on it. `watch` makes the edges of a pin `PIN` events of `poll`; on the board an edge woke a container that waited in `poll` in 0.4 to 1.3 ms. The firmware itself drives no pin: the LED that earlier firmware blinked is a container's now, as `guests/blink` shows. Edges between two `poll`s are one event, with the level after the last; a pulse shorter than the interrupt takes to read the pin is not seen.

A module that imports anything else is refused when it is pushed. That includes a container built for the stand-in `edge.log` of earlier firmware: one that is still installed stays in the store and no longer starts, until it is rebuilt for `edge:log@1` and installed again.

A container without a manifest of its own has the limits of the `untrusted` trust level: 16 KiB of linear memory, 8 KiB of stack, 16 handles, and 2 s of computing between two calls that wait (`poll`, `delay_us`). The memory limit is on what a module may grow to, so one that contains `memory.grow` is refused unless its declared maximum is within the limit: the host does not hold back a single `memory.grow` yet, which C2 §7 asks for and a larger limit will need. A container without an event loop hears a stop through `edge_on_stop`, if it exports that function: the host calls it as the next host call of the container returns, 100 ms after the stop or later. One that neither calls `poll` nor exports it cannot be asked and is killed instead (C2 §4.4).

A container is a Wasm module that imports only these and exports `_start`, its entry (C2 §2). On a device without PSRAM it must let the host shrink its memory (C2 §7): no `memory.grow`, one page declared, a small stack, and `__heap_base` and `__data_end` exported. `guests/hello/.cargo/config.toml` has the flags for Rust.

### Messages and services

Containers share no memory; they send each other messages (contract C3). The address is a pid, which is the number of the run (`edge ps`); pid 1 is the system manager.

- `send(pid, type, ptr, len)` copies the bytes into the mailbox of `pid`. Types 64 and up are an application's own; 3, 4, 5 and 7 are the RPC frames of C3 §4. The receiver gets a `MESSAGE` event from `poll` (kind 1, with the length and the sender's pid) and reads the message with `recv(buf, cap, info)`, which also writes 12 bytes: the pid and the gid of the sender, and the type. The host writes these, so a receiver can trust them.
- A mailbox holds what the manifest's `limits` say (`mailbox_count`, `mailbox_bytes`, and `message_bytes` for one message). A send to a full one answers `BUSY` (-17), and nothing is queued. So does a send when the device's free memory is near its floor.
- A container that provides a service says so in its manifest and calls `listen`; one that uses it names it under `consumes` and calls `discover`, which lists the providers it may use, the one of the highest priority first:

```json
"services": {
  "provides": [ { "uuid": "0b6e…", "major": 1, "minor": 2, "name": "env", "priority": 10 } ],
  "consumes": [ { "uuid": "0b6e…", "major": 1 } ]
}
```

- An `OPEN` request (procedure 300) is refused with `PERMISSION_DENIED` unless the sender `consumes` the service and the receiver listens for it, whoever gave the sender the pid.
- An `untrusted` container may send only to pid 1, to a pid that discovery gave it, and to a pid that wrote to it.
- `watch(pid)` asks for a `TERMINATED` message (type 0, `[pid, gid, exit_code]`, from pid 1) when `pid` ends. A request that the container which ended had not answered is answered by the host, from its pid: `[id, true, 8, "provider ended"]`.
- A `TRACE` message (type 2, `[level, text]`) to pid 1 is a line of the log. Its other messages are requests to the system manager's services, below.

- A provider with requests unanswered up to the `concurrency` plus the `queue` of its `provides` entries takes no more: the send answers `BUSY`.
- A container with a `service` trigger need not run: when another looks for its service and finds no provider, the device starts it, and the next `discover` finds it. `edge logs` shows `demanded`, or `not-started` with the reason.

The system manager provides services of its own at pid 1, with the UUIDs of 16 ASCII bytes below, version 1.0. Any container may name them under `consumes`.

| Service | UUID | Methods |
|---|---|---|
| time | `edge-sys-time` and three zero bytes | 10 `now`: `[wall_ms or null, monotonic_us]`; 11 `synced`: whether the time of day is known (not yet) |
| containers | `edge-sys-contain` | 10 `list`: `[name, state, run or null, exit code or null, installed]` for each |
| network | `edge-sys-network` | 10 `status`: `[connected, address or null]` |

### The library for containers in Rust

`sdk` (crate `edge-sdk`, `no_std`, no allocator) has the host calls with Rust types, the events of `poll`, a CBOR reader and writer over buffers, and the service frames: `rpc::Client` opens a service and calls its methods, `rpc::Provider` answers them.

```rust
let mut sensor = Client::open(&SENSOR, 1, 0, &mut buf, 1000)?;
let mut reading = sensor.invoke(10, |args| { args.array(0); }, &mut buf, 1000)?;
```

`guests/env` provides a pretend sensor and is started on demand; `guests/reader` reads it every two seconds and asks the system manager about the device first. Build both, then install them and watch `edge logs`, all from `edge/`:

```sh
(cd guests/env && cargo build --release)
(cd guests/reader && cargo build --release)
edge install guests/env/target/wasm32-unknown-unknown/release/env.wasm --manifest guests/env/manifest.json
edge install guests/reader/target/wasm32-unknown-unknown/release/reader.wasm --manifest guests/reader/manifest.json
```

Things to know:

- A container must read a message after its `MESSAGE` event: the next one is not announced before. `Client` reads the mailbox while it waits for a reply and drops what is not the reply, and the timer and pin events of that time.
- `core::fmt` (`write!`, `{:?}`) makes a module several times larger, and the device keeps the code of a running module in memory in a form about three times its size. `edge_sdk::line("…").num(n).info()` logs without it. `reader` is about 10 KB and takes about 75 KB of memory while it runs; `tick`, at 0.5 KB, takes about 39 KB.
- This board runs two such containers beside each other, not three: `edge stop tick` before trying the pair.

Not built yet: the services `edge-sys-cloud` and `edge-sys-mqtt` (with the cloud link, Edge M5), `start` and `stop` of `edge-sys-containers`, and `spawn`.
