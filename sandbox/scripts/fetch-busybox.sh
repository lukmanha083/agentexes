#!/bin/sh
# Fetches the BusyBox the tests and the image use: Alpine's static RISC-V 64
# build, checked against a pinned SHA-256. BusyBox is GPL-2.0; it is a guest
# program of the sandbox and is not linked into it.
#
# Alpine keeps only the newest revision of a package, so this address is
# gone at its next rebuild: the version and the sum are then changed
# together, and the tests run again. A changed BusyBox is a changed image
# for `worker/build.sh` (specification §5.8).
set -eu
cd "$(dirname "$0")/.."
version=1.37.0-r24
sum=f612211ede485d2b369d52cc7391339b3f0b10a1a3517116222089747c7a4664
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
curl -fsSL -o "$tmp/busybox.apk" \
  "https://dl-cdn.alpinelinux.org/alpine/v3.22/main/riscv64/busybox-static-$version.apk"
tar -xzf "$tmp/busybox.apk" -C "$tmp" bin/busybox.static 2>/dev/null
echo "$sum  $tmp/bin/busybox.static" | sha256sum -c - >/dev/null
mkdir -p assets
cp "$tmp/bin/busybox.static" assets/busybox-riscv64
echo "assets/busybox-riscv64: BusyBox $version"
