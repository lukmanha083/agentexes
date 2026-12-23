# Contract C3 — Service IPC

**Status:** Proposed
**Version:** IPC 1 (runtime ABI 1.0)
**Depends on:** C1 (service grants, limits), C2 (`edge:ipc@1`)

Containers share no memory. They cooperate by messages, and on top of messages by **services**: versioned interfaces that one container provides and others call. The model is Toit's (selector, provider, client, resource, notification), re-implemented, with what Toit lacks: discovery is checked against the manifest, so no container can hijack another's service, and calls can carry deadlines.

---

## 0. Choices made here

| # | Choice | Section |
|---|---|---|
| I1 | **The host stamps the sender.** A receiver learns the sender's pid and gid from the host, never from the payload | §3 |
| I2 | **One data model, the Edge Data Model**, a strict CBOR subset whose values map onto RAVM terms without loss, so the same payload can go to another container or to the cloud | §2 |
| I3 | **Messages are copied.** Payloads are copied into the receiver's mailbox; no memory is shared in IPC 1 | §3 |
| I4 | **Toit's RPC shapes and procedure numbers are kept** (request, reply, cancel, notify; open 300, close 301, invoke 302, close-resource 303) | §4, §5 |
| I5 | **Discovery is a host function and is checked against `services.provides` and `consumes`** | §6 |
| I6 | **Death is always reported.** Every pending call to a dead provider fails; every resource of a dead client is closed | §8 |

## 1. Model

```
 client instance                 host (system manager)               provider instance
 ───────────────                 ─────────────────────               ─────────────────
 discover(uuid) ───────────────► grants checked, candidates ──►
 send(provider, REQUEST[OPEN])─► stamp sender, copy, enqueue ──────► recv → handle OPEN
                                                              ◄───── send(client, REPLY)
 recv ◄────────────────────────── stamp, copy, enqueue
 send(REQUEST[INVOKE m args]) ──► … ──────────────────────────────► handle(method m)
```

Everything above `send` and `recv` is guest library code (C, Rust, Zig): the frames of §4 and §5 are what two libraries must agree on. The host knows message types, sizes and senders, enforces discovery grants and reports death; it does not parse RPC payloads.

## 2. The Edge Data Model

### 2.1 Values

| Value | CBOR | RAVM term (C6 §7) |
|---|---|---|
| Integer −2⁶³ … 2⁶³−1 | major 0 / 1 | Integer |
| Float, finite, not −0.0 | major 7, 64-bit only | Float |
| Bool | `false` / `true` | Atom `false` / `true` |
| Null | `null` | Atom `nil` (device side only, §2.4) |
| Bytes | major 2 | Binary |
| Text (valid UTF-8) | major 3 | Binary |
| Array | major 4 | List (Nil if empty) |
| Map | major 5, keys Integer, Bytes or Text | Map |

Not allowed: a map with both a Text key and a Bytes key (both become a Binary in RAVM, where two such keys with the same bytes would be one, C6 §7), tags (major 6), indefinite lengths, `undefined`, simple values other than `false`/`true`/`null`, half and single floats, integers outside i64, NaN, ±∞, −0.0, duplicate map keys, and maps whose keys are arrays, maps, floats or bools. These limits are the RAVM term model's (RAVM contract 01): integers are i64, floats are finite and never −0.0.

### 2.2 Limits

| Limit | Value |
|---|---|
| Nesting depth | 16 when decoding; an encoder must not produce more than 8 |
| One text or bytes | ≤ `limits.message_bytes` |
| Entries in one array or map | ≤ 4,096 |
| One message | ≤ the smaller of the sender's and the receiver's `message_bytes` |

### 2.3 Deterministic encoding

An encoder writes the shortest form of every length and integer (RFC 8949 §4.2.1 core deterministic encoding), and map keys sorted by their encoded bytes (bytewise lexicographic). A decoder must reject anything else where the contract says a document is deterministic (manifests, goals, state and anything signed or hashed). It may accept non-shortest forms in plain IPC payloads, which no one hashes; IPC 1 libraries should still encode deterministically.

### 2.4 Null and text across the cloud link

RAVM has no null and no string type. So:

- **Null** never leaves the device: `edge:cloud@1` refuses a payload that contains it (`INVALID_ARGUMENT`). Inside the device it is allowed.
- **Text and bytes** both become a Binary in RAVM. What comes back from the cloud is bytes; a document's schema says which fields are text, and the guest library decodes them as such. Documents of C6 give the type of every field.

