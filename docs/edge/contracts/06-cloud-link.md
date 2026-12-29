# Contract C6 — Cloud link and the control plane on RAVM

**Status:** Proposed
**Version:** link 1 (runtime ABI 1.0)
**Depends on:** C3 (Edge Data Model), C4 (runlevels, sleep, events), C5 (keys, goal signing, artifacts); RAVM contracts 01, 02, 05, 07 and specification §10, §12

Sections 1–7 are **normative**: the protocol between a device and the control plane, which device firmware and the gateway both implement. Sections 8–11 are **design**: how the control plane is built from RAVM actors on Cloudflare, how it grows into a message broker, and how an ERP connects to it. They say what RAVM must provide and when.

---

## 0. Choices made here

| # | Choice | Section |
|---|---|---|
| K1 | **The device pulls.** It works behind NAT, across deep sleep and over flaky links, as Artemis does. A WebSocket is an option for devices that stay awake, not a requirement | §1 |
| K2 | **One round trip per sync.** A request carries everything the device has to say (state, events, messages, acks) and the response everything the cloud has (goal, messages). A battery device wakes, syncs once and sleeps | §3 |
| K3 | **Both directions are signed**: requests by the device key, responses by the server key, over TLS | §2 |
| K4 | **Goal and state are documents with hashes**, reconciled firmware-first. The cloud never drives a device step by step | §4, §5 |
| K5 | **Messages have per-device sequence numbers** in each direction, acknowledged in the next exchange: at-least-once transmission, exactly-once application, as RAVM's shard channels do | §6 |
| K6 | **Every document maps onto RAVM terms**, so the gateway converts CBOR to RTF without loss or guessing | §7 |
| K7 | **A device is one durable RAVM actor**, its *twin*, found through a directory actor, because RAVM names are atoms and device ids must not become atoms | §8 |
| K8 | **MQTT is a second front door to the same topics.** MQTT 3.1.1 and 5 over secure WebSocket reach the topic space of §6, so edge devices, third-party MQTT devices, dashboards and the link all see one stream. Raw MQTT over TCP is not offered, because Workers do not accept TCP | §6.4 |
| K9 | **Telemetry is sent in batches of columns**, on `telemetry/…`, and stored by the time-series database before it is acknowledged | §6.5 |

## 1. Transport

| Mode | Endpoint | Use |
|---|---|---|
| Sync | `POST https://<control-plane>/v1/link`, body and response `application/cose` | All devices |
| Stream | `GET wss://<control-plane>/v1/link/ws`, frames are the same signed requests and responses | Devices with `max_offline_ms: 0` that must get commands within a second |
| Download | `GET https://<control-plane>/v1/blob/<sha256-hex>` with `Range` | Modules, assets, firmware (§5.5) |
| MQTT | `wss://<control-plane>/v1/mqtt`, WebSocket subprotocol `mqtt` | Containers through `edge-sys-mqtt` (C3 §7.1), MQTT devices that do not run the edge runtime, dashboards and tools (§6.4) |

- TLS 1.2 or 1.3. The device checks the server certificate against a CA bundle in its firmware.
- Cloudflare Workers do not accept inbound raw TCP, so MQTT on port 1883 or 8883 is not offered by the control plane. MQTT over WebSocket is (§6.4), and most clients support it, ESP-IDF's `esp-mqtt` among them. A client that can only speak MQTT over TCP needs a bridge (for example Mosquitto on site, bridged to `wss://…/v1/mqtt`); the bridge is outside this contract.
- **Device-to-device traffic does not go through the link**: ESP-NOW (C2 §6.14) and a local MQTT broker on the site (C3 §7.1) connect devices directly. The cloud sees only what a container chooses to publish.
- A request is at most 64 KiB, a response at most 256 KiB. Larger data goes by download.

## 2. Authentication

### 2.1 Envelope

A request and a response are each a COSE_Sign1 (C5 §3.3) with content type `edge-link-req` or `edge-link-res`, payload the deterministic CBOR of §3.1 or §3.2. It is the array of RFC 9052 §4.2 without a tag, which the Edge Data Model does not have, its unprotected header is empty, and it is deterministic CBOR itself.

### 2.2 Requests

- Signed by the device key. `kid` is the device id's first 8 bytes. The gateway takes the whole id from the payload, as two ids may begin alike (the first bytes of a UUID v7 are the time it was made), refuses a `kid` that does not agree with it, finds the device's public key (§8.2) and checks the signature before it believes anything else of the payload.
- The payload has `ctr`, a counter the device raises for every request and keeps in flash (reserving blocks of 64 and skipping to the next block after a restart, so flash is written once per 64 requests). The twin refuses a `ctr` ≤ the last it accepted: replay protection without clocks.
- A device that is revoked (C5 §2.3) or not known, and a signature that is wrong, are refused with HTTP 403 and no body, all three alike. Bytes that are no envelope of a request are refused with 400.

