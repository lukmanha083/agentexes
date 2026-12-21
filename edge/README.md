# edge — Wasm containers on microcontrollers

The device side of agentexes: firmware for small devices (ESP32 first, Zephyr later) that runs sandboxed WebAssembly containers in [WAMR](https://github.com/bytecodealliance/wasm-micro-runtime), on the model of Toit's containers, services and supervisor, and that reports to RAVM in the cloud as a fleet. The design is in [`docs/edge/contracts/`](../docs/edge/contracts/README.md) (C1 manifest, C2 host API, C3 service IPC, C4 lifecycle, C5 deployment and OTA, C6 cloud link); the research it rests on is [`docs/edge/research.md`](../docs/edge/research.md).

## Status

| Step | What | State |
|---|---|---|
| 2 | Toolchain; the flash loop on a real ESP32 | Done |
| 3a | Wi-Fi from development credentials; its cost in RAM | Done |
| 3b | WAMR in the firmware: one embedded module, two instances side by side, `edge.log` as the only host call | Done |
| 4 | Development agent: a container pushed over Wi-Fi and run (`edge run`) | Next |
| 5 | A slice of the host API (C2) and the supervisor (C4) | |

Measured on an ESP32 rev 3.1 without PSRAM (ESP-IDF 5.5.5, WAMR 2.4.6, fast interpreter):

| | Bytes |
|---|---|
| Free heap at boot / with Wi-Fi connected | 309,628 / 255,540 (internal) |
| WAMR runtime / one loaded module | 216 / 3,244 |
| One instance, memory shrunk (C2 §7) / with one full 64 KiB page | 9,688 / 70,576 |
| One running container's thread (native stack and Wasm stack) | about 28 KB |

## Layout

```
edge/
  firmware/        ESP-IDF application in Rust (esp-idf-svc), WAMR as an ESP-IDF component
  guests/hello/    the test container, no_std Rust for wasm32-unknown-unknown
  third_party/     WAMR, a git submodule pinned at the tag WAMR-2.4.6
```

The design documents are in `docs/edge/`, as for every component. `firmware/` and `guests/hello/` are **not members of the Cargo workspace**: each has its own `[workspace]`, lock file and lints. The firmware cannot follow the workspace's rules: it is built for `xtensa-esp32-espidf` with Espressif's toolchain and `build-std`, and every call into ESP-IDF or WAMR is `unsafe`. So that most of the code still runs under the workspace's rules and tests, the firmware is kept thin: whatever can run on a laptop (manifest validation, the data model, the container state machine, goal reconciliation) belongs in crates under `crates/`, and the firmware is glue to ESP-IDF and WAMR. CI for `edge/` is `.github/workflows/edge.yml`, which runs only when `edge/` changes.

## Setting up

Once per machine:

```sh
git submodule update --init edge/third_party/wasm-micro-runtime
cargo install espup ldproxy espflash
espup install --targets esp32 --toolchain-version 1.100.0.0   # writes ~/export-esp.sh
```

In every shell that builds the firmware, load the toolchain's environment: `. ~/export-esp.sh` in bash or zsh. In fish, which cannot source that file, a function that reads it and sets the same variables does it. ESP-IDF itself (5.5) is downloaded into `~/.espressif` by the first build, which takes several minutes.

Development Wi-Fi credentials go in `firmware/wifi.local.toml`, which git ignores; without it the firmware runs with no network. They are compiled into the image, so a development image must not leave the bench. Provisioning (C5, `edgecfg`) replaces this.

```toml
ssid = "network-name"
password = "…"
```

## Building and flashing

```sh
cd edge/guests/hello && cargo build --release   # the container that the firmware embeds
cd ../../firmware && cargo run --release        # build, flash, then the serial monitor
```

`cargo run` uses `firmware/flash.sh` as its runner: `espflash` makes one merged image and `esptool` (through `uvx`) writes it at 115200 baud, then `espflash monitor` shows the log. `espflash` alone could not flash the first board (its stub flasher timed out, and without it the write failed at the end). The port is `ESPPORT`, default `/dev/ttyUSB0`, and the user needs to be in the group that owns it (`uucp` on Arch, `dialout` on Debian). If a write fails, run it again; a flaky USB cable is the usual cause.

A board must never have its security eFuses (secure boot, flash encryption) burned during development: that cannot be undone.

## Writing a container

Until step 5 the host offers one function, `edge.log(ptr, len)`: a stand-in for `edge:log@1` `write(level, ptr, len)` of contract C2 §6.3, which replaces it.

A container is a Wasm module that imports only from the module `edge` and exports its entry points. On a device without PSRAM it must let the host shrink its memory (C2 §7): no `memory.grow`, one page declared, a small stack, and `__heap_base` and `__data_end` exported. `guests/hello/.cargo/config.toml` has the flags for Rust.
