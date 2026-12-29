# The cloud link on the device: the plan

**Status:** a plan of 27 December 2026, whose §7 was decided the same day as proposed. The trial of §2 passed (§9), and so did the part that runs on a computer (§10). The firmware is built (§11), and the marks were measured on the board (§12).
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

The image had 1,461,648 bytes in the runs of §12, of at most 1,490,000.

**After those runs the signatures moved to `ed25519-dalek` 3.0**, for an advisory against the curve arithmetic under 2.2 (RUSTSEC-2026-0620; only with AVX-512, which no ESP32 has). The image has 1,450,208 bytes with it, and `sha2` is there once and not twice; its small form is now set in `.cargo/config.toml`, for SHA-256 too. Seen again on the board with it, in 6 quiet minutes and 14 with losses, with two containers, one of them with ten `publish` a second: all 17 syncs of the first part were answered, 10 of 20 went wrong at the door in the second, and both runs passed. A sync that went well took 1.1 to 1.6 s, the link left at least 2.5 KB of its stack and 38 KB of heap free, and a `publish` took at most 2.8 ms. The marks of §12 that need an hour or a reset were not run again with it.

**Memory decided two numbers.** The first build synced while the containers were starting, and the free heap fell to 24 KB. So a sync waits until 52 KB are free (`SYNC_HEAP`), and a container is started only while 60 KB stay free, where it was 48. The price: beside `tick` and one container with a queue of messages, this board starts no third.

**The link runs on the core of the radio**, at the lowest priority. The first build had it on the core of the containers, where a `publish` could wait 10 ms for a signature: mark 6 was missed with 11.4 ms, seen once in a run of 24 minutes. A container made to provoke it found 11 of 3,602 calls above 5 ms, and none of 3,606 after the change.

## 12. The marks on the board

29 December 2026, on the ESP32 of §9 over Wi-Fi, against the real gateway on this computer, with `npm run board` as the door between them: an hour without trouble (`tick` and `climate`), 48 minutes with losses, and 28 minutes with one container. Marks 1 to 3 were measured before the link changed its core (§11); after it came the 28 minutes, and 22 more with losses and one reset (12 of 24 syncs answered well), which passed too. For marks 4 to 6 a container of the tests publishes ten rows every 2 s, so the board syncs every 21 s and not every 5 minutes.

| | Found | |
|---|---|---|
| 1 | 360 rows in the hour, 13 syncs: every one stored, once, with its value | ok |
| 2 | 86 syncs reached the door, 60 were answered well: every reading of a message that was taken is stored once, but for those in RAM at a reset | ok |
| 3 | 24 wrong answers in the log of the board over two runs, all refused; the messages came again, and before the first good answer the clock stayed unset. One more came after the log had ended | ok |
| 4 | `NOT_SUPPORTED` before the first sync; after it 15 to 539 ms behind this computer, the time of the log line included; the most when the network was slow | ok |
| 5 | In a sync at least 82 KB free with one container, 44 with two; 36 KB at the start, while three containers start. After 55 syncs 0.2 KB less than before | ok |
| 6 | **Missed at first**, with a `publish` of 11.4 ms. After the change of §11 at most 1.6 ms, and the timer of 100 ms at most 38.8 ms late | ok |
| 7 | In the logs of all runs and in the answers of the agent only the public key | ok |

- **The run with losses**: 4 of 10 syncs went wrong at the door, which was also shut for 3 minutes; the board left the Wi-Fi for a minute in every seven, by a change to the firmware for this run only, and was reset three times. The rows that are missing between two others are, to the row, those that the container was told were not taken, because the queue was full.
- **A first run with losses passed and said little**: with a message a minute, no message was ever acknowledged after a loss. It was made harder and run again.
- **What a reset costs**: what is in RAM. The third came during an outage and lost the 16 messages of a full queue. A container that keeps its rows until it knows the time loses those too: in the first run one start gave no reading at all, as its first good sync came after five and a half minutes and the reset four minutes later.
- **What an outage costs**: the queue holds 16 messages. At one a minute, as `climate` sends them, that is a quarter of an hour, and ten minutes more in the container. What comes after is refused, and the container knows it.
- **Mark 5 looked missed twice**: the heap fell by 3 KB in 60 syncs. It was the log that the agent serves: it keeps the last 48 lines, and they were still being replaced by longer ones. With a log that was full of its longest lines after 4 minutes, the heap stayed. It is counted from there.
- **Mark 7** was looked for by its form (64 hex digits, base64, a list of numbers), as nobody has the private key to compare with.
- **Not tried**: a response of many kilobytes, and more than an hour in one piece.
