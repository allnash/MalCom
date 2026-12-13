# Instructions for coding agents

Read `README.md` for what this is and `docs/STATUS.md` for what has and has
not been verified. Keep `docs/STATUS.md` true: when you prove something on
hardware, move it out of "Never run"; do not describe untested code as working.

## Working with the dongles

- Tools live in `.venv` (`python3 -m venv .venv && .venv/bin/pip install mpremote esptool`).
- Ports: `/dev/cu.usbmodem*` on macOS, `/dev/ttyACM*` on Linux. One program
  per port: close the UI (or Thonny, or any serial monitor) before using
  `mpremote`, and the other way round.
- Deploy with `tools/deploy.sh <port> tx|rx`. It copies `firmware/malcom.py`,
  `firmware/morse.py` and `firmware/main.py`, writes the `role` file and resets the dongle.
- `mpremote ... exec` interrupts the running firmware and leaves the dongle at
  the prompt. Restart the firmware afterwards (`mpremote connect <port> reset`,
  or Ctrl-D on the serial port).
- If a dongle does not answer at all (`could not enter raw repl`, zero bytes
  on the port, or opening the port hangs), it needs a physical unplug and
  replug. Ask the person; do not keep retrying. It has happened six times,
  most clearly when the port was closed while the dongle was printing a lot
  (body sensing). Put a time limit on anything that opens the port
  (`perl -e 'alarm shift; exec @ARGV' 10 <command>`), because a dead port can
  hang the open itself.
- Start the scope with `./start.sh` (macOS, Linux) or `start.bat` (Windows).
  On macOS that opens the packaged app, so the microphone permission belongs
  to MalCom Scope; the bare `ui/target/release/malcom-ui` run from a terminal
  or an agent's shell inherits that program's permission, which may be off.
  The app's output goes to `~/Library/Logs/MalCom Scope/malcom-scope.log`, and its process is
  `.../MalCom Scope.app/Contents/MacOS/malcom-ui`.
- Never stop the scope with a bare kill while a dongle is attached: the dongle
  keeps sending into a closed port and the Mac's port jams. Either close the
  window, or `echo quiet >> <commands file>`, wait a second, then stop it.
- Prefer not to close a dongle's port at all once the scope has it. Run the
  scope with `--record <file>` (every line the dongles print is appended to
  the file) and `--commands <file>` (every line appended to that file is sent
  to the dongles), then read one file and append to the other:
  `echo csi >> commands.txt`. The scope also prints `STATUS`, `BODY`, `MORSE`
  and `DONGLE_MORSE` lines on its terminal.
- To watch a dongle: `.venv/bin/mpremote connect <port>` (Ctrl-] exits), or
  read the port with pyserial at 115200 with DTR asserted.

## The MCP server

The running scope serves MCP at `http://127.0.0.1:47800/mcp`; `tools/mcp.sh`
is the same thing over standard input and output. Its code is
`ui/src/mcp.rs`, which reaches the dongles only through the hooks `main.rs`
calls (`dongle_connected`, `dongle_line`, `received`, `link_status`,
`set_writer`). [docs/MCP.md](docs/MCP.md) has the tools and their limits.

## Serial protocol (one text line per packet)

```
D,<seq>,<shape>,<tx_dbm>,<rssi_dbm>,<rx_ms>,<sender mac>,<packets per Morse unit>   receiver: one received shape packet
T,<seq>,<shape>,<tx_dbm>                        transmitter: one sent shape packet
C,<source mac>,<timestamp us>,<rssi_dbm>,<hex>  receiver: one Wi-Fi channel measurement,
                                                64 subcarriers, 2 signed bytes each (imaginary, real)
I,<text>                                        information
```

Host to dongle, one word and a newline: a shape name (`sine square triangle
saw heart flat`), `next`, or `morse <text>` for the transmitter; `csi` / `nocsi`
for the receiver. Either role: `tx`, `rx`, `duplex` (both at once) or `idle` switches the dongle's role
(it answers `I,malcom role=<role>` and stores it in its `role` file).
`hello`, `hb` and `quiet` are the listening words: after the first `hello` or
`hb` the dongle only prints while an `hb` has arrived in the last second, and
`quiet` silences it until the next `hello`.

## Things that must stay in step

- The shapes: `shape_value` and `SHAPES` in `firmware/malcom.py` and
  the shared `shape_value` in `sound/waveform/src/lib.rs`, and `period_s` and
  `SHAPES` in `ui/src/dsp.rs`. The radio and sound tabs use the shared Rust waveform.
- The packet rate: `RATE_HZ` in both files (50).
- The line formats above: printed in `firmware/malcom.py`, parsed by `parse`
  in `ui/src/main.rs`.

## Checks

- `cd ui && cargo test --release` (shape detection and body-sensing analysis
  on synthetic signals).
- `cd ui && cargo run --release -- --sim` (the window without hardware;
  add `--body` to start with body sensing on).
- `cd sound && cargo test --locked --release` checks acoustic framing and decoding.
  To check the integrated UI on hardware, open Scope's **Sound** tab,
  start the listener, wait for **Ready**, send typed text and compare the receipt.
- For a sound failure on another computer, start with that computer’s local
  `sound-link.log`. The [receiver investigation](sound/README.md#investigate-a-missed-sound-message-on-the-receiving-computer)
  gives the per-OS paths, a microphone-only probe and a same-machine control.
  Record the actual band and direction on each run.
- `python -m unittest discover -s tests` (the Morse encoder, runs on a PC).
- `.venv/bin/python -c "import ast; ast.parse(open('firmware/malcom.py').read())"`
  catches syntax errors before a deploy; MicroPython-only modules mean the
  firmware cannot be run on a PC.

## Rules

- Detection must come from the received signal only. The payload's shape name
  and transmit power are ground truth for display, never an input to detection.
- Simulated data is always labelled as simulated in the window.
- Keep Scope's original window background and reuse its existing signal colors across tabs.
- Do not commit `.venv/`, `ui/target/` or firmware `.bin` files (see `.gitignore`).
- Commit small and often with a message that says what a person would notice.