### 2.3 Responses

- Signed by a `server` key (C5 §3.1), and carry `req_hash`, the SHA-256 of the request's COSE bytes. The device refuses a response that does not answer its request.
- The response carries the server's time (`now_ms`), which the device uses to set its clock (§3.4).

### 2.4 An example

A request with the batch of §6.5.1 as message 7, and its response. The keys are those of tests 1 (the device) and 2 (the server) of RFC 8032 §7.1; the device is `01936f8e-2c00-7abc-8def-0123456789ab`. Made without the code that is tested against it.

The request, 328 bytes:

```
84581ca30127036d656467652d6c696e6b2d726571044801936f8e2c007abca058
e4a9617601626677a363736571016770656e64696e67f46776657273696f6e6530
2e312e306275708184076d74656c656d657472792f656e76583ea5616e04617382
a3616300616484190859010022616502a361630161648319019c082464736b6970
810261741b000001a19467e800617601626474192710006363747218406477616b
6568696e74657276616c666465766963655001936f8e2c007abc8def0123456789
ab666576656e74738068646f776e5f61636b006a73746174655f68617368582000
000000000000000000000000000000000000000000000000000000000000005840
d47ef4c7610d89e927efed769a4f94e91b79201326ee560f6cbf5a87742344500f
93910c0993d97ec7eae2a6a0d685c9128d3ad080813dcc698e5a8ed842bf0c
```

The response, 189 bytes, at 1793491260000:

```
84581ca30127036d656467652d6c696e6b2d726573044839f713d0a644253fa058
59a661760164646f776e80666e6f775f6d731b000001a19468d2606675705f6163
6b07687265715f6861736858207c30ebbd8df41dd83f017df5dfa918af85eccf1f
29fbadbd986edb84b2460f276a6576656e74735f61636b0058407e58647dfb58e3
b4e472a0a5a8e244ff9d6f9b5c02fa5161b6a192ec8303d5dc5ceef99bd1472c37
1526081b49d4fb00df18175bd268f0668eba4607a192870f
```

## 3. Sync

### 3.1 Request

```
{ "v": 1,
  "device": bytes(16),
  "ctr": int,
  "fw": { "version": text, "seq": int, "pending": bool },
  "goal_hash": bytes(32) | absent,      // hash of the goal the device holds
  "state_hash": bytes(32),               // hash of its current state document
  "state": { … } | absent,               // §5.2, only if state_hash changed since last acknowledged
  "events": [ … ],                        // §5.3, oldest first, at most 64
  "up": [ [seq, topic, payload, flags] ],// §6, messages to the cloud; payload: bytes
  "down_ack": int,                        // highest downlink seq applied
  "wake": text }                          // reason for this sync: boot, interval, trigger, request, safe_mode
```

### 3.2 Response

```
{ "v": 1,
  "req_hash": bytes(32),
  "now_ms": int,
  "goal": <COSE_Sign1 goal> | absent,     // only if different from goal_hash
  "state_ack": bytes(32) | absent,        // the state hash the twin stored
  "events_ack": int,                       // events taken, from the head of the list sent
  "up_ack": int | absent,                  // highest uplink seq applied; absent if there is nothing to acknowledge
  "down": [ [seq, topic, payload] ],       // §6
  "next_sync_ms": int | absent,            // a hint; the goal's interval otherwise
  "error": [code, text] | absent }
```

### 3.3 When a device syncs

- At boot, after a firmware update, when a container calls `edge-sys-cloud.request_sync`, when a `must arrive` message is queued and the device is awake, and every `sync_interval_ms` of the goal (default `max_offline_ms / 2`, at least 20 s).
- The supervisor keeps an **offline level** from the time since the last successful sync, as Artemis does: green below one **offline unit**, yellow from 1×, orange from 2× (runlevel 2), red from 3× (runlevel 1). The offline unit is `max(max_offline_ms, 4 × sync_interval_ms, 5 min)`: `max_offline_ms` itself for a device that sleeps for long, and never zero for an always-awake device (`max_offline_ms: 0`), which would otherwise be red at once, also right after a sync. Retries come every `sync_interval/2` in yellow and `/4` in orange and red, never more often than every 20 s. From one offline unit the supervisor also tries the recovery URLs in `edgecfg`, which serve a signed replacement for the control-plane address.
- The link's watchdog (C4 §10) restarts the device after `max(5 × max_offline, 2 h)` without a successful sync.

### 3.4 Time

The device sets its wall clock from `now_ms` of a verified response, corrected by half the round trip. Wall time is "synced" from then until the next restart; RTC keeps an estimate across deep sleep, which `wall_estimate_ms` gives (C2 §6.2), but it counts as unsynced until the next sync.

## 4. Goal

### 4.1 What it is

The goal is what the cloud wants the device to be. It is made per device by the control plane (§8.3) and signed with a `server` key. The device stores the last verified goal in flash and converges towards it, whether or not it is online.

