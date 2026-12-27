# Contract C2 — Host API

**Status:** Proposed
**Version:** host ABI 1 (runtime ABI 1.0)
**Depends on:** C1 (grants and limits), C3 (messages, services), C4 (exit codes, stop)

A container reaches the device only through the functions it imports. This document says which import modules exist, the signature and meaning of every function in them, how bytes and handles cross, how a container waits, and how the host checks each call against the manifest. A guest library (C, Rust, Zig, TinyGo) can be written from it, and so can the native side.

---

## 0. Choices made here

| # | Choice | Section |
|---|---|---|
| A1 | **Plain Wasm imports with integer arguments**, grouped in versioned import modules named `edge:<cap>@<n>`. No component model on device in v1; the interfaces are also written in WIT (Appendix A) so that guest stubs are generated and a later move is not a redesign | §1, App. A |
| A2 | **Capabilities are checked twice**: at load, by the import modules a module names; at each call, by its parameters | §5 |
| A3 | **Handles are generation-tagged indices** into a per-instance table, never pointers | §3 |
| A4 | **One way to wait: `poll`.** Every function returns at once, with `WOULD_BLOCK` if it would wait; readiness, messages, timers and stop requests arrive as events. A guest's async runtime is built on it. The one exception is `edge:time@1.delay_us`, a short bounded wait that synchronous drivers need (§6.2) | §4 |
| A5 | **The host never trusts a guest pointer.** Every (pointer, length) is checked against the caller's linear memory before use, and copied | §2.3 |
| A6 | **System capabilities are never granted below `system` trust** | §5.3 |
| A7 | **Sensor drivers are guest code; timing is native.** A driver for a sensor (registers, conversion) is a library in the container, over the bus modules. What needs microsecond timing, DMA or fast interrupts is a native module that takes or gives whole buffers | §6.8, §6.13, App. B |
| A8 | **Rust drivers come from `embedded-hal`.** The bus modules carry the transactions `embedded-hal` 1.0 needs, so existing driver crates compile to a container unchanged | §6.8, App. B |

## 1. Module rules

A module run as a container:

- imports only from modules named in §6 and from `wasi_snapshot_preview1` (the subset of §9). Any other import refuses the module at load (V4 of C1);
- exports its memory as `memory`, and `_start` (no arguments, no results) as its entry, the WASI command convention, so that standard toolchains build it unchanged;
- may export `edge_on_stop` (no arguments): called in place of delivering a STOP event when the guest has no event loop (§4.4);
- has one memory and does not import a memory or a table;
- uses no proposal beyond the WebAssembly 2.0 core, except those the firmware lists in `edge:core@1.info` (`bulk-memory`, `mutable-globals`, `sign-ext`, `multi-value` are always present).

`_start` returning is exit 0. A trap is exit 243 (C4 §4).

## 2. Calling convention

### 2.1 Types

| Notation | Wasm type | Meaning |
|---|---|---|
| `ptr`, `len`, `cap` | `i32` | An address in the caller's memory, a byte length, a buffer's capacity (unsigned) |
| `h` | `i32` | A handle (§3) |
| `u32`, `i32` | `i32` | Integers as named |
| `i64`, `ms64` | `i64` | 64-bit integers; times |
| `status` | `i32` | Result of §2.2 |

### 2.2 Results

Every function returns `status`:

- `≥ 0`: success. The value is a count, a length or a handle, as the function says; `0` when there is nothing to say.
- `< 0`: the negated error code of the shared table (README). `-6` is `WOULD_BLOCK`.

A function that fills a buffer and is given one too small returns `-11` (`BUFFER_TOO_SMALL`) and writes the length it needs as a `u32` at `need_ptr` if the function has one; otherwise the guest calls it again with a larger buffer. Nothing is consumed by a call that fails this way.

Out-values other than the result are written through pointers the guest passes. A function writes nothing through them when it fails, with one exception: the needed length at `need_ptr` on `BUFFER_TOO_SMALL`.

### 2.3 Guest memory

- For every (`ptr`, `len`) the host checks `ptr + len ≤ memory size` without overflow (WAMR `wasm_runtime_validate_app_addr`) before reading or writing, and fails the call with `INVALID_ARGUMENT` otherwise. It does not trap the guest.
- The host copies what it reads before acting on it, and reads each argument once (no double fetch).
- The host keeps no guest address after the call returns. Memory may grow between calls.

### 2.4 Text

Text arguments are (`ptr`, `len`) of UTF-8 without a terminating zero. The host checks UTF-8 where the text names something (a host, a topic, a key) and fails with `INVALID_ARGUMENT` if it is not valid.

## 3. Handles

