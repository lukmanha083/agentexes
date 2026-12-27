# The gateway of the devices: the plan

**Status:** a plan of 27 December 2026, whose §7 was decided the same day. It is built and holds its marks on a computer (§9); it is not deployed.
**Implements:** the part of contract C6 that telemetry needs ([06-cloud-link.md](contracts/06-cloud-link.md) §1, §2, §3, §6.5)

## 1. What it is

The first piece of the cloud link: a Worker that a device posts its signed request to. It checks who the device is, stores its telemetry in the object of its site ([timeseries](../../timeseries/README.md)), and answers with a signed response. The device then drops what was stored.

```
device ── POST /v1/link, COSE_Sign1 ──► gateway ──► D1: which device, which site
                                           │
                                           ├──► Site object: batch(source, bytes)   durable when it answers
       ◄── COSE_Sign1 by the server key ───┘
```

**In the first version:** devices registered by a token, `POST /v1/link` with telemetry, the signed response with `up_ack` and the time, and each site made in its region.

**Not in it:** the twin (goal, state, events, messages to the device), downloads, the WebSocket, MQTT, the signed identity records of the factory, and the code on the device. A client in the tests plays the device.

## 2. It keeps nothing for a sync

The contract has the twin keep the last `ctr` and the highest `seq` of each device. There is no twin yet, and the gateway does not keep them in its place:

- **Telemetry does not need it.** A batch that comes twice, by a retry or a replay, has the same readings and changes nothing (C6 §6.5.5), as a device never gives one time two values (§6.5.3).
- **It would cost.** One row more for a sync turns the 16.6 times fewer rows written of the load *Site* (`timeseries/research.md` §10) into 9.1, below the mark of 10 the design was chosen by. That is worked out and not measured: 100,800 arrivals besides 120,603 rows.

So `up_ack` is worked out from the request alone: the last message before the first that was not dealt with. **What needs the marks waits for the twin**: a request with a message that is no telemetry is acknowledged up to that message, and the answer says `NOT_SUPPORTED`. The telemetry after it is stored but not acknowledged, so it comes again with each sync, and only the first 64 messages of a request are looked at: **until there is a twin, a container should publish telemetry only**. State and events are not acknowledged, so the device keeps them.

## 3. Registration

Two tables in D1:

| | |
|---|---|
| `sites` | `name`, and `hint`, the region its object was asked for in |
| `devices` | `id` (16 bytes), `public_key`, `site`, `source`, `revoked` |