### 4.2 Fields

```
{ "schema": 1,
  "device": bytes(16),
  "seq": int,                          // per device, monotonic; an older goal is refused
  "release": <COSE_Sign1 release manifest>,  // C5 §4.2, signed by a release key
  "manifests": [ <COSE_Sign1 manifest> ],    // every manifest the release names for this device's target
  "firmware": <COSE_Sign1 descriptor> | absent,
  "trust": <COSE_Sign1 trust document> | absent,   // only when newer than the device's
  "max_offline_ms": int,               // 0 = stay awake and use the stream
  "sync_interval_ms": int | absent,
  "containers": { hex(id): override },  // §4.3
  "untrusted_pins": [int],             // pins untrusted containers may be granted (C2 §5.3)
  "log_upload": text,                  // none, errors, all
  "dev_mode": { "token_hash": bytes(32), "until_ms": int } | absent,
  "allow_downgrade": [bytes(16)],      // container ids, C5 §6.4
  "mqtt": { text: broker } | absent,   // brokers for edge-sys-mqtt, by name (C3 §7.1)
  "espnow": espnow | absent }          // ESP-NOW radio setup (C2 §6.14)

broker = { "url": text,                // mqtt://, mqtts://, ws://, wss://
           "client_id": text | absent, // default: device id in hex
           "auth": { "user": text, "password": bytes } | { "cert": bytes, "key_ref": text } | "device" | absent,
                                       // "device": the device key signs the password (§6.4); only for the control plane
           "keepalive_s": int,         // default 120
           "control_plane": bool }     // true for wss://<control-plane>/v1/mqtt

espnow = { "channel": int,             // must equal the AP channel if Wi-Fi is connected
           "pmk": bytes(16) | absent,  // primary key; frames to peers with an lmk are encrypted
           "peers": [ { "mac": bytes(6), "lmk": bytes(16) | absent } ] }
```

Credentials in `mqtt` and keys in `espnow` are secrets. The goal travels signed over TLS; the device stores them in encrypted NVS (C5 §2.1) and gives them to no container.

The goal is the only object that combines a release with per-device data. The release and manifests inside it keep their own signatures, which the device checks against the trust document: the server key cannot replace them (C5 §3.3).

### 4.3 Per-device overrides

```
override = { "enabled": bool,           // false: DISABLED (C4 §3)
             "config": { … },            // merged over the manifest's config, key by key
             "runlevel": int,            // may lower, never raise above the manifest's
             "replace": "destructive" }  // absent by default; C5 §6.2.1. Refused for a critical container
```

Overrides are data. They can switch a container off, change its configuration or lower its priority; they cannot grant a capability, raise a limit, or name a module. `replace` gives up the rollback of that one container's updates on a device whose store cannot hold two of its images, and nothing else.

### 4.4 Reconciliation

On a new goal the supervisor:

1. checks `device`, `seq` and the server signature; then the trust document, if any;
2. **firmware first**: if `firmware` is present and differs from the running firmware, it updates the firmware (C5 §7) and does nothing else of this goal until it runs the new firmware;
3. otherwise computes, per container id, the difference between the release and what is installed, and applies it (C5 §6.1), downloads before stops;
4. applies overrides; sends `CONFIG` events to running containers whose config changed;
5. reports the resulting state at the next sync. A part that failed is reported in the state with its error; the rest of the goal is still applied.

## 5. State, events, logs, downloads

### 5.1 Principle

The device sends its state only when its hash changes, and the twin acknowledges the hash it stored. Events are sent until acknowledged.

### 5.2 State document

```
{ "schema": 1,
  "fw": { "version": text, "seq": int, "slot": int, "validated": bool },
  "goal_seq": int,
  "release": { "name": text, "seq": int } | absent,
  "containers": [ { "id": bytes(16), "name": text, "seq": int,
                    "state": text,              // C4 §3.1 names, lower case
                    "last_exit": int | absent,
                    "failures": int,
                    "error": [code, text] | absent,
                    "reported": { text: bytes } } ],   // keys set with edge:cloud@1.state_set
  "runlevel": int, "safe_mode": bool,
  "net": { "kind": text, "rssi": int | absent },
  "mem": { "budget": int, "used": int },
  "boot": { "count": int, "reason": text } }
```

### 5.3 Events

```
[ seq, at_ms_or_monotonic, kind, { … } ]
```

`kind` is one of `start`, `exit` (code, reason, trap kind, call stack summary), `escalate`, `update` (container or firmware, outcome), `manifest_refused` (rule V1–V12 of C1), `rollback`, `safe_mode`, `reboot` (reason). The supervisor keeps events in the RTC ring of C4 §3.5 and a flash ring of 128; the oldest are dropped first and the drop is itself an event.

### 5.4 Logs

When the goal says `log_upload` is `errors` or `all`, log lines are sent as events of kind `log` within the request size limit, oldest dropped first.

