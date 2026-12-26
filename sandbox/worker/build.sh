#!/bin/sh
# Builds the sandbox as WebAssembly, which the Worker bundles, and the image a
# new sandbox starts from, which goes to the bucket: BusyBox, and the packages
# of scripts/fetch-packages.sh (bash, jq, git, Python). After it, and before
# or after `wrangler deploy` or the start of `wrangler dev`:
# `worker/put-image.sh <URL of the Worker>`.
#
# A new image has a new identity. A sandbox that stored files with another
# image is moved to this one at its next command, which changes the programs
# under it (specification §5.8): deploy a changed image knowingly.
set -eu
cd "$(dirname "$0")/.."
[ -d assets/packages/root ] || {
  echo "run scripts/fetch-packages.sh first" >&2
  exit 1
}
cargo build --locked --release --target wasm32-unknown-unknown -p sandbox-cf
cp target/wasm32-unknown-unknown/release/sandbox_cf.wasm worker/src/sandbox_cf.wasm
cargo run --locked --release -p sandbox-cli -- assets/busybox-riscv64 \
  --overlay assets/packages/root --image worker/base.img
# What the Worker bundles of the image: its identity and its size. The image
# itself goes to the bucket (worker/put-image.sh).
printf '{ "id": "%s", "bytes": %s }\n' \
  "$(sha256sum worker/base.img | cut -d' ' -f1)" "$(wc -c <worker/base.img)" >worker/src/image.json
ls -l worker/src/sandbox_cf.wasm worker/base.img
cat worker/src/image.json