## 3. Transport

### 3.1 Addressing

A message goes to a pid. Pids come from discovery (§6), from the sender of a message received, from `spawn`, or are the system manager's pid 1. A pid is never reused while the device runs, so a message to a dead pid fails rather than reaching a stranger.

### 3.2 `send`

```
edge:ipc@1.send(pid, type, ptr, len) -> status
```

| Result | When |
|---|---|
| `OK` | The message is in the receiver's mailbox |
| `NO_SUCH_PROCESS` | `pid` is not running |
| `INVALID_ARGUMENT` | `type` is one a guest may not send (§3.5), or `len` > `message_bytes` of the sender or of the receiver |
| `BUSY` | The receiver's mailbox is full (§3.3). Nothing was queued |
| `PERMISSION_DENIED` | The sender may not send to this receiver (§3.6) |

The host does not decode the payload. It copies `len` bytes into a buffer owned by the receiver's mailbox, charged to the receiver's `mailbox_bytes`, and wakes the receiver with a `MESSAGE` event.

### 3.3 Mailboxes and backpressure

- Each instance has one mailbox, bounded by `mailbox_bytes` and `mailbox_count` of its manifest. A device short of memory may refuse with `BUSY` before these are reached (C2 §6.5).
- A full mailbox refuses with `BUSY`; the sender decides whether to retry. This differs from RAVM, which fails the sending turn: on a device the sender is often a driver loop that must not die because a consumer is slow.
- Messages the host itself makes (TERMINATED, and the reply it makes for a dead provider, §8) are never refused and take no room in the mailbox: the host does not queue their bytes. It marks the entry it already keeps, of the watch or of the outstanding request, and makes the message when the receiver calls `recv` and its mailbox holds no message from the dead pid, so that what the pid sent before it ended is read first. How many can be waiting is bounded by `limits.watches` and `limits.pending_calls` (C1 §8), which bound those tables.

### 3.4 Ordering and delivery

- Between one sender instance and one receiver instance, messages are received in the order they were sent.
- A message in a mailbox is delivered, unless the receiver ends first. Mailboxes are in RAM: a reboot loses them. Anything that must survive a reboot is written to `kv` by its owner.

### 3.5 Message types

`type` is a `u32`. Types 0–63 are reserved for this contract; a guest may send only those marked "guest". Types 64 and up are free for applications.

| Type | Name | Sent by | Payload |
|---|---|---|---|
| 0 | `TERMINATED` | host | `[pid, gid, exit_code]` (§8) |
| 1 | `SPAWNED` | host | `[pid, gid]` (to the spawner) |
| 2 | `TRACE` | guest | `[level, text]` to the system manager; equivalent to log |
| 3 | `RPC_REQUEST` | guest | §4.1 |
| 4 | `RPC_REPLY` | guest, host | §4.1 |
| 5 | `RPC_CANCEL` | guest | §4.1 |
| 6 | `RPC_NOTIFY_TERMINATED` | host | `pid`: a watched client or provider ended |
| 7 | `RPC_NOTIFY_RESOURCE` | guest | §5.5 |
| 8 | `CLOUD` | host | A message from the cloud, for supervisor-side routing (C6 §6) |
| 9–63 | reserved | — | Refused with `INVALID_ARGUMENT` |

### 3.6 Who may send to whom

In IPC 1 any instance may send to any pid it knows, with one exception: an `untrusted` instance may send only to pids it got from discovery of a service it `consumes`, from a message it received, or to pid 1. The host keeps, per untrusted instance, the set of pids it may address. Pids cannot be guessed into use.

## 4. RPC

### 4.1 Frames

Each payload is a CBOR array.

| Message | Type | Payload |
|---|---|---|
| Request | 3 | `[id, procedure, args]` or `[id, procedure, args, deadline_ms]` |
| Reply, success | 4 | `[id, false, result]` |
| Reply, error | 4 | `[id, true, code, message]` |
| Cancel | 5 | `[id]` |

