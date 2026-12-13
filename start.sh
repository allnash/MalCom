#!/bin/bash
# start.sh [scope options]
# Builds MalCom Scope and starts it, on macOS and Linux. On Windows use start.bat.
#
#   ./start.sh                 the scope, connected to every dongle plugged in
#   ./start.sh --sim           no dongles: a simulated link
#   ./start.sh --sound         open the Sound tab in Audible two-tone mode
#   ./start.sh --replay FILE   no window: run the decoders over a recording
# docs/RUNNING.md lists every option.
#
# On macOS this starts the packaged app rather than the bare program. macOS
# files the microphone permission under whatever started a program: for the
# packaged app that is "MalCom Scope", which gets its own prompt the first
# time you click Start listening. For the bare program it is the terminal or
# editor you ran it from, and if the microphone is off for that, the scope
# hears only silence.
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)

if ! command -v cargo >/dev/null 2>&1; then
    echo "Rust is not installed. Install it from https://rustup.rs, open a new terminal and run this again."
    exit 1
fi

# The app does not start in this folder, so file names given to it must be whole paths.
ARGS=()
PREVIOUS=""
WINDOW=yes
for ARG in "$@"; do
    case "$PREVIOUS" in
    --record | --commands | --replay)
        case "$ARG" in /*) ;; *) ARG="$PWD/$ARG" ;; esac
        ;;
    esac
    case "$ARG" in --replay | --microphone-status) WINDOW=no ;; esac
    ARGS+=("$ARG")
    PREVIOUS="$ARG"
done

case "$(uname -s)" in
Darwin)
    if [ "$WINDOW" = yes ] && pgrep -f "/malcom-ui( |$)" >/dev/null 2>&1; then
        echo "MalCom Scope is already running. Close its window first: two copies would fight over the dongles."
        exit 1
    fi
    echo "Building MalCom Scope..."
    APP=$("$HERE/ui/package-macos.sh" | tail -1)
    if [ "$WINDOW" = no ]; then
        # Nothing to show and nothing to ask permission for: run it here.
        exec "$APP/Contents/MacOS/malcom-ui" ${ARGS[@]+"${ARGS[@]}"}
    fi
    # Launch Services opens this file before Scope starts. A checkout under
    # Documents can build successfully even when macOS denies that log open.
    LOG="$HOME/Library/Logs/MalCom Scope/malcom-scope.log"
    mkdir -p "$(dirname "$LOG")"
    : >"$LOG"
    open -n --stdout "$LOG" --stderr "$LOG" "$APP" --args ${ARGS[@]+"${ARGS[@]}"}
    echo "MalCom Scope is starting."
    echo "Its STATUS, MORSE and BODY lines go to: $LOG"
    echo "Close it with its window (or Cmd-Q), not by killing it: on the way out it tells the dongles to go quiet."
    ;;
*)
    cd "$HERE/ui"
    exec cargo run --locked --release -- ${ARGS[@]+"${ARGS[@]}"}
    ;;
esac
