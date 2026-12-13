#!/bin/bash
# flash-micropython.sh <serial-port>
# Erases a T-Dongle-S3 and installs MicroPython v1.29.0 (generic ESP32-S3 build).
# If the dongle does not answer, hold its BOOT button while plugging it in.
set -euo pipefail
PORT=${1:?usage: flash-micropython.sh <serial-port>}
HERE=$(cd "$(dirname "$0")/.." && pwd)
BIN=$HERE/firmware/bin/ESP32_GENERIC_S3-20260824-v1.29.0.bin
[ -f "$BIN" ] || { mkdir -p "$(dirname "$BIN")"; curl -L -o "$BIN" https://micropython.org/resources/firmware/$(basename "$BIN"); }
"$HERE/.venv/bin/esptool" --port "$PORT" erase-flash
"$HERE/.venv/bin/esptool" --port "$PORT" write-flash 0 "$BIN"
echo "flashed; unplug and replug the dongle, then run tools/deploy.sh"
