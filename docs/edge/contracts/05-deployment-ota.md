# Contract C5 — Deployment and OTA

**Status:** Proposed
**Version:** OTA 1 (runtime ABI 1.0)
**Depends on:** C1 (manifest, `seq`, trust), C4 (image store, states, safe mode), C6 (goal, downloads)

This document fixes how code reaches a device and how a device refuses code it should not run: device identity, the keys and what each may sign, the artifacts, how a container and a firmware are updated and rolled back, and the development and factory channels. The fleet channel's wire protocol is C6.

Toit's ecosystem signs nothing: integrity is a CRC or a hash, and fleet devices authenticate with a UUID. Here every artifact is signed, every device has its own key, and the cloud cannot make a device run code no release key signed.

---

## 0. Choices made here

| # | Choice | Section |
|---|---|---|
| D1 | **Three channels, one artifact format**: development (LAN, like Jaguar), fleet (cloud pull, like Artemis), factory (offline flashing) | §1 |
| D2 | **A key per device**, made on the device at provisioning; the private key never leaves it | §2 |
| D3 | **An offline root key** signs a trust document naming the online keys and what each may sign | §3 |
| D4 | **Code authority and placement authority are split.** Release keys sign code; the control plane only chooses among signed releases and sets data. A compromised control plane cannot run unsigned code | §3.3 |
| D5 | **Content-addressed blobs.** Modules, assets and firmware are fetched by SHA-256, resumably | §5 |
| D6 | **Fetch and verify before stopping anything**, then swap, then a health window, then promote or revert | §6, §7 |
| D7 | **Containers survive a firmware update** when their `runtime_abi` still runs. Jaguar loses them | §7.4 |

## 1. Channels

| Channel | Used for | Who starts it | Auth |
|---|---|---|---|
| Development | A developer's device on a LAN: run, install, logs, live reload | Developer CLI | Pairing token (§8) |
| Fleet | Production devices | Device pulls its goal from the control plane (C6) | Device key + server key (C6 §2) |
| Factory | First flashing, provisioning | Factory tool over USB/UART | Physical access; flash encryption and secure boot locked afterwards |

A device is in development mode or in fleet mode, as provisioned. A fleet device enters development mode only by a goal that says so and names the pairing token's hash (C6 §4.2), so that field debugging is possible and logged.

## 2. Device identity

### 2.1 Provisioning

At the factory (or on first boot in development):

1. The device generates an Ed25519 key pair with its hardware RNG. The private key is stored in the encrypted NVS partition (ESP32 flash encryption on, NVS encryption keyed by eFuse HMAC where the chip has it). On chips with a digital-signature peripheral the key may be kept there instead.
2. The factory tool reads the public key and the chip's MAC and sends them to the control plane, which assigns a **device id** (UUID v7) and returns an **identity record**: `{device_id, org_id, public_key, hardware_id, created_ms}` signed by the provisioning key (§3.1).
3. The tool writes into the `edgecfg` partition: the identity record, the trust document (§3.2), the control-plane URL and recovery URLs, Wi-Fi credentials, and the mode (development or fleet).
4. The tool burns the eFuses for flash encryption and secure boot v2 where the product enables them.

The firmware image is the same for every device; everything per device is in `edgecfg`. So one firmware signature serves the fleet, and firmware diffs are the same for all devices.

### 2.2 What identifies a device

The device id, proven by a signature with its private key (C6 §2). Not the MAC, not the UUID alone.

### 2.3 Decommissioning

The control plane revokes a device id; its signed requests are refused from then on. A wipe on the device (`power.reset` with a factory flag from the supervisor) erases `edgecfg` and the image store.

## 3. Keys and signatures

### 3.1 Keys

| Key | Kept | Signs | Device trusts it because |
|---|---|---|---|
| Root | Offline (hardware token), two holders | Trust documents | Its public key is in the firmware and in `edgecfg` |
| Firmware | Build system, HSM or KMS | Firmware images and `system`-trust container manifests | Named in the trust document with role `firmware` |
| Release | Build system or a developer's CI | `trusted` and `untrusted` container manifests; release manifests | Role `release` |
| Provisioning | Factory service | Identity records | Role `provisioning` |
| Server | Control plane (Cloudflare secret) | Goal documents and link responses (C6 §2.3) | Role `server` |
| Device | The device | Link requests (C6 §2.2) | Its identity record |
| Dev | A developer's machine | Bundles for development-mode devices only | Hash of its public key written at pairing |