- A handle is a `u32`: bits 0–11 an index into the instance's handle table, bits 12–30 a generation, bit 31 zero. `0` is never a handle.
- A slot's generation is raised each time it is freed, so a stale handle never names a newer resource: it fails with `NO_SUCH_RESOURCE`. The generation never wraps: a slot freed with its generation at the maximum (2¹⁹ − 1) is retired and not given out again in that instance. An instance with no slot left that is free and not retired gets `QUOTA_EXCEEDED`, as at its `handles` limit.
- A handle is valid only in the instance that got it. It cannot be sent in a message (C3 §5 has service resources for that).
- `edge:core@1.close(h)` frees any handle. Closing frees its resource and its slot.
- An instance may have at most `limits.handles` open (C1 §8). Opening one more fails with `QUOTA_EXCEEDED`.
- When an instance ends, for any reason, the host closes every handle it held, in reverse order of opening, before the instance's exit is reported (C4 §5.3). Exclusive resources go back to their pools then.

## 4. The event loop

### 4.1 `poll`

```
edge:core@1.poll(events_ptr: ptr, max_events: u32, timeout_ms: i32) -> status
```

Waits until at least one event is pending or `timeout_ms` passes (`-1` waits without limit, `0` does not wait), then writes up to `max_events` event records at `events_ptr` and returns their number. `0` means the timeout passed.

While an instance is in `poll`, it is not computing: `run_slice` (C1 §8) is measured between calls that wait.

### 4.2 Event record

16 bytes, little-endian:

| Offset | Size | Field |
|---|---|---|
| 0 | u16 | `kind` |
| 2 | u16 | `flags` |
| 4 | u32 | `handle` (0 if none) |
| 8 | u32 | `a` |
| 12 | u32 | `b` |

### 4.3 Event kinds

| Kind | Name | `handle` | `a` | `b` | Meaning |
|---|---|---|---|---|---|
| 1 | `MESSAGE` | 0 | length of the next message | sender pid | A message is at the head of the mailbox; read it with `edge:ipc@1.recv` (C3 §3) |
| 2 | `READABLE` | h | bytes available, if known | — | Data can be read from h |
| 3 | `WRITABLE` | h | — | — | h can take writes; a connect completed |
| 4 | `CLOSED` | h | error code (0 = orderly) | — | The other side closed h, or it failed |
| 5 | `TIMER` | h | times fired since last reported | — | A timer of `edge:time@1` fired |
| 6 | `PIN` | h | level (0/1) | — | A watched pin changed |
| 7 | `STOP` | 0 | grace ms | reason (C4 §5.2) | The supervisor asks the instance to end within the grace time |
| 8 | `CONFIG` | 0 | — | — | The container's `config` was changed by the goal (C6 §4.3); read it again |

Unknown kinds must be ignored by the guest: a minor version may add kinds.

The host reports each condition once per change: `READABLE` again only after a read returned `WOULD_BLOCK` (edge-triggered).

### 4.4 Stop

A `STOP` event is delivered once. The instance should end with exit 0 within the grace time; after it, the host kills it (exit 240, C4 §5.2). A module that exports `edge_on_stop` and has not called `poll` within 100 ms of the stop gets that call instead, on its own thread, when its current host call returns, or its next one if it was in none. The call comes once for a stop and takes the place of the event. In it the module may call the host, also `exit`; when it returns, the host call it came with returns as it would have. A module that makes no host call in the grace time gets no call and is killed.

An instance that has never called `poll` and has no `edge_on_stop` cannot hear a stop: it is killed at once, without the grace time (exit 240). A module that computes and returns, or loops without waiting, is of that kind.

## 5. Capabilities

### 5.1 At load

The system manager reads the module's import section before instantiation. For each import module named `edge:<cap>@<n>`:

- `<cap>` must be granted by the manifest (C1 §7), or be one of the always-granted `core`, `time`, `log`, `random`, `ipc`;
- `<n>` must be a version this firmware has;
- the function name must exist in it with the signature of §6.

Otherwise the container is refused before it runs (V4/V6 of C1), with the import named in the error.

### 5.2 At each call

WAMR registers native functions per import module, for all instances. Each native therefore finds its caller's grants first: the system manager attaches an instance record (pid, gid, trust, grants, limits, handle table, mailbox) to every instance with a WAMR context key, and every native begins by reading it. It then checks the call's parameters against the grant: the pin against `pins`, the host and port against `tcp_out`, the topic against `publish`. A call outside the grant fails with `PERMISSION_DENIED` and is counted; more than 100 in a minute, counted by the minutes of the device's clock, is a violation: the call that passes the count does not return, and the instance ends with exit 244 (C4 §4).

### 5.3 The matrix

