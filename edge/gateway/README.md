# The gateway of the devices

A Worker that takes the signed request of a device, stores its telemetry in the object of its site ([timeseries](../../timeseries/README.md)) and answers signed. It is the cloud link of contract C6 as far as telemetry needs it; the plan, what was decided and the marks are in [docs/edge/gateway.md](../../docs/edge/gateway.md).

**State**: run on this computer only. Nothing is deployed. The firmware speaks to it ([device-link.md](../../docs/edge/device-link.md)); the two were run together, with a board on the same network (its §12).

| | |
|---|---|
| `POST /v1/link` | A sync (C6 §3): `application/cose`, 64 KiB at most. `200` with the signed response; `400` no envelope of a request; `403` not known, revoked or wrongly signed; `413` too long; `503` nothing acknowledged, send it again |
| `POST /v1/devices` | `{"id": 32 digits of hex, "public_key": 64 digits, "site": NAME, "hint": "apac"}` with `Authorization: Bearer TOKEN`. Answers `{"site", "source", "place"}`, `place` being the data centre of the site's object. The hint is needed for a new site only. The same again gives the same answer |
| `POST /v1/devices/ID/revoke` | The device is not heard any more, 60 seconds from now at the latest. It cannot be registered again |

Secrets: `TOKEN`, and `SERVER_KEY`, the seed of the server's Ed25519 key in hex.

| In `src/` | |
|---|---|
| `link.ts` | A sync, step by step |
| `registry.ts` | Devices and sites in D1 (`migrations/`) |
| `module.ts` | The bytes of requests and responses: the Wasm module of `crates/edge-link-cf`, over `crates/edge-link` |

`npm ci`, then `npm run module && npm run types && npm run check && npm test`. The tests have a device of their own (`test/device.mjs`), which shares no code with the gateway, and the object of a site that fails when it is told to. `npm run device` has the device's own link (`crates/edge-link`, its example `device`) sync 400 times with requests and answers lost, answers changed, the device restarted and the gateway stopped, and compares every reading; some 20 seconds. `npm run board` is the same with a board on the network. `npm run bench` measures what the gateway adds to a batch, some 20 seconds.

A message to a site is one call after the other, and each batch is a row written at least: a device does best to send one batch in a sync.