### 5.5 Downloads

`GET /v1/blob/<hex>` with `Edge-Device: <device id>` and `Edge-Auth: <ctr>.<signature over "blob" ‖ hex ‖ ctr>`. The gateway serves the blob from R2 if it belongs to the device's current goal, with `Range` support. Downloads do not go through RAVM actors: blobs are larger than RAVM's 1 MiB message limit, and serving them from the Worker costs no actor turns.

## 6. Messages

### 6.1 Topics

A topic is a text of levels separated by `/`, at most 8 levels and 128 bytes. Containers publish and subscribe with `edge:cloud@1` within their `cloud` grants (C2 §5.3).

| Direction | Topic | Example |
|---|---|---|
| Up | Anything granted by `publish` | `telemetry/env`, `inventory/weight`, `alarm/door` |
| Down | Must start with `cmd/{device}/` or `bcast/` | `cmd/{device}/display`, `bcast/greenhouse/config` |

### 6.2 Uplink

- Each message the device sends has a sequence number, which only rises: numbers are reserved in flash in blocks, as `ctr` is (§2.2), so a restart may leave a gap and never uses a number again. `must arrive` messages are stored in flash with theirs until acknowledged. Best-effort messages share the sequence and are kept in RAM only: a restart or a deep sleep loses those that were not acknowledged. A message that finds the queue full is not taken (`BUSY`), and none that was taken is dropped for it. *Not yet*: the gateway stores telemetry and acknowledges nothing behind any other message, so until there is a twin the device takes only topics whose first level is `telemetry` (`NOT_SUPPORTED` for the rest).
- The twin applies a message only if its `seq` is above the last it applied, and acknowledges with `up_ack`. The device then drops everything up to `up_ack`. Duplicates from a retried request are ignored: **at-least-once transmission, exactly-once application**.

### 6.3 Downlink

- The twin queues messages for the device with consecutive sequence numbers and sends those above the device's `down_ack`, oldest first, within the response size.
- What `down_ack` means depends on the message's class, as in the uplink:
  - **Best effort**: the device gives it to the mailboxes of the containers subscribed to its topic, or holds it 30 s for a container that a `cloud` trigger starts (C4 §6.1), then acknowledges. A device that restarts before a container read it has lost it: **at most once**.
  - **Must arrive**: the device writes it to its downlink journal in flash, and acknowledges only then: `down_ack` says the message is stored on the device, not that anything acted on it. It is given to each subscribed container, which confirms with `edge:cloud@1.ack` when it has acted (C2 §6.11); the journal drops the message when every subscribed container has confirmed, or when it is older than 24 h, or than the `expires_ms` its sender gave it. After a restart of the container or of the device, what is not confirmed is given again, with the same sequence number, which `edge:cloud@1.seq` returns: **at least once** to the container, which must recognise a repeat if acting twice would matter. A journal that is full refuses the message, which the twin keeps and sends again.
- The twin keeps at most 256 messages or 64 KiB per device; beyond that the oldest best-effort messages are dropped and counted, and a new `must arrive` message is refused to its sender with `BUSY`.

### 6.4 MQTT over WebSocket

The control plane is also an MQTT broker, over WebSocket only (§1), on the same topics as §6.1.

**Clients and authentication**

| Client | Username | Password | Topics it may use |
|---|---|---|---|
| An edge device (through `edge-sys-mqtt`, broker with `auth: "device"`) | Device id, hex | COSE_Sign1 by the device key over `{device, ctr, "mqtt"}` (§2.2); the `ctr` stops replay | The device's twin applies the union of its containers' `mqtt` grants (C2 §5.3) and the down topics of §6.1 for itself |
| An MQTT device without the edge runtime | Its id, registered through the command API (§10) | A token issued with it | An ACL stored with its registration |
| A dashboard, Node-RED, an ERP | API client id | API token (§10) | The token's ACL |

**Protocol**

- MQTT 3.1.1 and 5.0. Maximum packet size 64 KiB, announced in CONNACK for MQTT 5.
- QoS 0, 1 and 2. QoS 2 is exactly-once per session: the session actor (§8.1) stores the packet ids it has received until PUBREL.
- Retained messages: the last retained message of each topic is kept by its topic actor and sent on subscribe.
- Last will: published by the session actor when the connection ends without DISCONNECT or its keepalive passes.
- Persistent sessions (`clean session` 0 / `clean start` false): subscriptions and QoS 1/2 messages queued while away are kept for `session_expiry` (at most 7 days, default 1 day), within the downlink limits of §6.3.
- Wildcards `+` and `#` as in §6.1. Topics starting with `$` are reserved: `$SYS/` is read-only status; `$share/<group>/<filter>` is a shared subscription, served as a consumer group of §9 so the group's members divide the messages.
- **One topic space.** A message a container publishes with `edge:cloud@1` reaches MQTT subscribers of that topic (telemetry by the gateway, §6.5.7); a message an MQTT client publishes to `cmd/<device-id-hex>/…` reaches that device's containers through its twin, by the link or by MQTT, whichever the device uses. Per-device ordering of §6.2 holds for each path; between the two paths there is no order.
- Keepalive: at least 60 s; edge devices default to 120 s. Whether a hibernating connection object can answer PINGREQ without waking (and being billed) must be measured before this is fixed (§11).