All are Ed25519. Secure boot of the chip uses its own scheme (RSA-3072 or ECDSA on ESP32 secure boot v2) with the firmware key's counterpart; that is the bootloader's business, not this contract's.

### 3.2 The trust document

```
{ "schema": 1, "seq": int,
  "keys": [ { "kid": bytes(8), "pub": bytes(32), "roles": ["release", …],
              "not_after_ms": int, "orgs": [bytes(16)] } ],
  "revoked": [ bytes(8) ] }
```

- Signed by the root key (COSE_Sign1, §3.3). `kid` is the first 8 bytes of SHA-256 of `pub`.
- A device keeps the trust document with the highest `seq` it has verified and refuses a lower one. A new trust document arrives with a goal (C6 §4.2) or in `edgecfg`.
- Rotating a release key is a new trust document; revoking one is listing it in `revoked`.

### 3.3 Signed objects

Every signed object is a COSE_Sign1 with:

- protected header: `alg` = EdDSA (−8), `kid`, `content type` = one of `edge-manifest`, `edge-release`, `edge-trust`, `edge-goal`, `edge-identity`, `edge-firmware`;
- payload: the deterministic CBOR of the object (C3 §2.3);
- no unprotected header fields the device acts on.

| Object | Signed by role | Verified by the device |
|---|---|---|
| Container manifest, `system` trust | `firmware` | At install (C4 §2.2) and at every boot scan |
| Container manifest, `trusted`/`untrusted` | `release` | Same |
| Release manifest (§4.2) | `release` | When the goal names it |
| Firmware descriptor (§4.3) | `firmware` | Before writing the firmware |
| Goal | `server` | At every sync (C6 §4) |
| Trust document | root | When it arrives |
| Identity record | `provisioning` | By the control plane; the device keeps it |

The split matters: the **server** key signs goals but cannot sign manifests, so a stolen server key, or a compromised control plane, can choose which signed releases a device runs and change `config`, but cannot run code that no release key signed.

### 3.4 Expiry and replay

- Signed objects may carry `not_after_ms`. A device checks it only once its wall clock is synced (C6 §3.4); before that, it accepts and checks again after sync.
- Anti-rollback is by `seq`, not by time: container `seq` (C1 §2), release `seq`, firmware `seq`, trust `seq`. Each is monotonic and kept in flash by the device.
- Goals carry the device id and a `seq` per device (C6 §4.2); a goal for another device or an older one is refused.

## 4. Artifacts

### 4.1 Container bundle

What a build produces for one container version:

| Part | Content |
|---|---|
| `manifest.cose` | COSE_Sign1 of the manifest (C1), one per target |
| Module blobs | The `.wasm` or AOT file per target, named by digest |
| Asset blobs | Named by digest |

The authoring tool (`edge build`) compiles the module, AOT-compiles it per target with `wamrc` (with `--xip` where wanted), fills `module.digest/size/target/aot_version`, signs the manifests and uploads blobs to the artifact store (§5). Blobs are immutable; uploading one twice is a no-op.

### 4.2 Release manifest

The equivalent of an Artemis pod: one signed document saying what a device should run.

```
{ "schema": 1,
  "name": text,                 // e.g. "greenhouse"
  "seq": int,                   // monotonic per name
  "runtime_abi": [1, 0],
  "firmware": { "target": text, "descriptor": bytes(32) },   // digest of a firmware descriptor, optional
  "containers": [ { "id": bytes(16), "manifest": bytes(32) } ],  // digests of manifest.cose per target, see below
  "per_target": { text: { "containers": [ … ] } },          // when manifests differ by target
  "allow_untrusted": bool,
  "max_offline_ms": int,
  "connections": [ … ]          // network preferences, C6 §4.2
}
```

