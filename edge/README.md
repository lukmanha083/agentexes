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
| 5, rest | The rest of Edge M1: the container states of C4 §3, quotas, the handle table, the call stack of a trap | |
| 6 | The host API (C2) and the supervisor (C4) | |

Measured on an ESP32 rev 3.1 without PSRAM (ESP-IDF 5.5.5, WAMR 2.4.6, fast interpreter):

| | Bytes |
|---|---|
| Free heap at boot / with Wi-Fi connected | 309,628 / 255,540 (internal) |
| WAMR runtime / one loaded module | 216 / 3,244 |
| One instance, memory shrunk (C2 §7) / with one full 64 KiB page | 9,688 / 70,576 |
| One running container's thread (native stack and Wasm stack) | about 28 KB |
| The development agent (HTTP server, announcements, log buffer) | about 19 KB |
| Free heap with Wi-Fi and the agent, no container / one small container running | about 191 KB / 155 KB |

From `edge run` to the module running takes 170 to 330 ms on a local network; stopping a container that is in a loop first adds less than 100 ms. Fifty runs in a row leave the free heap where it was. `edge install` of a module of 60 KB, written to flash and running, takes about 400 ms; reading the store at boot, 240 pages with two images, about 300 ms.

A container is started only while 48 KB of heap stay free for the radio and the agent (C4 §6.3), which on this board is three small containers at once.

Findings that shape the runtime:

- **A container's thread is made with `pthread_create`, not `std::thread`.** With the esp toolchain 1.100, every thread that Rust's standard library starts leaves 176 bytes behind for good, also an empty one that is joined. A device that starts a thread for every run of every container would run out of memory in days. A thread made by `pthread_create` or a FreeRTOS task leaves nothing.
- **Stopping a container that is in a loop needs WAMR's thread manager.** Without it `wasm_runtime_terminate` only marks the instance, and the interpreter does not look until the guest calls the host. The component WAMR ships for ESP-IDF turns the thread manager on only together with the guest pthread library, which no contract allows a guest, so the firmware has its own component file, `firmware/components/wamr/CMakeLists.txt`.

- **A container's thread has the lowest priority, on the second core.** A thread made by `pthread_create` gets priority 5 on any core. A container in a loop at that priority kept the main task from running and the board dropped off the network. Now containers hold up nothing but each other (C4 §5.4). One in a loop still keeps its core's idle task from running, so that core's idle watchdog is off; the `run_slice` quota of C1 §8 is what will end such a container.
- **An image is committed by its first four bytes, and erased from its last page to its first.** The store was reset in the middle of installs on the board, eight times: five times the half-written image was erased at boot and the old version kept, three times the swap was finished at boot. Why the order of erasing matters is in C4 §2.6.

## Layout

```
edge/
  firmware/        ESP-IDF application in Rust (esp-idf-svc), WAMR as an ESP-IDF component
  guests/hello/    the container run at boot, no_std Rust for wasm32-unknown-unknown
  guests/spin/     a container that never returns, to show that the host can stop it
  third_party/     WAMR, a git submodule pinned at the tag WAMR-2.4.6
crates/
  edge-core/       what runs anywhere: the image store, over a flash the platform supplies
  edge-proto/      the development channel as both ends see it: request signing, the announcement
  edge-cli/        the `edge` command
```

The design documents are in `docs/edge/`, as for every component. `firmware/` and the containers in `guests/` are **not members of the Cargo workspace**: each has its own `[workspace]`, lock file and lints. The firmware cannot follow the workspace's rules: it is built for `xtensa-esp32-espidf` with Espressif's toolchain and `build-std`, and every call into ESP-IDF or WAMR is `unsafe`. So that most of the code still runs under the workspace's rules and tests, the firmware is kept thin: whatever can run on a laptop (manifest validation, the data model, the container state machine, goal reconciliation) belongs in crates under `crates/`, and the firmware is glue to ESP-IDF and WAMR. `crates/edge-proto` is the first: the firmware and the `edge` command both build on it, so they cannot disagree about how a request is signed. `crates/edge-core` is the second: the image store, whose tests cut the power at every byte, which no board can do. CI for `edge/` is `.github/workflows/edge.yml`, which runs only when `edge/` or one of the two crates changes; the crates are tested with the workspace.

## Setting up

Once per machine:

```sh
git submodule update --init edge/third_party/wasm-micro-runtime
cargo install espup ldproxy espflash
espup install --targets esp32 --toolchain-version 1.100.0.0   # writes ~/export-esp.sh
```

In every shell that builds the firmware, load the toolchain's environment: `. ~/export-esp.sh` in bash or zsh. In fish, which cannot source that file, a function that reads it and sets the same variables does it. ESP-IDF itself (5.5) is downloaded into `~/.espressif` by the first build, which takes several minutes.

Development Wi-Fi credentials and the pairing token go in `firmware/dev.local.toml`, which git ignores. Without an `ssid` the firmware runs with no network; without a `token` it does not start the development agent. They are compiled into the image, so a development image must not leave the bench. Provisioning and `edge pair` (C5 §8.1, `edgecfg`) replace this.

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

`edge run` stops the module it ran before, starts this one in its place and prints what it logs until it ends; its exit code is the container's (C4 §4: 0, 243 for a trap, 240 when stopped). Nothing of it is left after a restart.

```sh
edge install target/wasm32-unknown-unknown/release/spin.wasm    # as `spin`; --name gives another
edge ps                                         # name=spin state=running run=3 installed=yes …
edge stop spin && edge start spin
edge uninstall spin
```

`edge install` writes the module to the image store and starts it, and the device starts it again at every boot. Installing under a name that is taken replaces that container: the new module is stored while the old one still runs, and if the new one does not start it is deleted and the old one runs again. The other commands are `scan`, `info` and `logs`; `edge --help` lists the options. A module is at most 64 KiB for now, because the device holds a request in RAM, and must export `_start`.

A board flashed before the image store existed needs one flash over USB, for the partition table; after that the firmware finds the store empty or as it left it.

**Which device.** A device broadcasts who it is to UDP port 1990 every 2 s, and `edge` uses the one device it hears. A firewall on the developer's computer usually drops these: either allow them (with ufw, `sudo ufw allow 1990/udp`), or name the device with `--device <address>` or `EDGE_DEVICE`. The firmware logs its address at boot.

**Which token.** `edge` signs every request with the token of the device (C5 §8.3). It reads it from `--token-file`, from `EDGE_TOKEN`, or from `dev.local.toml` in the current directory or in `edge/firmware/`.

What this first part does not do yet, against C5 §8: the token comes from `dev.local.toml` and not from `edge pair`; a pushed module is not signed with a developer key, so the token alone decides who may run code; discovery is the broadcast without mDNS; logs are polled, not streamed; a module is pushed without a manifest, so an installed container has a name and nothing else, and every one starts at boot; and there is no `firmware` or `state` request. A request is signed, not encrypted: anyone on the network can read a module and its logs.

## Writing a container

Until step 5 the host offers one function, `edge.log(ptr, len)`: a stand-in for `edge:log@1` `write(level, ptr, len)` of contract C2 §6.3, which replaces it.

A container is a Wasm module that imports only from the module `edge` and exports `_start`, its entry (C2 §2). On a device without PSRAM it must let the host shrink its memory (C2 §7): no `memory.grow`, one page declared, a small stack, and `__heap_base` and `__data_end` exported. `guests/hello/.cargo/config.toml` has the flags for Rust.