| Cap | Parameters (C1 §7) | untrusted | trusted | system |
|---|---|---|---|---|
| `core`, `time`, `log`, `random`, `ipc` | — | yes | yes | yes |
| `kv` | `scope` (`rtc` / `flash`), `quota` | flash ≤ limit | yes | yes |
| `gpio` | `pins`, `modes` (`input`, `output`, `open_drain`, `watch`; without `modes`, all four). Two grants are not merged: a pin has the modes of a grant that lists it | only pins the goal lists for untrusted code (C6 §4.2, `untrusted_pins`); a device without a goal lets it have none | yes | yes |
| `touch` | `pins` | as `gpio` | yes | yes |
| `i2c` | `bus`, `addresses` | as `gpio` | yes | yes |
| `spi` | `bus`, `cs` (pins) | no | yes | yes |
| `uart` | `port` | no | yes | yes |
| `adc` | `channels` | as `gpio` | yes | yes |
| `pwm` | `pins` | as `gpio` | yes | yes |
| `rmt` | `pins`, `directions` (`tx`, `rx`) | as `gpio` | yes | yes |
| `pcnt` | `pins` | as `gpio` | yes | yes |
| `onewire` | `pins` | as `gpio` | yes | yes |
| `i2s` | `port`, `pins` | no | yes | yes |
| `net` | `tcp_out` (`host:port` patterns), `udp` (`port` list), `tls` | no | yes | yes |
| `espnow` | `ports` (1–255), `broadcast` (bool) | no | yes | yes |
| `cloud` | `publish`, `subscribe` (topic patterns, C6 §6) | yes | yes | yes |
| `mqtt` | `brokers` (names from the goal), `publish`, `subscribe` (topic patterns) — checked by the `edge-sys-mqtt` service, not by an import (C3 §7.1) | yes | yes | yes |
| `watchdog` | `dogs` (count) | 1 | ≤ 4 | any |
| `sys` | — | no | no | yes |
| `sleep`, `power`, `containers`, `firmware` | — | no | no | yes |

Patterns: in `tcp_out`, `*.example.com:443` matches one or more labels; `example.com:*` any port. In topics, `+` matches one level and `#` the rest; `{device}` is replaced with the device id.

## 6. Import modules

Signatures in WIT form are in Appendix A. Every function returns `status` unless written `-> ()`.

### 6.1 `edge:core@1`

| Function | Meaning |
|---|---|
| `abi() -> u32` | `(major << 16) \| minor` of the runtime ABI |
| `poll(events_ptr, max, timeout_ms)` | §4 |
| `exit(code: i32) -> ()` | Ends the calling instance. `code` 0–239; others become 1. Does not return |
| `self(out_ptr)` | Writes 24 bytes: pid u32, gid u32, container id (16). Until a container has more than one instance (`spawn`), both numbers are the number of its run |
| `args(buf, cap, need_ptr)` | The manifest's `args` as a CBOR array |
| `config(buf, cap, need_ptr)` | The effective `config` (manifest merged with goal) as CBOR |
| `asset_open(name_ptr, name_len)` | Handle to a read-only asset; read with `read` |
| `read(h, buf, cap)` | Reads from any readable handle (asset, socket, uart): bytes read, `0` at end, `WOULD_BLOCK` |
| `write(h, buf, len)` | Writes to any writable handle: bytes taken, `WOULD_BLOCK` |
| `close(h)` | §3 |
| `set_background(on: u32)` | C1 §5 |
| `spawn(entry_ptr, entry_len, arg_ptr, arg_len)` | `trusted`/`system` only: starts another instance of the same module in the same container, running the exported function named, with `arg` (CBOR) readable by `args`. Returns its pid. Counted against `limits.instances` |
| `info(buf, cap, need_ptr)` | CBOR map: `firmware` (version, text), `abi` ([major, minor]), `chip` (text), `device` (id, bytes), `free` (bytes of container memory budget left). A later minor version may add keys, `features` among them |

### 6.2 `edge:time@1`

| Function | Meaning |
|---|---|
| `monotonic_us() -> i64` | Microseconds since boot; never goes back; continues across light sleep, restarts at deep sleep wake (the supervisor keeps the offset, C4 §8) |
| `wall_ms(out_ptr)` | Unix ms as i64 at `out_ptr`; `NOT_SUPPORTED` until time is synced (C6 §3.4) |
| `wall_estimate_ms(out_ptr)` | The same by the RTC since the last sync, also after deep sleep and before the next sync; `NOT_SUPPORTED` only if there was no sync since power came on. It drifts: for dating telemetry (C6 §6.5.3), not for what needs true time. Not in the firmware yet |
| `timer(delay_ms: i32, period_ms: i32)` | Handle of a timer that fires `TIMER` after `delay_ms`, then every `period_ms` if > 0 |
| `delay_us(us: u32)` | Waits `us` microseconds, at most 100,000, and returns `OK`; above that `INVALID_ARGUMENT`. Events that arrive meanwhile stay pending for the next `poll`. Counts as waiting, not computing (`run_slice`), and runs in a blocking region (§8), so a stop is not delayed by more than the wait. For synchronous drivers (`embedded-hal` `DelayNs`, App. B); asynchronous code uses `timer` |