- Signed by a `release` key.
- Containers are referred to by manifest digest, so the release pins exact code.
- A release that includes a `system`-trust container still needs that manifest signed by the `firmware` key; the release key cannot raise trust.

### 4.3 Firmware descriptor

```
{ "schema": 1, "target": text, "version": text, "seq": int,
  "runtime_abi": [1, 0],
  "image": { "digest": bytes(32), "size": int },
  "parts": [ { "name": text, "offset": int, "size": int, "digest": bytes(32) } ],   // for delta, OTA 1.1
  "min_bootloader": int }
```

Signed by the `firmware` key. The image itself is the ESP-IDF app binary (or a signed MCUboot image on Zephyr), which also carries the chip's secure-boot signature.

### 4.4 Envelope

For the factory and for development: one archive (`.edge-envelope`, a tar file) with the bootloader, partition table, firmware image and descriptor, the trust document, the release manifest and every blob it names. `edge flash` writes it over USB, runs provisioning (§2.1), and installs the release's containers into the image store, so a device leaves the factory already running its release.

## 5. The artifact store

- Blobs live in R2 under `blobs/sha256/<hex>`; signed manifests under `manifests/sha256/<hex>`; releases under `releases/<name>/<seq>`.
- Devices fetch through the control plane (C6 §5.5) with HTTP range requests: `GET /v1/blob/<hex>` with `Range: bytes=<offset>-`. The control plane checks that the blob belongs to the device's current goal before serving it.
- The device checks the SHA-256 of what it wrote; a mismatch discards the download and starts it again, at most three times, then reports `BAD_SIGNATURE`.
- The device saves a checkpoint (digest, offset, running hash state) in flash every 64 KiB, so a reboot or a sleep resumes where it stopped.

## 6. Container update

### 6.1 Order of work

When the goal's release differs from the installed one, the supervisor, for each container:

| Change | Does |
|---|---|
| New container | Download, verify, install, fire `install` trigger |
| Removed container | Stop (reason `goal`), uninstall |
| New version (`seq` higher) | §6.2 |
| Same version, new `config` or enabled flag | Apply (C6 §4.3); `CONFIG` event if running |

### 6.2 Replacing a version

1. Download and verify the new manifest and module while the old version keeps running. Install it as `STAGED` (C4 §2.4). If the store has no room for both, the supervisor first reclaims the pages of `DELETED` images; if there is still no room, see §6.2.1. The old version is never stopped, and never deleted, before the new one is verified and staged.
2. Stop the old version (reason `update`).
3. Start the new version (trigger `install`).
4. **Health window**: `restart.window` or 60 s, whichever is shorter. If the new version fails (C4 §3.4) within it, stop it, delete it, make the old version `INSTALLED` again, start it, and report the update as failed with the exit event. The goal is not tried again until its `seq` changes.
5. Otherwise promote: the staged image becomes `INSTALLED`, the old one `DELETED`. Flash KV is kept across the update.

#### 6.2.1 No room for both versions

The update is **not applied**. The container keeps running its old version, the state report carries the update as failed with `NO_SPACE` and the bytes that are missing, and the goal is not tried again until it changes: by removing another container, by a smaller image, or by the entry below.

A goal may mark a container's entry `replace: destructive`, for devices whose store cannot hold two images of it. It is refused for a `critical` container, which must always have a version that runs. For that entry alone the supervisor:

1. writes "destructive replace of `id` to `seq`" in its flash KV;
2. stops and deletes the old version, then downloads, verifies and installs the new one;
3. clears the note and starts the new version.

A power cut at any point leaves the note, and the next boot goes on from step 2: the device is without that container until the download succeeds, and says so in every state report (`replacing`). There is no version to go back to, so the health window of step 4 ends in `FAILED`, not in a rollback. An operator chooses this knowingly; the default never loses a running version.

### 6.3 Atomicity

The image store has, at every moment, either the old version installed, or the old one installed and the new one staged, or the new one installed. A power cut at any point leaves one that runs; at the next boot a `STAGED` image with no swap recorded in flash KV is deleted.

### 6.4 Downgrade

A `seq` lower than the installed one is refused (V11 of C1) unless the goal sets `allow_downgrade` for that container id, which the control plane sets only for an explicit rollback by an operator.