- `id`: integer 1 … 2³⁰ − 1, chosen by the caller, unique among its pending requests to that receiver; wraps.
- `procedure`: integer. 0–299 are free for direct RPC between cooperating containers; 300–303 are the service procedures of §5.1; 304–999 reserved.
- `deadline_ms`: optional, milliseconds the caller will wait from sending. A provider may drop the work when it has passed and must not reply after it (the caller has given up). The host holds it to that: a reply to a call that is no longer pending (§8: answered, cancelled, or past its deadline) is taken from the provider and not delivered. This adds to Toit, where only the caller's task timeout cancels.
- `code`: a shared error code (README) or a service-specific code ≥ 1000. `message`: text ≤ 256 bytes.

### 4.2 Errors

| Situation | Reply |
|---|---|
| Unknown procedure or method | `[id, true, 2, "unknown method"]` (`INVALID_ARGUMENT`) |
| Provider at `concurrency` and `queue` full | The host refuses the `send` of the request with `BUSY`: it counts the requests a provider has not answered, against the sum of `concurrency` and `queue` of the services it listens for. How many of them it works on at once is the provider's own matter |
| Client id not opened by this sender (§5.4) | `[id, true, 1, "client not owned"]` |
| Handler failed | `[id, true, code, message]` from the handler |
| Provider died with the request pending | Host replies `[id, true, 8, "provider ended"]` (`NO_SUCH_PROCESS`, §8) |

A malformed request (not an array, wrong arity) is dropped and counted; no reply. The host refuses the `send` of a request whose id and procedure it can read but which has not three or four elements, with `INVALID_ARGUMENT`: nothing would answer it, and it would hold a place at the provider.

### 4.3 Cancel

A caller that stops waiting sends Cancel. The provider stops the work if it can and does not reply. A reply that crosses the cancel is dropped by the caller's library.

## 5. Services

### 5.1 Procedures

| Procedure | Name | Args | Result |
|---|---|---|---|
| 300 | `OPEN` | `[uuid, major, minor]` | `[client_id, name, major, minor, patch, tags]` |
| 301 | `CLOSE` | `client_id` | `null` |
| 302 | `INVOKE` | `[client_id, method, args]` | The method's result |
| 303 | `CLOSE_RESOURCE` | `[client_id, handle]` | `null` |

- `client_id` is chosen by the provider, an integer ≥ 1, unique among its open clients.
- `OPEN` fails with `VERSION_MISMATCH` if the provider does not provide `uuid` with that major and a minor ≥ the one asked.
- **The host checks the grant at every `OPEN`,** not only at `discover`: knowing a provider's pid, from another service or from a message, gives no right to its other services. When a request with procedure 300 is sent, the host reads its arguments and refuses the send with `PERMISSION_DENIED` unless the sender's manifest `consumes` that `uuid` and `major`, the minor asked is at least the entry's `min_minor`, and the receiver is a provider that `discover` would list for this sender (§6.2: it listens for the service, and it is the named `provider` or of an allowed trust level). The provider checks nothing about grants: an `OPEN` that reaches it is allowed.

### 5.2 Methods