### 6.3 `edge:log@1`

| Function | Meaning |
|---|---|
| `write(level: u32, ptr, len)` | 0 trace, 1 debug, 2 info, 3 warn, 4 error. Prefixed by the host with container name and pid. Rate-limited to 20 lines a second per container; the rest are counted and dropped. Logs go to UART and, if the goal says so, to the cloud (C6 §5.4) |

### 6.4 `edge:random@1`

| Function | Meaning |
|---|---|
| `fill(ptr, len)` | Bytes from the hardware RNG. `len` ≤ 256 per call |

### 6.5 `edge:ipc@1`

The transport of C3. Meanings and rules are there.

| Function | Meaning |
|---|---|
| `send(pid: u32, type: u32, ptr, len)` | C3 §3.2 |
| `recv(buf, cap, info_ptr)` | Takes the message at the head of the mailbox: writes its bytes and 12 bytes of info (sender pid u32, sender gid u32, type u32). Returns its length; `WOULD_BLOCK` if empty |
| `listen(uuid_ptr, major, minor, priority, tags_ptr, tags_len)` | C3 §6.1. Returns a service id |
| `unlisten(service_id)` | C3 §6.1 |
| `discover(uuid_ptr, major, min_minor, buf, cap, need_ptr)` | C3 §6.2. Writes the providers as CBOR |
| `watch(pid: u32)` | C3 §8: the caller gets a TERMINATED message when `pid` ends |

`recv` checks `buf` and `info_ptr` before it takes the message: one that cannot be written stays in the mailbox. With `BUFFER_TOO_SMALL` it stays too; the `MESSAGE` event gave its length. `listen` with `tags_len` 0 uses the tags of the manifest's `provides` entry; otherwise the tags are a CBOR array of texts, at most 256 bytes. A `send` to pid 1 of type `TRACE` is a log line; any other goes to the system manager (C3 §7). A `send` answers `BUSY` also when the device could not keep the message without passing its floor of free memory (C4 §6.3).

### 6.6 `edge:kv@1`

A key–value store private to the container: the host prefixes every key with the container id, so no container can name another's keys.

| Function | Meaning |
|---|---|
| `open(scope: u32)` | 0 = `rtc` (survives deep sleep, lost on power loss and on firmware change, ≤ 256 bytes a container), 1 = `flash` (survives everything but uninstall). Must be granted |
| `get(h, key_ptr, key_len, buf, cap, need_ptr)` | Value length, or `NO_SUCH_RESOURCE` |
| `set(h, key_ptr, key_len, val_ptr, val_len)` | Keys 1 to 31 bytes of UTF-8, values ≤ 1,024 bytes; otherwise `INVALID_ARGUMENT`. `QUOTA_EXCEEDED` when the keys and values of the store together would pass `quota`/`kv_bytes`; `NO_SPACE` when the device has no room. A set is atomic: after a power cut the old or the new value is there |
| `delete(h, key_ptr, key_len)` | |
| `keys(h, buf, cap, need_ptr)` | CBOR array of the keys |

A container's flash KV is deleted when it is uninstalled, not when it is updated. The store is the container's and not a handle's: every handle of one scope names the same store, and what is set through one is read through another. A container that is only run over the development channel (C5 §8.3) is never uninstalled: its store is deleted when another container is run in its place, and at boot. A scope the manifest does not grant is `PERMISSION_DENIED`; `rtc` on a device without deep sleep is `NOT_SUPPORTED`.

### 6.7 `edge:gpio@1` and `edge:touch@1`

| Function | Meaning |
|---|---|
| `gpio.open(pin, mode, pull)` | `mode` 0 input, 1 output, 2 open drain; `pull` 0 none, 1 up, 2 down. Exclusive per pin: `ALREADY_IN_USE` if held. An output starts low. The grant is checked first: a pin or mode outside it is `PERMISSION_DENIED`, whatever the pin. A granted pin the device does not have, keeps for itself (its console, its flash chip) or cannot drive or pull as asked is `INVALID_ARGUMENT` |
| `gpio.set(h, level)` / `gpio.get(h)` | `set` on a pin opened as an input is `INVALID_ARGUMENT`. `get` gives 0 or 1: the level on the pin, also of one that drives |
| `gpio.watch(h, edges)` | 1 rising, 2 falling, 3 both: `PIN` events; 0 ends the watch. Needs mode `watch` granted. Edges between two `poll`s are one event, with the level after the last of them. An edge is a change of the level the host last read, and the level is read after the interrupt: a pulse shorter than that takes is not seen (count pulses with `pcnt`, §6.13) |

A pin whose handle is closed, also by the end of its instance, is no longer driven nor watched, and anyone's; the device puts it in the state its chip has for an unused pin (on an ESP32, pulled up).
| `touch.open(pin)`, `touch.read(h)` | Raw reading |

