# The cloud link on the device: the plan

**Status:** a plan of 27 December 2026, whose §7 was decided the same day as proposed. The trial of §2 passed (§9), and so did the part that runs on a computer (§10). The firmware is built (§11); the marks on the board are not measured yet.
**Implements:** the device's side of what the gateway takes ([gateway.md](gateway.md)): contract C6 §2, §3 and §6.5 ([06-cloud-link.md](contracts/06-cloud-link.md)), and `publish` and `wall_ms` of C2 (§6.2, §6.11). The first part of Edge M5 on the board.

## 1. What it is

A container publishes a batch of readings. The firmware keeps it, sends it to the gateway in a signed request, and drops it when a signed response says that it is stored.

```
container ── publish("telemetry/env", batch) ──► queue in RAM
                                                   │  every few minutes, or when it fills
                                                   ▼
                              link task: sign ── HTTPS ──► gateway ──► site
                                         check ◄───────── response
                                           ├──► drop what is acknowledged
                                           └──► set the clock
```

**Not in it:** messages that must arrive (kept in flash), state, events, anything from the cloud to the device, deep sleep with `wall_estimate_ms`, and the provisioning of a factory (C5 §2.1). Sensors on I2C or an ADC need the buses that are open in Edge M2; the container of this plan makes its readings up.

## 2. What is not known, and is tried first