- `POST /v1/devices` with a token: `{id, public_key, site, hint}`. It gives the device the next `source` of its site. A source is never given again: a device is revoked, and its row stays.
- **A new site needs its `hint`**, one of [Cloudflare's regions](https://developers.cloudflare.com/durable-objects/reference/data-location/) (`apac`, `weur`, …), and registration calls the object at once, so that it is made there. An object does not move afterwards, and the wrong place made a request five to six times slower (`timeseries/research.md` §12). A hint is a wish and no promise, so the answer says where the object is.
- The gateway keeps a device it looked up in memory for 60 seconds. **A device that is revoked may be heard that much longer.**

## 4. A request, step by step

1. Longer than 64 KiB: `413`.
2. Read the COSE envelope and the device id in it, look the device up, and check the signature **before anything else of the payload is believed**. No such device, a revoked one, or a wrong signature: `403` without a body, the same for all three.
3. Not a request of C6 §3.1: a signed response with an error. (Bytes that are not even an envelope were refused in step 2, with `400`.)
4. Give each telemetry message to the site, in the order of `seq`, 64 at most: the others are not acknowledged and come again. A batch that is wrong, or has readings left out by their time, is logged and counts as dealt with, and the answer names the last.
5. If the site fails: `503`, nothing acknowledged. The device sends all of it again.
6. Sign the response: `req_hash`, `now_ms`, `up_ack`, and an error if there was one.

**Losses.** The gateway answers only after the site has said that the readings are stored. If it is lost before that, or its answer is, the device sends the same again and nothing is stored twice.

## 5. How it is built

| Part | Where |
|---|---|
| The envelope, the request and the response as bytes | `crates/edge-link`, Rust, over the CBOR of `edge-core`, which the firmware can use too; `crates/edge-link-cf` is it as a Wasm module |
| The Worker | `edge/gateway/`, TypeScript: the crate as a Wasm module, D1, and a binding to `Site` of the Worker `agentexes-timeseries` |
| Signatures | Web Crypto of Workers. Tried in the local runtime: it takes a raw Ed25519 public key, verifies, and signs as a test vector of RFC 8032 says. No new dependency |
| The server key | A secret of the Worker, never in the repository |

**Two gaps in the contract** are closed with it:

- C6 §2.2 has the gateway find a device from `kid`, the first 8 bytes of its id. Ids are UUIDs of version 7, whose first bytes are the time they were made, so two devices of one factory run may share them. The gateway takes the whole id from the payload, and `kid` has to agree with it.
- C6 §6.5.6 counts wrong batches in the twin. Until there is one they are in the log of the Worker, and the response names the last in `error`.

## 6. The marks

Written before the code. All local, in `wrangler dev` and Vitest:

| | Has to hold |
|---|---|
| 1 | **Nobody else gets in**: another key, another device's id, a changed byte anywhere in the request, a revoked device, an unknown one. Each is refused, and no row is written |
| 2 | **Nothing acknowledged is lost, nothing is stored twice**: the gateway or the site ended at each step of a request, and the answer lost, with the device sending until it is acknowledged |
| 3 | **No row more** than the same batches given to the site directly |
| 4 | The client refuses a response that was changed or answers another request |
| 5 | A site is asked for with the hint it was registered with, and two devices of a site never have one `source`, also when registered at once |
| 6 | The gateway adds **at most 5 ms** in the median to the same batch given to the door of the time series, the device being in its memory |

Then, only if a deployment is agreed to: a sync from here to a site nearby takes **at most 100 ms** in the median, measured with the device in memory and without. The lookup in D1 is the unknown: the database is in one region, and a device that syncs every 5 minutes will seldom be in memory.

## 7. What was decided

| | Question | Decided |
|---|---|---|
| 1 | A gateway without the twin first? | **Yes.** Telemetry then works from request to storage without RAVM programs that do not exist yet. The price: no commands to a device and no updates until the twin is there |
| 2 | Its own Worker, or part of the RAVM runtime's? | **Its own.** The runtime's is deployed by a pipeline and carries much else. The twin is reached by a binding later |
| 3 | The register of devices in D1, not in the RAVM actor `fleet_dir` of C6 §8? | **Yes.** It can be asked in SQL and does not wait for RAVM. C6 §8.2 changes with it |
| 4 | A revoked device heard for up to 60 seconds more? | **Yes.** The other way is a lookup for each request |

## 8. The order

1. `edge-link` with test vectors, and the two gaps closed in C6.
2. The register: devices, sites and their regions.
3. `/v1/link`, with marks 1, 3 and 4.
4. The losses (mark 2) and the time (mark 6), told in this document whatever comes of them.
5. A temporary deployment to measure, if it is agreed to then.

## 9. What came of it: the marks hold, locally

27 December 2026, by the tests of `edge/gateway/test/`, whose device shares no code with the gateway, and `npm run bench`.

| | |
|---|---|
| 1. Nobody else gets in | **Yes**: another key, another id, every byte of a request changed in turn, a revoked and an unknown device. `403`, or `400` where the bytes are no envelope any more; no row written |
| 2. Nothing acknowledged is lost, nothing stored twice | **Yes**: a request of three batches with the site failing before or after each of them and losing its memory, and with one or two answers lost. The readings and the rows written are the same as without a loss |
| 3. No row more than the batches alone | **Yes**, over 60 syncs |
| 4. The client refuses a wrong response | **Yes**: every byte changed in turn, and the answer to another request |
| 5. The hint, and one source for each device | **Yes**, with 20 devices registered at once, each twice |
| 6. At most 5 ms more than the door | **Yes**: it added nothing that can be seen, 4.3 ms against 4.8 for 20 readings and 3.9 against 4.5 for 120, in the median of 300 |

The request and response of C6 §2.4 were made by a third program; the gateway answers the one with the other, to the byte.

- **The failures are errors thrown at those points**, with the object put out of memory after them. An object that Cloudflare ends in the middle was not tried.
- **Anybody can have the gateway look up a device** by sending an envelope with a made-up id: one read of D1 each, before the signature can be checked. A limit on requests is for the deployment.
- **A registered device can still make its site work hard**: a request of many small batches into days that are over is some 100,000 rows by estimate. No batch holds the site for long (7 days at most, C6 §6.5.1), and the answer to such a device is to revoke it.
- **Not known**: the lookup in D1 from where the devices are, and all else that a deployment shows (§6).
