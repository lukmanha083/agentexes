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

A request and a response are each a COSE_Sign1 (C5 §3.3) with content type `edge-link-req` or `edge-link-res`, payload the deterministic CBOR of §3.1 or §3.2.

### 2.2 Requests

- Signed by the device key. `kid` is the device id's first 8 bytes; the gateway finds the device's public key from its id (§8.2) and checks the signature before anything else.
- The payload has `ctr`, a counter the device raises for every request and keeps in flash (reserving blocks of 64 and skipping to the next block after a restart, so flash is written once per 64 requests). The twin refuses a `ctr` ≤ the last it accepted: replay protection without clocks.
- A revoked device (C5 §2.3) is refused with HTTP 403 and no body.

### 2.3 Responses

- Signed by a `server` key (C5 §3.1), and carry `req_hash`, the SHA-256 of the request's COSE bytes. The device refuses a response that does not answer its request.
- The response carries the server's time (`now_ms`), which the device uses to set its clock (§3.4).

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
  "up": [ [seq, topic, payload, flags] ],// §6, messages to the cloud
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
  "up_ack": int,                           // highest uplink seq applied
  "down": [ [seq, topic, payload] ],       // §6
  "next_sync_ms": int | absent,            // a hint; the goal's interval otherwise
  "error": [code, text] | absent }
```

### 3.3 When a device syncs

- At boot, after a firmware update, when a container calls `edge-sys-cloud.request_sync`, when a `must arrive` message is queued and the device is awake, and every `sync_interval_ms` of the goal (default `max_offline_ms / 2`, at least 20 s).
- The supervisor keeps an **offline level** from the time since the last successful sync, as Artemis does: green below one **offline unit**, yellow from 1×, orange from 2× (runlevel 2), red from 3× (runlevel 1). The offline unit is `max(max_offline_ms, 4 × sync_interval_ms, 5 min)`: `max_offline_ms` itself for a device that sleeps for long, and never zero for an always-awake device (`max_offline_ms: 0`), which would otherwise be red at once, also right after a sync. Retries come every `sync_interval/2` in yellow and `/4` in orange and red, never more often than every 20 s. From one offline unit the supervisor also tries the recovery URLs in `edgecfg`, which serve a signed replacement for the control-plane address.
- The link's watchdog (C4 §10) restarts the device after `max(5 × max_offline, 2 h)` without a successful sync.

### 3.4 Time

The device sets its wall clock from `now_ms` of a verified response, corrected by half the round trip. Wall time is "synced" from then until the next restart; RTC keeps an estimate across deep sleep but it counts as unsynced until the next sync.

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

- Each message the device sends has a sequence number, consecutive per device, kept across restarts for `must arrive` messages (which are stored in flash until acknowledged). Best-effort messages share the sequence but are dropped from RAM when the queue is full or the device sleeps.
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
- **One topic space.** A message a container publishes with `edge:cloud@1` reaches MQTT subscribers of that topic; a message an MQTT client publishes to `cmd/<device-id-hex>/…` reaches that device's containers through its twin, by the link or by MQTT, whichever the device uses. Per-device ordering of §6.2 holds for each path; between the two paths there is no order.
- Keepalive: at least 60 s; edge devices default to 120 s. Whether a hibernating connection object can answer PINGREQ without waking (and being billed) must be measured before this is fixed (§11).

**Which to use from an edge device**

| Need | Use |
|---|---|
| Fleet management: goal, state, updates, events | The link (§3). Always |
| Telemetry and commands with a battery device that sleeps | The link: one round trip per wake |
| Messages to and from other MQTT clients, or a device that stays awake and wants sub-second delivery | MQTT to the control plane |
| Two devices on one site, also when the internet is down | A local broker (C3 §7.1) or ESP-NOW (C2 §6.14) |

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
| `fleet_dir` | durable, named | Map from device id to twin Pid, and each device's public key and status | One per shard |
| twin | durable | Last request `ctr`; goal and its hash; state and its hash; uplink mark; downlink queue; last events | One per device |
| group | durable, named per group via its own directory entry | Members, current release, rollout plan (cohorts, percent, pause on failure rate) | One per device group |
| release registry | durable, named | Signed releases known to the fleet (blobs themselves in R2) | One per namespace |
| topic partition | durable | §9 | Per topic × partition |
| connector | durable, supervised | §10 | Per ERP integration |
| MQTT session | durable, passivated when idle | Subscriptions, QoS 1/2 messages in flight and queued, QoS 2 packet ids, will, expiry. For an edge device, its twin plays this part | One per MQTT client with a session |

**The MQTT connection object** is not a RAVM actor. A WebSocket must end in a Durable Object, and holding thousands of sockets is not what a RAVM shard is for. So each MQTT client's socket ends in a small Durable Object written in TypeScript beside the gateway, using WebSocket hibernation. It parses MQTT packets, turns them into requests to the client's session actor (CONNECT, PUBLISH, SUBSCRIBE, PUBACK, …; payloads as Binaries, §7), and writes the session actor's answers and deliveries back as packets. The session state lives in RAVM, so a connection object that is evicted loses nothing but the socket, and the client reconnects to its session.

### 8.2 Why a directory, not names

RAVM names are atoms, registered per shard (RAVM contract 05 §6), atoms cannot be made from data, and an outside request may only use atoms a shard already knows (contract 02 §5). Device ids must therefore not become names. Instead:

1. The gateway hashes the device id to a slot (RAVM specification §10.3) and sends the request to the shard that holds it, addressed to the named actor `fleet_dir`, with the device id as a Binary.
2. `fleet_dir` looks up the twin's Pid in its map, spawning the twin on first contact (from an identity record of C5 §2.1), and forwards.
3. The twin answers; the answer goes back through the gateway.

So every twin of a slot lives in one shard, its directory's, and a sync is local messages only: no cross-shard traffic on the hot path.

The directory's map grows with the devices of its shard. Until RAVM issue #75 lets `MAP_PUT` share structure, adding a device copies the map, and its state counts against `max_state_bytes` (8 MiB): about 100 bytes a device, so tens of thousands of devices per shard before the map must be split, for example into one directory actor per slot of the shard.

### 8.3 A sync, step by step

1. Device → gateway: signed request.
2. Gateway: verifies the signature with the public key it caches from `fleet_dir` (first contact: asks it), converts CBOR to RTF (§7), routes to shard S.
3. `fleet_dir` → twin: the request.
4. Twin, in one turn: checks `ctr`; applies uplink messages above its mark (sends each to its topic partition); stores the state if its hash changed; takes events; computes whether the device's goal changed (it holds the goal its group gave it); builds the response; commits. RAVM commits the turn's state and its sends together (RAVM specification §8.3), so an acknowledgement is never sent for something not stored.
5. Gateway: signs the response with the server key (a Cloudflare secret, never in RAVM state), returns it.

The goal is built by the group actor when a rollout reaches the device and sent to the twin, which holds it until the next sync. The signature of the goal is made by the gateway when it leaves, so no actor holds a private key.

### 8.4 Cost

A sync is one or two durable turns of the twin (RAVM measured a durable turn at two to four rows written, platform.md §5). A device that syncs every 5 minutes is about 288 syncs a day. Twins of sleeping devices are passivated and cost storage only. Telemetry at high rates should be batched on the device (many uplink messages per sync) rather than sent as one sync each.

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