| | Known | Not known |
|---|---|---|
| **Flash** | The firmware of #177 takes about 1.35 MB of its slot of 1.5 MB (summed from its sections), and has no TLS in it. About 220 KB are left | What TLS, a list of root certificates and Ed25519 add |
| **RAM** | With Wi-Fi and the agent 191 KB are free, with one small container 155. ESP-IDF [gives 42 KB of heap](https://docs.espressif.com/projects/esp-idf/en/v5.5.5/api-reference/protocols/mbedtls.html) for one HTTPS request, 22 with buffers that grow as needed | What it is here, beside containers. A container is started only while 48 KB stay free |
| **Ed25519** | The mbedTLS of ESP-IDF 5.5.5 has its name and no code for it, so a library is needed | Which one, how large, how much stack, how long. No figure for this chip was found |

So the first step is **a trial on the board**, before anything else is written: a firmware that opens HTTPS to this computer, signs and verifies, with `ed25519-dalek` (Rust) and, if that is too large or slow, Monocypher or libsodium (C).

**It passes if** the whole image is at most 1,490,000 bytes, which leaves 5% of the slot; a signature and a verification take at most 500 ms together; and with one container running, at least 30 KB of heap are free at the worst moment of a request. **If not, I stop and tell you**: a larger slot takes from the image store or from the place kept for updates (C5 §7), which is a decision of its own.

## 3. How it is built

| Part | Where |
|---|---|
| The other half of the bytes: a request written, a response read | `crates/edge-link`, tested on a computer |
| The queue, when to send, what an answer changes | `crates/edge-link` too, without clock or network, so that losses can be tested there by the thousand |
| HTTPS, the key, the clock, a task for the link | `edge/firmware/src/link.rs` |
| `publish` and `wall_ms` | `edge/firmware/src/host.rs`; the topic is checked against the manifest's `cloud` grant |
| A batch made in a container | `edge/sdk`: rows are added, bytes come out (C6 §6.5.1) |
| An example | `edge/guests/climate`: made-up readings every 10 s, a batch each minute |

**The queue** is in RAM: 16 messages and 16 KB at most. When it is full, `publish` answers `BUSY` and the container keeps its batch, as C2 §6.11 says. C6 §6.2 says that messages are dropped then: that sentence is put right.

**Only telemetry is taken.** `publish` on any other topic answers `NOT_SUPPORTED`, and so does the flag for *must arrive*. The gateway acknowledges nothing behind a message it does not know, so one such message would hold up all others.

**A sync** opens a connection, sends all that waits and closes it again, so that its RAM is free in between. A request has at most some 8 KB of messages: the device holds it beside the queue and TLS. It runs at boot, every 5 minutes, and when the queue is half full, never more often than every 20 s. After a failure it waits longer each time, up to 5 minutes.

**The numbers** `ctr` and `seq` never go back. Each is reserved in flash in blocks of 64, as C6 §2.2 has it for `ctr`: one write for 64, and a restart skips to the next block.

**The time.** The first sync may be empty: its response brings `now_ms`. Until then `wall_ms` answers `NOT_SUPPORTED` and a container dates its readings by `monotonic_us`, as C6 §6.5.3 says. The time is believed only from a response that is signed and answers this very request. A clock that is set does not jump back under a container's batch: if it was set back, the library gives the rows of the next batch the times after the last one.

**TLS.** The device checks the certificate against a list in its firmware. ESP-IDF does not look at the dates of a certificate unless it is told to, and it stays so: the device has no time before its first sync. What is stored and what is believed rests on the two signatures, not on TLS alone.

## 4. The key

The device makes its Ed25519 key itself, at its first start, with the chip's random numbers while the radio is on. It is kept in flash and is given to nobody: no host call, no log line and no answer of the agent has it. The agent tells the **public** key, which the developer registers with the gateway.

**On this board the key is not encrypted.** Whoever has the board in hand can read it out. Encrypting it means burning fuses of the chip, which **cannot be undone** and would make the board harder to develop on. That belongs to the factory's part (C5 §2.1).

The address of the gateway, its public key, the device's id and the certificate to trust come from `dev.local.toml`, which git ignores, as the Wi-Fi password does.

## 5. How it is tested without a deployment

The gateway and the time series run on this computer under `wrangler dev`, which speaks HTTPS with a certificate made for the test. The board reaches them over Wi-Fi. For that the firewall of this computer has to let the board in on one port, for the time of the test; you would do that, as it needs your password.

Against Cloudflare itself it is tried only if you agree to a deployment. What only that shows: the size of the records Cloudflare sends, its certificates, and the time a sync takes.

## 6. The marks

| | Has to hold |
|---|---|
| 1 | **What is acknowledged is stored, once**: in an hour of readings from the board, the site has every reading of every acknowledged batch, with its value, and none twice |
| 2 | **Losses change nothing**: the same with the gateway stopped, the Wi-Fi gone, the answer lost, and the board reset. A reset may lose what was in RAM and not acknowledged, which is counted and told; nothing else may be missing |
| 3 | **A wrong response is refused**: changed in any byte, signed by another key, or for another request. The queue stays and the clock is not set |
| 4 | **The time** is `NOT_SUPPORTED` before the first sync, and within 1 s of this computer's after it |
| 5 | **RAM**: with one container, at least 30 KB free at the worst moment; after 50 syncs, the free heap within 2 KB of where it was |
| 6 | **Containers go on**: during a sync a timer of 100 ms is never more than 50 ms late, and `publish` returns within 5 ms |
| 7 | **The key stays**: it is not in the log, nor in any answer of the agent |

Marks 2 and 3 are first held by tests on the computer, at every step of a sync, and then on the board. A mark that is missed is told as missed.

## 7. What was decided

| | Question | Decided |
|---|---|---|
| 1 | The trial of §2 first, and stop if it does not fit? | **Yes.** It is the cheapest way to learn whether the rest can be built as planned |
| 2 | Messages in RAM only? | **Yes.** A reset loses at most what was not sent yet, some minutes of readings. Keeping each batch in flash wears it out; it comes with *must arrive* |
| 3 | Telemetry only, everything else refused? | **Yes**, until there is a twin to take it |
| 4 | The key unencrypted on this board? | **Yes, for development.** No device that leaves the bench may have it so |
| 5 | A new connection for every sync? | **Yes.** An open one would keep its RAM from the containers all the time |

## 8. The order

1. The trial on the board (§2).
2. `edge-link`: the other half of the bytes, the queue and its rules, with marks 2 and 3 on the computer, against the real gateway.
3. The firmware: the key, the task, `publish`, `wall_ms`.
4. The library and the example container.
5. The marks on the board, told in this document whatever comes of them.

## 9. What came of the trial: it fits

27 December 2026, on the ESP32 rev 3.1 without PSRAM, at 160 MHz, with `tick` running and the development agent. The code is on the local branch `trial/edge-link-tls`. The board made its HTTPS requests to a public page of Cloudflare and not to this computer, so no firewall was opened, and Cloudflare's own certificates and records were met.

| | At most, or least | Found | |
|---|---|---|---|
| The image | 1,490,000 bytes | 1,444,528 (1,352,416 without the trial) | ok |
| A signature and a verification | 500 ms | 71 ms for 328 bytes, 105 for 8 KiB | ok |
| Heap at the worst moment of a request | 30 KB free | 93 KB; 68 KB with 24 KB held for the queue and a request | ok |

**The first build missed the first mark**, with 1,536,896 bytes. What brought it down, and has to stay:

| | Bytes less |
|---|---|
| SHA-512 in its small form (`force-soft-compact` of `sha2` 0.10), and TLS without its server half | 42,000 |
| Wi-Fi without the part that makes the board an access point, which the firmware does not use | about 51,000 |

What it says for the rest:

- **`ed25519-dalek` is taken.** Monocypher and libsodium were not tried, as there was no need.
- **A sync takes some 2.7 s**, nearly all of it for the new connection. 70 of 70 requests were answered.
- **TLS takes about 21 KB at its worst**, with buffers that grow as needed, for a small response. A response of 16 KB would take more; the gateway's is about 200 bytes.
- **A container may start while 48 KB stay free, and that is too little now**: TLS, the task's stack of 12 KB and the messages want more than that together. With more than one container the limit has to be raised, which may cost the board its third small container. To be measured with the real link.
- **The free heap fell by 5 KB in the first 30 requests and then stayed.** Probably connections that were closed and are remembered for two minutes, as a request was made every 3.7 s; that was not checked. Mark 5 is to be measured at the pace of a real link.
- **Not tried**: a signed request to the gateway, a large response, a request while several containers run.

## 10. The part that runs on a computer

29 December 2026: `client.rs` and `pace.rs` of `crates/edge-link`. Marks 2 and 3 hold there:

- **By tests** (`tests/client.rs`): 300 histories of 60 steps each, with requests and answers lost, requests that arrive twice, answers changed or of another request, and restarts before, between and after the steps of a sync. What was dropped is stored, once and in its order, and no number ever means two messages. A response with any one bit changed is refused.
- **Against the real gateway** (`npm run device` in `edge/gateway/`), with real signatures: 400 syncs with 5,400 readings, 48 requests and 36 answers lost, 82 wrong answers, 36 restarts and 4 stops of the gateway. 5,371 readings are stored, each once and with its value; the other 29 were in memory only at a restart.

A request is written in one buffer, which is first what is signed and then what is sent: a tree of values and an envelope around it would have taken the messages' bytes several times.

## 11. The firmware

29 December 2026: `link.rs`, `publish` and `wall_ms` of the firmware, `batch.rs` of the library and `edge/guests/climate`. The bytes of the library are held against the database's own decoder (`timeseries-cf/tests/sdk.rs`).

The image has 1,460,768 bytes, of at most 1,490,000. On the board it starts, makes its key and waits longer after each failed sync. **Nothing else is measured there yet**: the Wi-Fi that the board knows was not in reach. For the marks, `npm run board` in `edge/gateway/` is a door for the board in front of the gateway, which loses requests and answers and gives wrong ones when told to, and compares every reading. It was tried with a device of the tests.

Seen in passing: with three containers at the start, the least free heap was 43.5 KB before any TLS, which wants some 21. How much has to stay free for a container to be started is to be decided by mark 5.