**Which to use from an edge device**

| Need | Use |
|---|---|
| Fleet management: goal, state, updates, events | The link (§3). Always |
| Telemetry and commands with a battery device that sleeps | The link: one round trip per wake |
| Messages to and from other MQTT clients, or a device that stays awake and wants sub-second delivery | MQTT to the control plane |
| Two devices on one site, also when the internet is down | A local broker (C3 §7.1) or ESP-NOW (C2 §6.14) |

### 6.5 Telemetry

*State: the database takes a batch and refuses what is none (`timeseries/README.md`, checked against the example below). So does the gateway ([gateway.md](../gateway.md)). Neither is deployed; the device and `wall_estimate_ms` are not built.*

A message whose topic is `telemetry` or begins with `telemetry/` is a **batch**: many readings of a device's sensors, a time and a number each. It goes to the time-series database ([`/timeseries`](../../../timeseries/README.md)). A message on any other topic is opaque, as before.

Many readings are sent at once because an arrival costs the database at least one row written, however much it brings. A device that sends 240 readings in a sync writes some 81 times fewer rows than one row a reading; one that sends 4 at a time saves less than 4 times (`timeseries/research.md` §3, §8).

#### 6.5.1 The batch

One map under the Edge Data Model (C3 §2). A decoder takes any valid form; an encoder should write the deterministic one.

```
batch  = { "v": 1,                     // version of this layout
           "t": int,                   // time of the first row, Unix ms (§6.5.3)
           "n": int,                   // rows, 1 to 4,096
           "dt": int | [int] | absent, // ms from each row to the next: one for all, or n − 1 of them.
                                       //   Each at least 1. Absent only if n is 1.
                                       //   At most 7 days from the first row to the last
           "s": [ series ] }           // 1 to 64, no channel twice

series = { "c": int,                   // channel, 0 to 63 (§6.5.2)
           "e": int | absent,          // decimals, 0 to 6; 0 if absent
           "d": [int],                 // whole numbers: the first, then each as the difference from the one before
           "f": [float],               // or the values as floats
           "skip": [int] | absent }    // rows this series has no value for, from 0, rising
```

- **A row is one time** at which the device read its sensors. Every series has a value for each row, in their order, but for those in `skip`. So `d` or `f`, exactly one of them, has `n` less the length of `skip` entries, and at least one.
- **At most 7 days in a batch**, because a write into a day that is over has the database summarize it again, three rows for each channel. A device that was away longer sends several.
- `e` goes with `d` only.
- **`d` with `e`**: the value is the running sum of `d` divided by 10^`e`. A sensor that gives 21.37 sends 2137 with `e` 2. The running sum stays within ±2⁵³. This is the form to use: a slow sensor takes one byte or two for each reading, and a float nine.
- **`f`** is for numbers that are no decimals of up to 6 places.
- An unknown key is ignored, so more may be added. An unknown `v` is refused.

An example, 62 bytes. Channel 0 at four times, 10 s apart: 21.37, 21.38, 21.38, 21.35. Channel 1, without the third: 412, 420, 415:

```
{ "v": 1, "t": 1793491200000, "n": 4, "dt": 10000,
  "s": [ { "c": 0, "e": 2, "d": [2137, 1, 0, -3] },
         { "c": 1, "d": [412, 8, -5], "skip": [2] } ] }

a5616e04617382a3616300616484190859010022616502a361630161648319019c
082464736b6970810261741b000001a19467e800617601626474192710
```

What batches of made-up readings take:

| Rows × series | Readings | Bytes | With a `dt` for each row | The same as JSON objects |
|---|---|---|---|---|
| 1 × 4 | 4 | 70 | 70 | 145 |
| 5 × 4 | 20 | 92 | 102 | 721 |
| 30 × 8 (5 minutes, every 10 s) | 240 | 408 | 494 | 8,697 |
| 360 × 8 (an hour, every 10 s) | 2,880 | 3,656 | 4,733 | 104,331 |

An hour of 8 sensors is within the default `message_bytes` of 4,096 (C1 §8) if the rows are even. A batch is at most `message_bytes` of its container, and a request 64 KiB (§1).

#### 6.5.2 Channels

- A **channel** is a number for one quantity of the device, such as its air temperature. **It belongs to the device and not to the topic or the container**: two containers of a device must not use the same. A channel is never given another meaning, as its old readings stay.
- What a channel is, is said once and not in each batch: the container sets the key `channels` of its reported state (`state_set`, C2 §6.11), which is sent when it changes:

```
{ int: { "name": text, "unit": text } }     // { 0: { "name": "air", "unit": "Cel" } }
```

  Units are those of SenML (RFC 8428 §12.1): `Cel`, `%RH`, `V`, `kg`. The database keeps numbers only; whoever shows them takes names and units from the twin.

#### 6.5.3 Time

**Every time is Unix milliseconds, set by the device, once.** A batch that is sent again has the same bytes, so the database sees the same readings and changes nothing. A time worked out at arrival would differ at each attempt and store a reading twice.

- A container takes the time of a reading from `edge:time@1.wall_ms`. While that is `NOT_SUPPORTED`, it keeps its readings by `monotonic_us` and gives them their times when it is there.
- **That does not work for a device that sleeps.** After deep sleep wall time is unsynced until the next sync (§3.4), and what was read on waking should go with that very sync. So it takes `wall_estimate_ms` (C2 §6.2), the time by the RTC since the last sync. It drifts, by how much is to be measured; telemetry bears a second, and what needs true time uses `wall_ms`.
- Rows rise in time within a batch. Batches may come late and in any order.
- **A device never gives one time two values.** The one that arrives last would stay, and a request that was held up may arrive after a later one.
- The database leaves out a reading more than 10 minutes ahead of its clock, and one of a day whose readings were deleted.

#### 6.5.4 Who it is from

A batch does not name its device: the link knows it by the signature (§2.2) and MQTT by the session (§6.4), so no device can write for another. The device's registration says where its readings go:

| | |
|---|---|
| `site` | The name of the database object: the place the device stands in, or the device itself if it has none |
| `source` | Its number there, 0 to 32,767. Never given to another device, as its readings stay |

Devices whose readings are asked for together belong in one site. An object is made near whoever asks for it first and does not move afterwards, so the site is made with a location hint near the devices and the people who look at them, when its first device is registered.

#### 6.5.5 The way in

1. The gateway verifies the request (§2.2).
2. It writes each batch to the object of the site. The write is durable when it is answered.
3. Only then does the twin get the request, with the telemetry messages as `[seq, topic]` and without their payloads, so that it moves its mark and acknowledges them.

- **An acknowledged reading is stored.** If step 2 fails, the request fails and the device sends it again.
- **Twice is once**: if step 3 fails after step 2, the same readings are written again, which changes nothing and costs no row. The same holds for a request that is replayed, whose `ctr` only the twin checks.
- The readings cost the twin nothing beyond the turn a sync has anyway, and need nothing of RAVM's M8.
- Over MQTT the payload is the same batch. The connection object does step 2 before it answers with PUBACK or PUBCOMP.

#### 6.5.6 What is wrong

A batch that is not of this layout is refused whole: nothing of it is stored. **It is acknowledged all the same**, or the device would send it for ever, and is counted in the twin with the reason (`cbor`: not one value of the Edge Data Model; `version`; `layout`), as are the readings the database left out (`old`, `wrong_time`). A container finds a fault in development by these counts.

Checked are: the types and limits of §6.5.1; that `d` or `f` is as long as it must be; that every row and sum stays in range. A time the database cannot hold is not a fault of the layout: that reading is left out and counted.

A telemetry message may be `must arrive` or best effort (C2 §6.11). Best effort is right for most: flash is worn by each batch that is kept.

#### 6.5.7 What was decided

On 27 December 2026:

| | Question | Decided |
|---|---|---|
| 1 | Plain CBOR arrays, or the packed bytes of the database itself? | **CBOR.** Any language has it and a person can read it. Packed bytes would save little and tie each device to how the database stores |
| 2 | How does a device that sleeps date its readings? | **`wall_estimate_ms`**, a function of C2 §6.2 |
| 3 | What stores the readings, the gateway or the twin? | **The gateway, before the twin sees the request.** It is cheaper and works before M8. The price: what else wants a telemetry message, such as an MQTT subscriber, is given it by the gateway and not by the twin's topics |
| 4 | An object for a site or for a device? | **A site**, if the devices belong together: one place to ask, and one object awake. A lone device is its own |
| 5 | Channels as names or as numbers? | **Numbers**, with names in the reported state. A name in each batch costs more than its readings |

SenML (RFC 8428) is the standard for such data and was not taken: it has a map for each reading, some ten times the bytes. Its units are used.

## 7. Documents as RAVM terms

The gateway decodes a request's CBOR and gives it to RAVM in RTF, in the External context (RAVM contract 02 §5). The mapping is fixed:

| Edge Data Model | RAVM term |
|---|---|
| Integer | Integer |
| Float | Float |
| `true`, `false` | Atoms `true`, `false` (pre-registered in every shard) |
| `null` | Refused (C3 §2.4): the gateway answers `INVALID_ARGUMENT` |
| Text, Bytes | Binary |
| Array | List, or Nil if empty |
| Map | Map with the same keys mapped as above |