## 7. Firmware update

### 7.1 Slots

ESP-IDF: two OTA app partitions with the bootloader's app rollback enabled (`CONFIG_BOOTLOADER_APP_ROLLBACK_ENABLE`), and anti-rollback by secure version where the product enables it. Zephyr: MCUboot with swap and revert. The supervisor is part of the firmware, so it is updated with it.

### 7.2 Procedure

Firmware first, as in Artemis: when the goal's firmware descriptor differs from the running one, the supervisor does nothing else of the goal until the firmware matches, because the new firmware may be what understands the rest.

1. Verify the descriptor's signature and `seq` > the running firmware's.
2. Drop to runlevel 1 (C4 §6.2).
3. Download the image into the inactive slot, resumably (§5). Verify its digest.
4. Mark the slot for the next boot, write a flash KV note "firmware pending: seq", restart.

### 7.3 Validation

On the first boot of new firmware, the bootloader starts it in `PENDING_VERIFY`. The supervisor runs at runlevel 1 and validates only when all of these hold:

1. it reached the control plane and its sync with the new firmware's state report was accepted (C6 §4);
2. every critical container ran for 30 s without a failure.

Then it calls `firmware.validate` (`esp_ota_mark_app_valid_cancel_rollback`, or `boot_write_img_confirmed`), records the firmware as clean in RTC and flash, and raises the runlevel. If the first condition is not met within the link's connect budget (default 10 min), or the supervisor or a critical container fails before validation, it calls `firmware.rollback` and restarts: the bootloader starts the previous slot. The failed firmware is reported at the next sync.

Validation never waits without end. The supervisor also rolls back when a critical container has no image the new firmware can run (§7.4), and when validation has not completed, for any reason, within the **validation budget**: the connect budget plus 2 min, counted from this boot.

### 7.4 Containers across a firmware update

Installed containers stay. At the first boot of the new firmware the system manager checks each image's `runtime_abi`, `target` and `aot_version` against the new firmware; an image it can no longer run is marked `DISABLED` with reason `abi`, and the goal is expected to carry a rebuilt version.

A release that changes `runtime_abi` major names its rebuilt containers in the firmware descriptor, and they are in place **before** the new firmware first runs, so that validation (§7.3) can see every critical container run:

1. Before step 4 of §7.2 the old firmware downloads and verifies every rebuilt container the descriptor names and installs each as `STAGED` beside the version that runs. Without room for all of them the firmware update is not started, and is reported failed with `NO_SPACE`.
2. At the first boot of the new firmware the system manager starts, for each container, the staged image built for it; the old image stays in the store, `DISABLED` with reason `abi`.
3. After validation the staged images become `INSTALLED` and the old ones `DELETED`.
4. After a rollback the old firmware finds its own images as it left them, starts them, and deletes the staged ones.

A critical container for which the descriptor names no rebuilt image cannot run under the new firmware; the supervisor does not wait for it and rolls back at once (§7.3).

### 7.5 Delta updates (OTA 1.1)

The firmware descriptor already has `parts`. OTA 1.1 will add patches per part from a known older `seq` (old digest → new digest), with full parts as the fallback, as Artemis does. OTA 1 downloads whole images.

## 8. Development channel

A device in development mode serves a small HTTP API on port 9000 and announces itself, so that a CLI can find it and push code in seconds, as Jaguar does. Unlike Jaguar, every request is authenticated.

### 8.1 Pairing

Over USB serial, `edge pair` writes a 32-byte pairing token into `edgecfg` and the hash of the developer's dev key (§3.1). The CLI keeps both.

### 8.2 Discovery

mDNS service `_edge-dev._tcp` with TXT records `id`, `name`, `abi`, `chip`; and, for networks without mDNS, a UDP broadcast to port 1990 every 2 s with the same fields in CBOR. Neither carries a secret.

### 8.3 Requests

