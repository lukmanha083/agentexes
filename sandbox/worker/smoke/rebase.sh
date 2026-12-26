#!/bin/sh
# Smoke test of moving sandboxes to a new base image, on local `workerd`
# (specification §5.8). It works on a copy of `worker/` with a bucket of its
# own, so the Worker's own image is not touched: it starts the copy with the
# present image, runs the first half of rebase.mjs, stops it, gives the copy
# the identity of a second image, starts it again on the same stored state,
# puts the second image in its bucket, and runs the second half.
#
# Needs `worker/build.sh` to have run, and port 8798 free.
set -eu
cd "$(dirname "$0")/../.."
PORT=8798
TMP=$(mktemp -d)
WR=""
stop() {
  # wrangler, then the workerd it started, which may outlive it.
  [ -n "$WR" ] && kill "$WR" 2>/dev/null || true
  sleep 1
  pkill -f "workerd.*$TMP" 2>/dev/null || true
  WR=""
}
trap 'stop; rm -rf "$TMP"' EXIT

# The second image: the first one's packages with a file added, one changed
# and one dropped (rebase.mjs says which).
cp -a assets/packages/root "$TMP/root"
mkdir -p "$TMP/root/usr/share/new-image"
echo "hello from the new image" > "$TMP/root/usr/share/new-image/hello"
echo "# new image" >> "$TMP/root/etc/gitconfig"
rm "$TMP/root/usr/bin/jq"
cargo run --locked --release -q -p sandbox-cli -- assets/busybox-riscv64 \
  --overlay "$TMP/root" --image "$TMP/second.img"

printf '{ "id": "%s", "bytes": %s }\n' \
  "$(sha256sum "$TMP/second.img" | cut -d' ' -f1)" "$(wc -c <"$TMP/second.img")" >"$TMP/second.json"

mkdir "$TMP/worker"
cp -a worker/src worker/wrangler.toml worker/.dev.vars "$TMP/worker/"
[ -e worker/package.json ] && cp worker/package.json "$TMP/worker/"
[ -e worker/node_modules ] && ln -s "$PWD/worker/node_modules" "$TMP/worker/node_modules"

start() {
  (cd "$TMP/worker" && exec wrangler dev --local --port $PORT --persist-to "$TMP/state" \
    > "$TMP/wrangler.log" 2>&1) &
  WR=$!
  for _ in $(seq 1 60); do
    curl -s -o /dev/null "http://localhost:$PORT/" && return 0
    sleep 0.5
  done
  cat "$TMP/wrangler.log" >&2
  exit 1
}

NAME="rebase-$(date +%s)"
start
worker/put-image.sh "http://localhost:$PORT" >/dev/null
node worker/smoke/rebase.mjs "http://localhost:$PORT" before "$NAME"
stop
cp "$TMP/second.json" "$TMP/worker/src/image.json"
start
worker/put-image.sh "http://localhost:$PORT" "$TMP/second.img" >/dev/null
node worker/smoke/rebase.mjs "http://localhost:$PORT" after "$NAME"