- A map never has a Text key and a Bytes key at once (C3 §2.1), so no two keys of a document become the same Binary. The gateway refuses a document that has both with `INVALID_ARGUMENT`. Whether a Binary was Text or Bytes is not kept: a twin that needs to know takes it from the schema of the topic.
- **No other atoms are made from device input.** Map keys stay Binaries, not atoms: RAVM's External context accepts only atoms a shard already knows, and its atom table is bounded (RAVM contract 02 §5). The twin's code matches on Binary keys.
- No Pid, Reference, Capability or Closure can be expressed, so a device cannot forge identity in RAVM.
- RAVM to CBOR is the reverse; an Atom other than `true`/`false` is sent as Text of its name, a Tuple as an Array.
- A converted request must be within RAVM's `max_message_bytes` (1 MiB); with the 64 KiB request limit of §1 it always is.

## 8. The control plane on RAVM (design)

### 8.1 Actors

```
                      Gateway Worker
   /v1/link ─ verify device signature ─ slot(device_id) ─► shard S
   /v1/blob ─ R2 (no actor)                                  │
   /v1/api  ─ operator / ERP API (§10) ──────────────────────┤
   /v1/mqtt ─ MQTT connection object (one per client) ───────┤
                                                             ▼
  shard S:  fleet_dir (named root actor)
               │  Map: device_id (Binary) → twin Pid
               ▼
            twin(device)  durable, passivated when idle
               │  goal, state, ctr, uplink mark, downlink queue
               ├──► rollout(group)   durable: which release each device should get
               └──► topic partitions (§9) ──► consumers, ERP connectors (§10)
```

| Actor | Tier | Holds | Count |
|---|---|---|---|
| `fleet_dir` | durable, named | Map from device id to twin Pid | One per shard |
| twin | durable | Last request `ctr`; goal and its hash; state and its hash; uplink mark; downlink queue; last events | One per device |
| group | durable, named per group via its own directory entry | Members, current release, rollout plan (cohorts, percent, pause on failure rate) | One per device group |
| release registry | durable, named | Signed releases known to the fleet (blobs themselves in R2) | One per namespace |
| topic partition | durable | §9 | Per topic × partition |
| connector | durable, supervised | §10 | Per ERP integration |
| MQTT session | durable, passivated when idle | Subscriptions, QoS 1/2 messages in flight and queued, QoS 2 packet ids, will, expiry. For an edge device, its twin plays this part | One per MQTT client with a session |

**The MQTT connection object** is not a RAVM actor. A WebSocket must end in a Durable Object, and holding thousands of sockets is not what a RAVM shard is for. So each MQTT client's socket ends in a small Durable Object written in TypeScript beside the gateway, using WebSocket hibernation. It parses MQTT packets, turns them into requests to the client's session actor (CONNECT, PUBLISH, SUBSCRIBE, PUBACK, …; payloads as Binaries, §7), and writes the session actor's answers and deliveries back as packets. The session state lives in RAVM, so a connection object that is evicted loses nothing but the socket, and the client reconnects to its session.

### 8.2 Why a directory, not names

*Decided on 27 December 2026: the register of devices (id, public key, site, source, revoked) is in D1 and is asked by the gateway ([gateway.md](../gateway.md)). `fleet_dir` keeps only the map from a device to its twin. Until there are twins the gateway keeps no `ctr` and no mark, stores telemetry only, and acknowledges nothing from the first message on that is something else, with the error `NOT_SUPPORTED`.*

RAVM names are atoms, registered per shard (RAVM contract 05 §6), atoms cannot be made from data, and an outside request may only use atoms a shard already knows (contract 02 §5). Device ids must therefore not become names. Instead:

1. The gateway hashes the device id to a slot (RAVM specification §10.3) and sends the request to the shard that holds it, addressed to the named actor `fleet_dir`, with the device id as a Binary.
2. `fleet_dir` looks up the twin's Pid in its map, spawning the twin on first contact (from an identity record of C5 §2.1), and forwards.
3. The twin answers; the answer goes back through the gateway.

So every twin of a slot lives in one shard, its directory's, and a sync is local messages only: no cross-shard traffic on the hot path.

The directory's map grows with the devices of its shard. Until RAVM issue #75 lets `MAP_PUT` share structure, adding a device copies the map, and its state counts against `max_state_bytes` (8 MiB): about 100 bytes a device, so tens of thousands of devices per shard before the map must be split, for example into one directory actor per slot of the shard.

### 8.3 A sync, step by step

1. Device → gateway: signed request.
2. Gateway: verifies the signature with the public key of the register (§8.2), stores the telemetry (§6.5.5), converts CBOR to RTF (§7), routes to shard S.
3. `fleet_dir` → twin: the request.
4. Twin, in one turn: checks `ctr`; applies uplink messages above its mark (sends each to its topic partition); stores the state if its hash changed; takes events; computes whether the device's goal changed (it holds the goal its group gave it); builds the response; commits. RAVM commits the turn's state and its sends together (RAVM specification §8.3), so an acknowledgement is never sent for something not stored.
5. Gateway: signs the response with the server key (a Cloudflare secret, never in RAVM state), returns it.