Every request carries `Edge-Auth: <nonce>.<hmac>`. The nonce is an unsigned 64-bit number in decimal digits. The `hmac` is 64 lower-case hexadecimal digits of HMAC-SHA256 under the token, over these bytes in order: the method, a line feed, the request target as sent (query included), a line feed, the nonce as in the header, a line feed, and the 32 bytes of SHA-256(body). The line feeds keep a digit from moving between the target and the nonce without changing what is signed. TLS is optional on a LAN; the HMAC prevents tampering and replay, not reading.

The device accepts a nonce only when it is higher than every nonce it has accepted, so a client uses the time in milliseconds, or one more than its last nonce if the clock has not moved. The device keeps the highest nonce in RAM, and writes it to flash for every request that is not a `GET`: after a restart, a request that changed something cannot be replayed, while one that only read can be, and tells an attacker nothing they could not already read off the network. Reads are not written so that polling the logs does not wear the flash.

A request that is not authenticated gets `401`; a module larger than the device takes gets `413`; a request that changes something gets `503`, and changes nothing, when its nonce cannot be written to flash.

The development channel takes WebAssembly bytecode only, and refuses with `400` a module whose code the runtime would run while instantiating it, before the host could stop it: one with a start function, or one that exports `__post_instantiate`, `__wasm_call_ctors` or `_initialize`. It also refuses one whose `_start` takes or returns a value (C2 §2).

| Method and path | Does |
|---|---|
| `GET /v1/info` | Device info (`edge:core@1.info`), runtime ABI |
| `GET /v1/containers` | Installed images and container states, a line each |
| `PUT /v1/run` | Body: manifest COSE + module. Installs it as the one transient container (replacing the previous transient one), starts it. Signed by the dev key or a release key |
| `PUT /v1/containers/<name>` | Installs it persistently and starts it (as an `install` trigger fires). A container of that name is replaced as in §6.2, without the health window: the new version is staged while the old one runs; if it does not start it is deleted and the old one runs again. The same module as the installed one is not written again, only started |
| `DELETE /v1/containers/<name>` | Stops and uninstalls. `404` if none is installed |
| `POST /v1/containers/<name>/start` / `stop` | `start` of one that runs gets `409` (C4 §3.2) |
| `GET /v1/logs` | Log lines and lifecycle events, each with a sequence number. A log line begins with the name of its container; an event carries it as `name=`. The events are `started run= name= size=`; `exited run= name= code= ms=`, followed by `closed=<n>` when the host closed handles the container left open, and by the reason in words when the code is 240 or above (for a trap, its kind and call stack, C4 §4); and `dropped name= lines=` for log lines over the rate of C2 §6.3. With `?after=<seq>`, only those after it: a client polls. The numbers begin again at a restart; a `seq` the device has not reached gets every line it has, so that a client notices the restart. A server-sent stream may replace polling later |
| `PUT /v1/firmware` | Firmware descriptor + image; §7 without the control plane: validation needs only the critical containers' 30 s |
| `GET /v1/state` | The state document of C6 §5.2 |

Until manifests are signed (§3, Edge M5), a `PUT` carries the manifest as it is and not in a COSE envelope: the body is the manifest's CBOR (C1 §1), then the module. Where the manifest ends is where its one CBOR value ends, so the body needs no other framing; the manifest names the module's size and digest, so a body cut in another place is refused. The device checks V1 to V9 of C1 §11 and answers `400` with the rule's number and what broke it; V11 and V12, which are about what is installed, get `409`. For V10 the token stands in for the signature: who holds it may install an `untrusted` or a `trusted` container, and a `system` one is refused. The name in the path of `PUT /v1/containers/<name>` is the manifest's `name`; `PUT /v1/run` runs the module in the transient container under the manifest's limits, whatever its name, and stores nothing.

A `PUT` answers `run=<n>` and `seq=<n>`: the number of the run it started and the log sequence number before it. `run=0` is no run: the container is installed and its manifest has no `install` trigger, so nothing starts it now; the version before it is stopped. The same manifest and module as installed are not written again.

A request whose runtime ABI header (`Edge-ABI: 1.0`) the device cannot run gets `406`, as Jaguar does with its SDK version.

### 8.4 Live reload

`edge watch` rebuilds on file change and `PUT /v1/run`s. With an interpreted module of ~50 KB the target is under 3 s from save to running.
