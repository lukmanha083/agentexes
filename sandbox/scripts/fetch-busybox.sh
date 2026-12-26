#!/bin/sh
# Fetches the BusyBox the tests and the image use: Alpine's static RISC-V 64
# build, checked against a pinned SHA-256. BusyBox is GPL-2.0; it is a guest
# program of the sandbox and is not linked into it.
set -eu
cd "$(dirname "$0")/.."
version=1.37.0-r21
sum=e9bc598b9277095912fbc72f99571b5a48511450db39cec798905b5f0bdb0308
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
curl -fsSL -o "$tmp/busybox.apk" \
  "https://dl-cdn.alpinelinux.org/alpine/v3.22/main/riscv64/busybox-static-$version.apk"
tar -xzf "$tmp/busybox.apk" -C "$tmp" bin/busybox.static 2>/dev/null
echo "$sum  $tmp/bin/busybox.static" | sha256sum -c - >/dev/null
mkdir -p assets
cp "$tmp/bin/busybox.static" assets/busybox-riscv64
echo "assets/busybox-riscv64: BusyBox $version"