- A service interface is a UUID, a major, a minor, and a set of methods with stable integer indexes. Indexes need not be contiguous; groups of methods are given ranges (Toit's NetworkService puts UDP at 100 and up).
- Indexes 0–9 are reserved for every service: 0 = `describe` (returns `[name, major, minor, patch, [method indexes]]`).
- An interface is written in WIT (Appendix A); the stub generator assigns each function an index from a `@index(n)` comment and never reuses one.

### 5.3 Versioning

- The major must be equal; the provider's minor must be ≥ the client's.
- A new minor may add methods and optional arguments at the end of an argument array. It may not change or remove a method.
- Anything else is a new major, which is a new interface for discovery. A provider may provide several majors of one UUID at once with separate `listen`s.

### 5.4 Resources

A method may create a resource on the provider: an object owned by one client (a socket, a subscription, a file).

- The provider names it with a **resource handle**: an integer `(counter << 1) | notifiable`, unique within (provider, client_id). Bit 0 says the resource sends notifications (§5.5).
- The client gets the handle in a method's result and passes it in later calls. Handles are data, but meaningful only between that client and that provider: the provider checks that a handle it is given belongs to the `client_id` of the call, which belongs to the sender (`client not owned` otherwise).
- `CLOSE_RESOURCE` frees it. `CLOSE` frees all of a client's resources. A client's death frees them too (§8).

### 5.5 Notifications

A provider sends a notifiable resource's events to its client as type 7, `[client_id, handle, payload]`, without a reply. Notifications from one provider to one client keep their order. A client that does not know the handle drops the notification.

## 6. Discovery

Discovery is done by the host, which holds every instance's grants. The calls are in `edge:ipc@1` (C2 §6.5).

### 6.1 `listen` and `unlisten`

```
listen(uuid, major, minor, priority, tags) -> service_id
```

Refused with `PERMISSION_DENIED` unless the caller's manifest has a `provides` entry with that `uuid` and `major`, a `minor` ≥ the one given, and `priority` ≤ the entry's. A container may listen once per (uuid, major); a second listen fails with `ALREADY_IN_USE`. `unlisten` removes it; clients already open are not closed by it.

### 6.2 `discover`

```
discover(uuid, major, min_minor) -> CBOR array of [pid, service_id, container_id, name, major, minor, priority, tags]
```

- Refused with `PERMISSION_DENIED` unless the caller's manifest `consumes` the `uuid` with that `major`.
- Lists only providers that the caller may use: if the `consumes` entry names a `provider`, only that container's; for an `untrusted` caller without one, only providers of `system` or `trusted` trust.
- Lists only providers whose `minor` is at least `min_minor`, and at least the `min_minor` of the caller's `consumes` entry (C1 §9) when that is higher: every provider listed can be opened.
- Sorted by priority, highest first; equal priorities by pid.
- Empty means no provider runs. See §6.4.

### 6.3 Selection

The client library takes the first entry. If the first two have the same priority it fails with `ALREADY_IN_USE` ("cannot disambiguate", as Toit does) unless the caller filtered by name or tag. A client may wait for a provider: it calls `discover` again on a timer, or after a `SPAWNED`/`CONFIG` event; IPC 1 has no blocking discovery.

### 6.4 Start on demand

If a `discover` finds no provider, and an installed, stopped container provides the `uuid` and has a `service` trigger for it (C1 §5), the host asks the supervisor to start it (C4 §6). The caller sees an empty list now and finds the provider when it runs.

## 7. System services

UUIDs with the prefix `edge-sys-` (first 8 bytes `65 64 67 65 2d 73 79 73`) are reserved; only `system` containers may provide them. IPC 1 defines:

| Service | Provider | Methods (summary) |
|---|---|---|
| `edge-sys-time` | supervisor | `now`, `synced`, `set_timezone` |
| `edge-sys-network` | supervisor | `status`, `connections`, `scan` (trusted only), events by notification |
| `edge-sys-containers` | supervisor | `list`, `start`, `stop` for containers that grant the caller `manage` in their `x` field; otherwise read-only |
| `edge-sys-cloud` | supervisor | `link_status`, `last_sync`, `request_sync` |
| `edge-sys-mqtt` | supervisor | §7.1 |

Their full WIT is kept with the supervisor's code; this table fixes their names and owners, and §7.1 the one whose grants are not an import.

A system service's UUID is its name in ASCII, cut or filled with zero bytes to 16: `edge-sys-time\0\0\0`, `edge-sys-network`, `edge-sys-contain`. The system manager provides them at pid 1 with version 1.0 and priority 255. Method indexes in runtime ABI 1.0: time 10 `now` → `[wall_ms or null, monotonic_us]`, 11 `synced` → bool; network 10 `status` → `[connected, address text or null]`; containers 10 `list` → an array of `[name, state text, run or null, exit code or null, installed]`.

### 7.1 `edge-sys-mqtt`

The device's MQTT client. The supervisor keeps **one connection per broker** and shares it among the containers that use it, so a device with five containers has one TCP/TLS session per broker, not five, and no container sees the broker's credentials. It is built on ESP-IDF's `esp-mqtt` client (MQTT 3.1.1 and 5, over TCP, TLS, WebSocket and secure WebSocket).

**Brokers** are named and configured in the goal (C6 §4.2, `mqtt`): URL, client id, credentials or a client certificate, keepalive, and whether the broker is the control plane's own MQTT endpoint (C6 §6.4). A local broker on the site (Mosquitto on a gateway) and a cloud broker can be used at the same time. Containers name brokers; they never give a URL.

**Grants**: a caller needs the `mqtt` capability (C2 §5.3) with the broker named in `brokers` and the topic matching `publish` or `subscribe`, and must `consume` the service (C1 §9). The supervisor checks each call against the caller's grants with `sys.grants(gid)` (C2 §6.9), using the gid the host stamps on the request (§3).

| Index | Method | Args | Result |
|---|---|---|---|
| 10 | `publish` | `[broker, topic, payload, qos, retain]` | `null` once the broker has the message: QoS 0 when it is written to the socket, QoS 1 on PUBACK, QoS 2 on PUBCOMP. `BUSY` if the broker is not connected and the outbound queue (32 messages per container) is full |
| 11 | `subscribe` | `[broker, filter, qos]` | A notifiable resource handle (§5.4). Each matching message is a notification `[topic, payload, qos, retained]`. Two containers subscribing to the same filter share one broker subscription |
| 12 | `status` | `broker` | `[connected, since_ms, last_error]` |
| 13 | `watch_status` | `broker` | A notifiable resource: connection changes |

- Unsubscribing is `CLOSE_RESOURCE`; a client's death closes its subscriptions (§8). The broker subscription ends when no container holds it.
- Payloads are bytes; containers encode them as they like (JSON, CBOR, plain text). Payload ≤ `message_bytes` of both the provider and the caller.
- QoS 1 and 2 messages are kept in RAM only. A message that must survive a reboot is queued with `edge:cloud@1.publish` and the must-arrive flag instead, or kept in `kv` by its sender until `publish` returns.
- The supervisor reconnects with backoff (1 s doubling to 60 s). While a broker is down, `publish` queues within the limit and subscriptions are restored on reconnect (`clean session` false where the broker allows it).
- MQTT 5 user properties, topic aliases and shared subscriptions are not exposed in IPC 1.

**ESP32 to ESP32.** Two devices on one site talk over MQTT through a broker both are configured with: a local one for low latency and offline operation, or the control plane's (C6 §6.4) when they are far apart. Without any broker or access point they use ESP-NOW (C2 §6.14) instead.

## 8. Death

When an instance ends, for any reason, the host, before reporting the exit (C4 §5.3):

1. closes its handles (C2 §3);
2. removes its `listen`s;
3. for each request it received and has not answered, enqueues to the caller `RPC_REPLY [id, true, 8, "provider ended"]`, from the dead pid. The host tracks this from the request and reply frames it sees pass: it reads only the first two elements of type 3 and 4 payloads, and the arguments of an `OPEN` (§5.1). A request past the sender's `limits.pending_calls` is refused `QUOTA_EXCEEDED`. A request is no longer pending once it is answered, cancelled (§4.3), or past its `deadline_ms`, and one past its deadline gets no reply from the host;
4. for each instance that `watch`ed it, enqueues `TERMINATED [pid, gid, exit_code]`, from pid 1, after those replies;
5. drops its mailbox.

Client libraries `watch` every provider they open, and providers `watch` every client: a provider that gets `TERMINATED` for a client closes that client's resources and cancels its work. A client whose provider ended must open again, which finds a new provider through discovery.

## 9. What IPC 1 leaves out

| Not in IPC 1 | Why, and when |
|---|---|
| Shared memory or zero-copy transfer | WAMR's shared heap is non-standard and still under evaluation. IPC 2 may add transfer of host-owned buffer handles |
| Blocking discovery | A host function that waits would break A4 of C2. Libraries poll |
| Broadcast and topics between containers | Use a provider that fans out, `edge-sys-mqtt` against a broker (§7.1), or `edge:cloud@1` topics for the cloud. A device-local pub/sub service without a broker may be added as a system service |
| Services between devices | A container calls a service on its own device only. Between devices: MQTT (§7.1), ESP-NOW (C2 §6.14) or the cloud link |

## Appendix A — An interface in WIT

```wit
package acme:env@1.2.0;   // uuid 0b1d…, major 1, minor 2

interface env-sensor {
  record reading { temperature-c: f64, humidity-pct: f64, at-ms: s64 }

  /// @index(10)
  read: func() -> result<reading, u32>;
  /// @index(11)
  set-interval: func(ms: u32) -> result<_, u32>;
  /// @index(20)  creates a notifiable resource: readings are notified to the client
  subscribe: func(min-delta-c: f64) -> result<u32, u32>;
}
```

The stub generator emits, for the client, `read()` as INVOKE `[client_id, 10, []]` and, for the provider, a dispatcher over method indexes.