The goal is built by the group actor when a rollout reaches the device and sent to the twin, which holds it until the next sync. The signature of the goal is made by the gateway when it leaves, so no actor holds a private key.

### 8.4 Cost

A sync is one or two durable turns of the twin (RAVM measured a durable turn at two to four rows written, platform.md §5). A device that syncs every 5 minutes is about 288 syncs a day. Twins of sleeping devices are passivated and cost storage only. Telemetry is batched on the device (§6.5) rather than sent as one sync for each reading.

## 9. Topics: the broker (design)

The same actors grow into a message broker in the manner of Kafka (partitioned logs, consumers with offsets) and RabbitMQ (queues with acknowledgements), which is the "event streaming" RAVM's specification places on top of its library.

| Concept | As RAVM actors |
|---|---|
| Topic | A named root actor holding its configuration: partition count, retention, schema |
| Partition | A durable actor holding the open segment (the last up to ~512 KiB of records) and the index of sealed segments. Key → partition by hash, so one device's messages stay in order |
| Sealed segment | An immutable blob in R2, written by an asynchronous host call (RAVM M8) when the open segment is full |
| Offset | (partition, sequence) |
| Consumer group | A durable actor holding each partition's committed offset for the group, and which consumer has which partition |
| Queue (RabbitMQ style) | A durable actor with a bounded backlog, delivery to one consumer at a time, ack and redelivery after a timeout; dead-letter to another queue after N attempts |
| Backpressure | RAVM's mailbox limits (`mailbox_full`) and outbox limits; producers see `BUSY` (§6.3) |
| MQTT subscription | A session actor registered with each topic it matches; wildcard filters are kept by a per-shard subscription index actor that topics ask on publish |
| MQTT retained message | One per topic, in the topic actor |
| MQTT shared subscription (`$share`) | A consumer group whose members are sessions |

Delivery inside the broker is at-least-once with exactly-once application per partition, from RAVM's shard channels (RAVM specification §10.2): a partition applies a batch from a twin's shard only above its stored mark.

## 10. ERP and other systems (design)

An ERP meets the control plane in three ways. All go through the gateway; none touch a device directly.

| Way | Direction | How | Delivery |
|---|---|---|---|
| **Command API** | ERP → fleet | `POST /v1/api/…` with an API token (or Cloudflare Access): assign a release to a group, change a device's config override, send a message to `cmd/{device}/…`, read a twin's state | Synchronous answer once the twin's turn committed |
| **Webhook connector** | Fleet → ERP | A connector actor consumes a topic as a consumer group and POSTs each record (or batch) to the ERP with an asynchronous `fetch` host call (RAVM M8), with `Idempotency-Key: <topic>/<partition>/<offset>`; it commits the offset only after a 2xx; supervised with backoff | At-least-once; the key lets the ERP drop duplicates |
| **Pull API** | ERP ← fleet | `GET /v1/api/topics/<t>/partitions/<p>?from=<offset>&max=<n>` and `POST …/commit` for a consumer group: the Kafka consumer protocol in HTTP form | At-least-once; ERP keeps or commits offsets |

Example: a shelf scale container publishes `inventory/weight {sku, grams}`. The topic's ERP connector posts a stock movement to the ERP. When stock is low the ERP calls the command API to send `cmd/{device}/display {text: "Reorder sent"}`, which the twin queues and the device receives at its next sync, or within a second on the stream.

## 11. What RAVM must provide, and when

| Needed | RAVM milestone | Until then |
|---|---|---|
| Durable actors, supervision, passivation, persistence | Done (M4, M5) | — |
| Running in a Durable Object; module loading | M6 | Develop the twin against the native host of `ravm-host` |
| A request from outside with an answer, addressed by name (the gateway, RAVM issue #132) | M6 | The M6a "door" (a request is an actor spawned from outside and answered with how it ended) is enough for a prototype |
| A twin sending to a partition or group in another shard | M7 (shard channels) | Keep topics and groups in the same shard as their twins: one shard per small fleet |
| `fetch` (ERP webhooks) and R2 (sealed segments) from actors | M8 (asynchronous host calls) | The Worker reads topics through the API and calls the ERP itself |
| Quotas per namespace, overload behaviour | M9 | Limit at the gateway |
| Signing responses | Never in RAVM: the gateway holds the server key | — |
| MQTT over WebSocket (§6.4): connection objects with hibernation; whether PINGREQ can be answered while hibernating, and what a held connection costs | An experiment in `cloudflare/experiments/` in the manner of M6a, before §6.4's keepalive rule is fixed | Clients with long keepalive; MQTT only for devices that stay awake |
| Sessions and wildcard subscriptions across shards | M7 | One shard per small fleet, as above |