### 6.8 Buses: `edge:i2c@1`, `edge:spi@1`, `edge:uart@1`, `edge:adc@1`, `edge:pwm@1`

| Function | Meaning |
|---|---|
| `i2c.open(bus, address, hz)` | A handle to one device on a bus. The bus is shared; the address is exclusive |
| `i2c.transfer(h, w_ptr, w_len, r_ptr, r_len)` | Write then read in one transaction, ≤ 256 bytes each way. Done synchronously with a 100 ms bus timeout, inside a blocking region (§8) |
| `i2c.transaction(h, ops_ptr, ops_len, r_ptr, r_cap)` | Any sequence of operations as one bus transaction, with repeated starts between them and one stop at the end: the `embedded-hal` `I2c::transaction`. Ops are encoded as below; read data is written to `r_ptr` one op after another. Returns the bytes read. ≤ 16 ops, ≤ 256 bytes each |
| `spi.open(bus, cs_pin, hz, mode)`, `spi.transfer(h, w_ptr, r_ptr, len)` | Full duplex, ≤ 4,096 bytes |
| `spi.transaction(h, ops_ptr, ops_len, r_ptr, r_cap)` | Ops with chip select held low across all of them: the `embedded-hal` `SpiDevice::transaction`. Same encoding; adds op 2 transfer (full duplex, write data given, read data returned), 3 transfer in place, 4 delay (u16 in µs, no data). ≤ 16 ops, ≤ 4,096 bytes in all |
| `uart.open(port, baud, config)` | A handle read and written with `core.read`/`write`; `READABLE` events |
| `adc.open(channel, attenuation)`, `adc.read_mv(h)` | |
| `pwm.open(pin, hz, resolution_bits)`, `pwm.set_duty(h, duty)` | |

**Op encoding** for `transaction`: a byte string of ops one after another, each `op: u8`, `len: u16`, then `len` bytes of data for ops that write. Op 0 = write, 1 = read. A sequence the hardware cannot do in one transaction fails with `NOT_SUPPORTED`; nothing is sent.

Handles are per device (I2C address, SPI chip select), because grants are per device. A driver API that names the address on every call (`embedded-hal` `I2c`) is served by a guest library that opens and caches one handle per address (App. B).

### 6.9 `edge:sys@1` and the system capabilities (`system` trust only)

Used by the supervisor. Listed here so that the boundary is complete; their behaviour is C4 and C5.

| Function | Cap | Meaning |
|---|---|---|
| `sys.containers(buf, cap, need_ptr)` | `containers` | CBOR list of installed images and running containers with state (C4 §2, §3) |
| `sys.start(id_ptr, reason)` / `sys.stop(gid, grace_ms, reason)` | `containers` | C4 §5 |
| `sys.install_open(manifest_ptr, len, sig_ptr, sig_len)` | `containers` | Verifies the manifest's signature (C5 §3), reserves space; returns a writer handle. `write` the module, then `install_commit` |
| `sys.install_commit(h)` | `containers` | Checks digest, writes the header last (C4 §2.2) |
| `sys.uninstall(id_ptr)` | `containers` | C4 §2 |
| `sys.budget(out_ptr)` | `sys` | Container memory budget and its use, in bytes |
| `sys.events(buf, cap, need_ptr)` | `sys` | Pending lifecycle events (exits with codes and reasons) since the last call |
| `sys.grants(gid, buf, cap, need_ptr)` | `sys` | The capability grants of a running container as CBOR, for system services that check grants themselves (`mqtt`, C3 §7.1) |
| `sleep.deep(ms: i64, wake_ptr, wake_len)` | `sleep` | Deep sleep with wake sources (pins, touch, timer) as CBOR. Does not return |
| `power.reset(safe_mode: u32)` | `power` | Restarts the device |
| `firmware.open(size)` / `firmware.commit(h)` / `firmware.validate()` / `firmware.rollback()` / `firmware.state(out_ptr)` | `firmware` | C5 §7 |
| `rtc.read(buf, cap)` / `rtc.write(ptr, len)` | `sys` | The supervisor's RTC region (C4 §8) |

### 6.10 `edge:net@1`

