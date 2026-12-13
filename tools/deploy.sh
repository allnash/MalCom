#!/bin/bash
# deploy.sh <serial-port> <tx|rx>
# Copies the MalCom firmware onto a T-Dongle-S3 that already runs MicroPython,
# sets its role, and restarts it. Example:
#   tools/deploy.sh /dev/cu.usbmodem2101 tx
set -euo pipefail
PORT=${1:?usage: deploy.sh <serial-port> <tx|rx>}
ROLE=${2:?usage: deploy.sh <serial-port> <tx|rx>}
[ "$ROLE" = tx ] || [ "$ROLE" = rx ] || { echo "role must be tx or rx"; exit 1; }
HERE=$(cd "$(dirname "$0")/.." && pwd)
MPR=${MPREMOTE:-$HERE/.venv/bin/mpremote}
TMP=$(mktemp -d)
printf '%s' "$ROLE" > "$TMP/role"
"$MPR" connect "$PORT" \
  fs cp "$HERE/firmware/morse.py" :morse.py + \
  fs cp "$HERE/firmware/malcom.py" :malcom.py + \
  fs cp "$HERE/firmware/main.py" :main.py + \
  fs cp "$TMP/role" :role + \
  reset
rm -rf "$TMP"
echo "deployed role=$ROLE to $PORT"
