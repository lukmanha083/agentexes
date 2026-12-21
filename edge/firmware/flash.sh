#!/usr/bin/env bash
# Flash an ESP32 firmware ELF and open the serial monitor.
# Used as the cargo runner (`cargo run --release`), or directly: ./flash.sh <elf> [port]
#
# espflash's flash stub times out on this board (CP2102 DevKit), so espflash only
# builds the merged image (bootloader + partition table + app) and esptool writes it.
set -euo pipefail

elf="${1:?usage: flash.sh <elf> [port]}"
port="${2:-${ESPPORT:-/dev/ttyUSB0}}"
baud="${ESPBAUD:-115200}"   # 460800 dropped out on this board; raise only if the cable is good
image="$(dirname "$elf")/merged.bin"

espflash save-image --chip esp32 --merge --skip-padding \
  --partition-table "$(dirname "$0")/partitions.csv" "$elf" "$image"
uvx esptool --port "$port" --chip esp32 --baud "$baud" write-flash 0x0 "$image"
exec espflash monitor --port "$port" --chip esp32 --elf "$elf"
