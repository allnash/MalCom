# MalCom

Two LILYGO T-Dongle-S3 dongles (ESP32-S3), about 1 m apart. One transmits a
waveform shape over the 2.4 GHz radio by changing its transmit power packet by
packet; the other measures the signal strength of every packet. A Rust window
shows what was sent, what was received, and which shape it recognises from the
received signal alone. The same link carries Morse messages, plain or
encrypted, which the window reads back out of the signal strength. Laptops
can also exchange text through audible or ultrasonic sound, with no dongles.

Under way: sensing a person between the dongles (breathing, then heartbeat)
from how the Wi-Fi channel changes. The measurements flow between two
dongles; no reading has yet been tied to a person.
[What is verified and what is not](docs/STATUS.md)

![MalCom Scope with two dongles sending and receiving at once: this dongle's Morse going out (blue), the other dongle's sine as its packets state it (violet), that sine as received here (green) and named a sine at 99%, and the Messages panel with what was sent and what arrived from dongle 6CF8](docs/images/demo-sample.png)

The window during a live exchange between two machines on 2026-12-13, each
with one dongle in the role that sends and receives at once.

## Quick start

**Start the scope.** With [Rust](https://rustup.rs) installed, from the repository folder:

```
./start.sh        # macOS and Linux
start.bat         # Windows (double-clicking it works too)
```

Both build MalCom Scope and open it; options go after the name, for example `./start.sh --sim` for a simulated link with no dongles. On macOS `start.sh` opens the packaged app, which is what makes macOS ask for the microphone under the name MalCom Scope. [All options](docs/RUNNING.md#the-ui)


**Audible laptop text.** Open **MalCom Scope → Sound** on every laptop. On the sender select **Audible two-tone (1.1–2.6 kHz)**; a listener hears every preset at once, whichever is selected on it. Click **Start listening** on the receiver, allow the microphone if macOS asks, and wait for **Ready**. On the sender, leave **Send a backup copy** checked, type `HELLO` and click **Send message**. Both passes take about six seconds. Check **Received messages** on the receiver. [Sound setup and Classic mode](sound/README.md)

To investigate a miss on the receiving computer, use its local sound log and the [receive-only test](sound/README.md#investigate-a-missed-sound-message-on-the-receiving-computer).

If a message arrives up close and misses farther away, repeat it at both positions with the same volume and count the exact receipts. [Weak-signal changes and distance test](sound/README.md#repeat-a-weak-signal-distance-test)

For a custom band, set the **Starting frequency** slider to the same value on the sender and receiver. [Frequency trial procedure](sound/README.md#find-the-frequency-range-that-works-between-two-laptops)

For continuous dongle messaging, enable **Lossless stream** on both laptops and choose **Start both** on each dongle, so that each side sends and receives at once and delivery is confirmed. Use **Start stream** for the first message and **Add to stream** while it runs. [Radio stream setup](docs/RUNNING.md#continuous-lossless-morse-stream)

**Dongle radio scope**

```
git clone git@github.com:allnash/MalCom.git && cd MalCom
python3 -m venv .venv && .venv/bin/pip install mpremote esptool

ls /dev/cu.usbmodem*                       # macOS; /dev/ttyACM* on Linux
tools/deploy.sh /dev/cu.usbmodemAAAA tx    # one dongle transmits
tools/deploy.sh /dev/cu.usbmodemBBBB rx    # the other receives

./start.sh                                 # the window (start.bat on Windows); add --sim for no hardware
```

**Agents over the radio.** The running scope is an MCP server: an AI agent connected to it can send a text over the radio link and read what arrives, plainly or on the lossless stream, so two agents on two machines can talk through the dongles. The **Agents** tab starts and stops it, sets its port, has copy buttons for the Claude and Codex settings, and shows what agents asked. A **Messages** panel at the right of the window keeps everything sent and received in one numbered list, names who each message is from, and beeps when one arrives. [Setting it up](docs/MCP.md)

A dongle without MicroPython needs `tools/flash-micropython.sh <port>` first.
Full instructions, what each part of the window means, and the known limits
are in [docs/RUNNING.md](docs/RUNNING.md).

In **Radio scope**, **Encrypted Morse** sends up to 19 UTF-8 bytes using a key
entered on each laptop. The receiver displays authenticated text and its exact
bytes. [Two-laptop setup and verification](docs/RUNNING.md#encrypted-morse-on-two-laptops)

## Layout

| Path | What it is |
|---|---|
| `firmware/malcom.py` | MicroPython code for both roles: transmitter (shape to transmit power, LCD waveform, Wi-Fi access point) and receiver (signal strength per packet, optional Wi-Fi channel measurements) |
| `firmware/morse.py` | Morse encoder for the transmitter (`morse <text>` on its USB serial) and the receiver dongle's own Morse decoder; `tests/test_morse.py` checks them |
| `firmware/main.py` | Starts the role stored in the dongle's `role` file on power-up |
| `tools/deploy.sh` | Copies the firmware to a dongle and sets its role |
| `tools/flash-micropython.sh` | Erases a dongle and installs MicroPython v1.29.0 |
| `start.sh`, `start.bat` | Build MalCom Scope and start it (macOS and Linux, Windows) |
| [`sound/`](sound/README.md) | Audible and ultrasonic text encoder, microphone decoder and shared Rust waveform library |
| `ui/` | MalCom Scope window with radio and sound tabs: live plots, shape detection, Morse decoding (`src/morse.rs`, tested against recordings of the real link in `tests/data/`), the lossless stream and its repair (`src/stream.rs`), encrypted Morse (`src/encrypted.rs`), the microphone permission check (`src/microphone.rs`) and body-sensing analysis |
| `docs/RUNNING.md` | How to run it and what is known not to work |
| `docs/STATUS.md` | What has been verified on hardware and what has not |
| `docs/MCP.md`, `tools/mcp.sh`, `tools/mcp.bat` | The MCP server that lets AI agents send and receive over the radio link, and the launcher an agent runs |
| `docs/SOUND-SPEED.md`, `docs/measurements/` | How fast text can go by sound: the options compared, and the recorded trials |
| `papers/` | The research this follows (Pulse-Fi and other Wi-Fi sensing work); `papers/ble-background/` is earlier Bluetooth reading |
| `AGENTS.md`, `CLAUDE.md` | Instructions for coding agents (Codex, Claude Code) |

## Why Wi-Fi and not Bluetooth

Both use the same 2.4 GHz radio on this chip, but Bluetooth on the ESP32-S3
reports only one signal-strength number per packet. Wi-Fi also reports the
channel measurement of each packet (64 subcarriers), which is what the
published heart-rate work (Pulse-Fi, UC Santa Cruz) uses.