| Function | Meaning |
|---|---|
| `tcp_connect(host_ptr, host_len, port, flags)` | `flags` bit 0 = TLS (server certificate checked against the firmware's CA bundle). Asynchronous: `WRITABLE` when connected, `CLOSED` with an error if not. Host and port must match `tcp_out` before DNS is resolved |
| `udp_open(local_port)` | Port must be in `udp` |
| `udp_send(h, addr_ptr, addr_len, buf, len)` / `udp_recv(h, buf, cap, addr_out_ptr)` | Addresses as text `a.b.c.d:port` |
| `status(out_ptr)` | Connected or not, and kind (wifi, ethernet, cellular) |

Containers do not configure the network; the supervisor does (C6 §3).

### 6.11 `edge:cloud@1`

Messages to and from the control plane through the supervisor's link (C6 §6). The container never sees credentials.

| Function | Meaning |
|---|---|
| `publish(topic_ptr, topic_len, buf, len, flags)` | Queues a message for the cloud. `flags` bit 0 = must arrive (kept in flash until acknowledged, at-least-once); else best effort. ≤ `message_bytes`. `BUSY` when the device's outbound queue is full |
| `subscribe(topic_ptr, topic_len)` | Handle; messages arrive as `READABLE` on it and are read with `core.read`, one message per read |
| `ack(h)` | Confirms the message last read from `h`: the container has acted on it. Needed for `must arrive` messages only, which are kept in flash and given again after a restart until confirmed (C6 §6.3); it does nothing for a best-effort message |
| `seq(h, out_ptr)` | Writes the downlink sequence number (`u64`) of the message last read from `h`, by which a container recognises a message it is given a second time |
| `state_set(key_ptr, key_len, buf, len)` | Sets one key of the container's reported state (C6 §5.2), sent on the next sync |

### 6.12 `edge:watchdog@1`

| Function | Meaning |
|---|---|
| `start(name_ptr, name_len, timeout_ms)` | A named software watchdog of this container. `timeout_ms` ≥ 1,000 |
| `feed(h)` | |
| `stop(h)` | A stopped dog no longer counts |

A dog that is late makes the supervisor kill the container with exit 245 and treat it as a failure (C4 §10). Containers never touch the hardware watchdog.

### 6.13 Timing modules: `edge:rmt@1`, `edge:pcnt@1`, `edge:onewire@1`, `edge:i2s@1`

Some peripherals need timing a Wasm instance cannot give: each host call costs microseconds, and an instance can be preempted. For these the guest hands over a whole buffer, and native code with the chip's peripheral (RMT, PCNT, I2S with DMA) does the timing. On chips without the peripheral the module is absent from `info` and importing it refuses the module at load.

| Function | Meaning |
|---|---|
| `rmt.open_tx(pin, resolution_hz, encoder)` | A transmit channel. `encoder` 0 = raw symbols; 1 = WS2812/SK6812 (bytes in, the native encoder makes the 800 kHz waveform); 2 = NEC infrared (address and command in) |
| `rmt.send(h, ptr, len, loops)` | Raw: `len` bytes of 32-bit symbols, each `level0:1, duration0:15, level1:1, duration1:15` in ticks. Encoded: the encoder's bytes. Asynchronous: `WRITABLE` when done. ≤ 4,096 bytes |
| `rmt.open_rx(pin, resolution_hz, idle_ns, filter_ns)` | A receive channel: each frame (ended by `idle_ns` of no change) arrives as `READABLE`, read with `core.read` as symbols. Single-wire sensors such as the DHT22 are read this way: trigger with `gpio`, receive with `rmt` |
| `pcnt.open(pin, edges, filter_ns)` | A pulse counter: `edges` 1 rising, 2 falling, 3 both. Counts in hardware at up to MHz rates |
| `pcnt.read(h, out_ptr)` / `pcnt.clear(h)` | Count as i64 at `out_ptr` (the host extends the hardware's 16-bit counter) |
| `pcnt.watch(h, threshold)` | A `READABLE` event when the count reaches `threshold` (flow meters, encoders) |
| `onewire.open(pin)` | A 1-Wire bus (built on RMT where present). Exclusive per pin |
| `onewire.reset(h)` | 1 if a device answered with presence, 0 if not |
| `onewire.transfer(h, w_ptr, w_len, r_ptr, r_len)` | Writes then reads bytes, ≤ 64 each |
| `onewire.search(h, buf, cap, need_ptr)` | The 8-byte ROM codes of all devices on the bus (DS18B20 and others) |
| `i2s.open(port, config_ptr, config_len)` | `config` CBOR: `mode` (`tx`, `rx`), `sample_rate`, `bits`, `channels`, `pins` (bclk, ws, dout/din, mclk). DMA buffers are native and counted against the container's budget |
| (stream) | Samples are written and read with `core.write`/`core.read`; `WRITABLE`/`READABLE` events when DMA buffers free up or fill. An underrun or overrun is reported as `CLOSED` with `IO_ERROR` once and the stream goes on |

### 6.14 `edge:espnow@1`

Device-to-device messages without an access point or a broker, over Espressif's ESP-NOW. These messages do not go through the cloud link (C6 §1).

| Function | Meaning |
|---|---|
| `open(port: u32)` | A handle for one **port**, 1–255, which must be in the grant's `ports`. Every frame carries its port in its first byte, so several containers share the radio and each sees only its own port. One container per port: `ALREADY_IN_USE` |
| `send(h, mac_ptr, buf, len)` | Sends to the 6-byte MAC. `FF:FF:FF:FF:FF:FF` broadcasts and needs `broadcast: true`. `len` ≤ the payload limit in `info` minus 1 (249 bytes with ESP-NOW v1). `WRITABLE` when the send is confirmed; `CLOSED` with `IO_ERROR` if the peer did not acknowledge |
| `read` (core) | Each read returns one frame: 6 bytes source MAC, 1 byte RSSI (signed), 1 byte flags (bit 0 = frame was encrypted), then the payload |

- Peers, their encryption keys (PMK, LMK) and the radio channel are configured by the supervisor from the goal (C6 §4.2, `espnow`), never by containers, which never see the keys.
- A frame from a peer without encryption can have a forged source MAC. A container must treat it as untrusted input; the flags byte says which frames were encrypted.
- ESP-NOW needs all peers on one Wi-Fi channel. A device connected to an access point uses that AP's channel; the goal must give the same channel to its ESP-NOW peers.

## 7. Memory

- **Shrunk memory.** A module that contains no `memory.grow` and exports the linker globals `__heap_base` and `__data_end` gets linear memory of `__heap_base` bytes (8-aligned) instead of whole pages; WAMR does this at load (`WASM_ENABLE_SHRUNK_MEMORY`). This is the expected form of a container on a device without PSRAM. Toolchains must export both globals (for Rust: `-C link-arg=--export=__heap_base -C link-arg=--export=__data_end`, with `--initial-memory`/`--max-memory` of one page and a small `-zstack-size`).
- An instance's memory size is the shrunk size, or for a module that may grow, its declared initial pages × 64 KiB. A module whose memory size is more than `limits.memory` (C1 §8) is refused at load.
- `memory.grow` that would pass `limits.memory` returns −1 to the guest, as the Wasm spec allows; it does not trap. A shrunk memory cannot grow.
- Memory never shrinks (a Wasm rule). A container that needs its memory back must end and be restarted.
- The host's own memory for an instance (mailbox, handle table, sockets) is counted against `mailbox_bytes`, `handles` and the container budget, not against linear memory.

## 8. What a host must do

| Rule | Why |
|---|---|
| Every native that may wait for hardware (bus transfers, flash writes) runs between `wasm_runtime_begin_blocking_op` and `end_blocking_op`, and waits at most 100 ms | So that `wasm_runtime_terminate` stays prompt (C4 §5.4) |
| Nothing that waits for the network or for another container is done in a native: it returns `WOULD_BLOCK` and an event follows | A4 |
| Natives hold no lock while calling back into WAMR | Deadlock with terminate |
| Every native is fuzzed with random arguments from a hostile module (P2) | The boundary is the attack surface; WAMR's own 2.4.x fixes were at this boundary |
| A native that finds the instance record missing traps the instance (exit 244) | Defence in depth |

## 9. WASI preview 1 subset

So that standard toolchains (wasi-libc, Rust `wasm32-wasip1`, TinyGo) work, these WASI functions are provided to every container. All others are refused at load.

| WASI function | Behaviour |
|---|---|
| `fd_write` (fd 1, 2) | To `log` at info (1) or error (2), line-buffered |
| `fd_read`, `fd_close`, `fd_seek`, `fd_fdstat_get`, `fd_prestat_get` | `EBADF` |
| `args_sizes_get`, `args_get` | The manifest's `args` |
| `environ_sizes_get`, `environ_get` | Empty |
| `clock_time_get` | Monotonic and realtime clocks from `edge:time@1` |
| `random_get` | `edge:random@1` |
| `proc_exit` | `edge:core@1.exit` |
| `sched_yield` | Returns at once |
| `poll_oneoff` | Clock subscriptions only: sleeps through `poll` with a timeout |

## Appendix A — WIT

The form of the interfaces for stub generators, with part of them written out as the example. **This appendix is not complete and nothing is generated from it**: it leaves out interfaces and functions that §6 defines. The complete WIT, one file for each import module, is `edge/wit/`, written at milestone Edge M2 with the guest SDK, and guest bindings are generated from those files. Until they exist, and wherever a WIT file and §6 disagree, the tables of §6 are what a host and a guest follow. On device the plain imports of §6 are used.

```wit
package edge:runtime@1.0.0;

interface types {
  type handle = u32;
  type pid = u32;
  enum error {
    ok, permission-denied, invalid-argument, no-such-resource, already-in-use,
    quota-exceeded, would-block, timeout, no-such-process, not-supported,
    io-error, buffer-too-small, closed, version-mismatch, cancelled,
    no-space, bad-signature, busy, internal,
  }
  record event { kind: u16, %flags: u16, handle: handle, a: u32, b: u32 }
}

interface core {
  use types.{handle, pid, error, event};
  abi: func() -> u32;
  poll: func(max: u32, timeout-ms: s32) -> list<event>;
  exit: func(code: s32);
  config: func() -> result<list<u8>, error>;
  args: func() -> result<list<u8>, error>;
  read: func(h: handle, max: u32) -> result<list<u8>, error>;
  write: func(h: handle, data: list<u8>) -> result<u32, error>;
  close: func(h: handle) -> result<_, error>;
  set-background: func(on: bool) -> result<_, error>;
}

interface ipc {
  use types.{pid, error};
  record message-info { sender: pid, sender-gid: u32, %type: u32 }
  send: func(to: pid, %type: u32, payload: list<u8>) -> result<_, error>;
  recv: func() -> result<tuple<message-info, list<u8>>, error>;
  listen: func(uuid: list<u8>, major: u32, minor: u32, priority: u32, tags: list<string>) -> result<u32, error>;
  unlisten: func(service-id: u32) -> result<_, error>;
  discover: func(uuid: list<u8>, major: u32, min-minor: u32) -> result<list<u8>, error>;
  watch: func(target: pid) -> result<_, error>;
}

interface cloud {
  use types.{handle, error};
  publish: func(topic: string, payload: list<u8>, must-arrive: bool) -> result<_, error>;
  subscribe: func(topic: string) -> result<handle, error>;
  state-set: func(key: string, value: list<u8>) -> result<_, error>;
}

// time, log, random, kv, gpio, touch, i2c, spi, uart, adc, pwm, net, watchdog, sys
// follow §6 in the same way.

world container {
  import core;
  import ipc;
  import cloud;
  // a container's world imports only what its manifest grants
}
```

## Appendix B — Drivers

### B.1 Where a driver lives

| Kind of device | Where its driver is | Example |
|---|---|---|
| Register-based sensor or actuator on I2C, SPI, UART | Library in the container, over `edge:i2c/spi/uart@1` | BME280, SHT4x, SCD4x, MPU6050, SSD1306, MCP23017 |
| Analog, PWM, simple digital | Library in the container, over `edge:adc/pwm/gpio@1` | Soil moisture probe, servo, relay, button |
| Waveform or microsecond timing | Native timing module (§6.13), driven by a small library | WS2812 strip (`rmt` encoder 1), DHT22 (`rmt` rx), IR remote (`rmt` encoder 2), DS18B20 (`onewire`), flow meter (`pcnt`) |
| Streams with DMA | Native module (§6.13) | I2S microphone, I2S amplifier |
| Device shared by several containers | One container owns it and provides a service (C3); the others are its clients | A sensor read by both a logger and a display container |
| Needs a new native module | A firmware release that adds an `edge:<name>@1` module; a minor raise of the runtime ABI | Camera, CAN bus, USB host |

A driver in a container is sandboxed (a bug ends its container only), updated over the air with its container, and limited to the bus and addresses its manifest grants.

### B.2 Rust: `edge-hal`

The crate `edge-hal` implements the `embedded-hal` 1.0 traits over the imports of this contract, so that driver crates written for `embedded-hal` build for `wasm32-unknown-unknown` (or `wasm32-wasip1`) and run in a container unchanged:

| `embedded-hal` trait | Implemented with |
|---|---|
| `i2c::I2c` (`read`, `write`, `write_read`, `transaction`) | `i2c.transaction`; one handle per address, opened on first use and cached. An address outside the grant fails with `ErrorKind::Other` |
| `spi::SpiDevice` (`transaction` with `Read`, `Write`, `Transfer`, `TransferInPlace`, `DelayNs`) | `spi.transaction` |
| `digital::InputPin`, `OutputPin`, `StatefulOutputPin` | `gpio.get`, `gpio.set` |
| `delay::DelayNs` | `time.delay_us`, in steps of at most 100 ms for longer delays |
| `pwm::SetDutyCycle` | `pwm.set_duty` |
| `embedded-io` `Read`, `Write` (UART) | `core.read`, `core.write`, waiting through `poll` |

`embedded-hal-async` (`I2c`, `SpiDevice`, `Wait` for pins, `DelayNs`) is implemented on the same imports over an executor whose only wait is `poll` (§4): `Wait::wait_for_high` arms `gpio.watch` and completes on the `PIN` event. Synchronous and asynchronous drivers can be mixed in one container.

Errors map to `embedded_hal::i2c::ErrorKind` and its SPI and digital equivalents: `NO_SUCH_RESOURCE`/`IO_ERROR` with a NACK → `NoAcknowledge`, `TIMEOUT` → `Bus`, anything else → `Other`.

### B.3 C and other languages

`edge_hal.h` offers the same operations as plain functions (`edge_i2c_write_read(bus, addr, …)`) with the per-address handle cache, so C drivers written for Arduino-style or ESP-IDF-style HALs port with a thin shim. TinyGo and Zig bindings are generated from the WIT of Appendix A and wrapped in the same way.
