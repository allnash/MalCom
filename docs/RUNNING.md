# Running MalCom Scope

For laptop-to-laptop acoustic text, open **MalCom Scope** and select **Sound**. From the repository root, `./start.sh --audible` (Windows: `start.bat --audible`) opens that tab in Audible two-tone mode. It works without dongles. [Laptop sound link](#laptop-sound-link)

## Radio shape link

Two LILYGO T-Dongle-S3 dongles, about 1 m apart. One transmits a waveform
shape by changing its radio transmit power; the other measures the signal
strength of every packet. The Rust UI shows what was sent, what was received,
and which shape it recognises from the received signal alone.

## One-time setup

```
python3 -m venv .venv && .venv/bin/pip install mpremote esptool
```

A dongle that does not run MicroPython yet (hold BOOT while plugging in if it
does not answer):

```
tools/flash-micropython.sh /dev/cu.usbmodemXXXX
```

## Load the firmware

```
ls /dev/cu.usbmodem*                       # one port per dongle
tools/deploy.sh /dev/cu.usbmodemAAAA tx    # the transmitter
tools/deploy.sh /dev/cu.usbmodemBBBB rx    # the receiver
```

The role is stored on the dongle, so after this the transmitter can run from
any USB power source. Its LCD draws the shape it is sending with a moving
cursor; its LED brightens with the shape. The receiver's LCD draws the signal
strength it measures. The BOOT button on the transmitter steps through the
shapes: sine, square, triangle, saw, heart (72 per minute), flat.

## Sending Morse

### Morse speed

One Morse unit is 10 packets, 200 ms: about 2.3 s a character. **Morse
speed** on the Radio scope tab sets what this machine's dongle sends at:

| Setting | Packets a unit | A character | `WHO ARE YOU` |
|---|---|---|---|
| 1× | 10 | 2.3 s | 25 s |
| 2× | 5 | 1.2 s | 12 s |
| 3.3× | 3 | 0.7 s | 7 s |

The sender puts its speed in every packet, the receiving dongle passes it on,
and the receiving scope reads at that speed: nothing is set on the receiving
side. Both dongles need the firmware of 2026-12-13 evening or later
(`tools/deploy.sh`) and the receiving scope the same day's code; an older
receiver reads a faster sender as nonsense. It applies to plain messages,
`ID` announcements and the lossless stream.

Faster needs a stronger link, because a dot is then 5 or 3 packets and a lost
packet is a larger part of it. On a simulated link (`cargo test
faster_speeds_against_loss -- --nocapture`; 60 messages a cell, read exactly;
the percentage is of full-power packets lost, with 60% of low-power ones lost
throughout):

| Lost | 1× | 2× | 3.3× |
|---|---|---|---|
| 3% | 60 | 57 | 55 |
| 10% | 60 | 33 | 27 |
| 20% | 50 | 8 | 1 |
| 30% | 24 | 1 | 0 |

So 2× and 3.3× are for the dongles close together with a few packets in a
hundred lost, and 1× is the one that stands the 18 to 27% seen on the real
link at its worst. With a sender that manages only 46 packets a second, 3.3×
reads about half.

On our dongle (2026-12-13) the sending side does what it should: `HI` went
out in 3 s at 2× and 2 s at 3.3×, and the dongle's own log shows its six dots
as 5 packets each at 2×, and as 3, 3, 4, 3, 3, 3 packets at 3.3×. No message
at a faster speed has yet been read by another dongle.

Ten times faster is not within reach of Morse on this link. The packets come
50 a second and a dot cannot be shorter than about 3 of them. More would need
the dongles to send packets faster (not measured) or a denser code than Morse
(not written).

On USB serial: `speed 10`, `speed 5` or `speed 3`; the dongle answers
`I,speed <n>`.

### Continuous lossless Morse stream

1. Open the same updated Scope on both laptops. In **Radio scope**, turn off
   **Simulate** and **Body sensing**. Connect the dongles and choose **Start
   receiving** on one and **Start sending** on the other.
2. Check **Lossless stream** on both. For encrypted messages, also select
   **Encrypted Morse** and enter the same shared key on each laptop.
3. Type the first message and click **Start stream**. For each subsequent
   message, type it and click **Add to stream**. You can add messages while
   the radio is busy. Each entry accepts up to 80 UTF-8 bytes, or 19 with
   encryption. The sender shows airtime per transmission and queue progress.
4. Watch **Received stream** on the receiving laptop. Messages appear once
   in submission order, with their original spaces, case and punctuation.
   If a message is missing, the receiver holds later entries until it can
   recover the gap. Intentionally adding identical text twice produces two entries.
5. Leave the sender running while the receiver catches up. **Stop stream**
   ends replay and discards the sender's in-memory queue and history.
   Starting again creates a new stream. Closing or disconnecting the
   transmitter also ends the stream.

The sender interleaves new messages with repeated transmissions of its
history. With an empty queue it continues replaying. A late listener can
catch up from the beginning while the stream remains active. Longer
histories increase replay time.

**Confirmed delivery.** With **Start both** chosen on each side instead of
Start sending and Start receiving, the link is two-way and the receiver
acknowledges: after it has verified a message, and again whenever it hears a
part of one it already has, it sends a short frame saying how many messages
of the stream it holds, in order. The sender stops repeating those, shows
"N confirmed by the other side", and falls silent once everything is
confirmed, until the next message is added. Each side can send its own stream
at the same time. With one side only sending and the other only receiving
there is no way back, nothing is confirmed, and the sender repeats without
end; an enduring outage can then leave a gap indefinitely.

An acknowledgement is `RA1 ` and 13 Base32 characters, about 40 seconds on
the air: the first four bytes of the stream's ID, the count as two bytes, and
two bytes of CRC-32. It is accepted only if exact; a damaged one is dropped,
and the next says the same or more.

Each RS1 message carries a random stream ID and a sequence number. Every
part has a CRC-32. The receiver can repair one missing, extra or changed
Base32 character when there is a unique valid correction. Failing that, it
tries the wider damage one fade does on the real link, still in one place:
two neighbouring characters where one was sent, an unreadable letter (the
decoder writes `?`) standing for two, an unreadable letter with a wrong
neighbour, or two unreadable letters. An XOR parity
part can reconstruct one missing data part. A 96-bit SHA-256 fingerprint
checks the assembled bytes. Encrypted streams also authenticate the stream ID
and sequence number with AES-GCM before delivering any text. The existing
dongle Morse firmware handles RS1 frames through its ordinary USB commands.

### Encrypted Morse on two laptops

1. Connect one ESP32-S3 dongle to each laptop. Use the MalCom transmitter
   firmware on one and receiver firmware on the other. Start about 1 m apart.
   Launch Scope on both with `./start.sh` (Windows: `start.bat`) from the repo
   root. Open **Radio scope**, connect the ports, and select
   **Start receiving** on the receiver and **Start sending** on the transmitter.
2. Generate a random 32-byte shared key in a password manager and share it
   through a separate private channel. On each laptop, enable **Encrypted Morse**
   and enter the same 64 hexadecimal digits in the masked **Shared key** field.
   Keys stay in the laptop apps. Disabling the mode clears the key field.
3. On the sender, enter `Hello World`. Check the UTF-8 byte count and estimated
   airtime, then click **Send once**. Allow a full frame. The transmitter log
   reports **Morse frame sent** on completion. Look on the receiver for
   **Verified · 11 bytes** and the exact text.
4. Repeat with `Café 22`, then a message with two spaces before `Hi!` and one
   after it. Expand **UTF-8 bytes** on the receiver and compare against
   `436166c3a9203232` and `202048692120`, respectively. The limit is
   19 UTF-8 bytes, including whitespace. Accented characters can use multiple bytes.
5. Click **Repeat message** with the editor unchanged. Each repeat carries the
   same sealed frame. The receiver should keep a single receipt for it.
   **Stop Morse** stops the loop. An independent **Send once** creates a fresh
   frame, even for identical text.
6. For a negative check, enter a different valid key on the receiver and let
   a full repeat arrive. Expect **Message could not be verified**. Restore
   the correct key and wait for the next full repeat. To test interruption,
   stop the transmitter partway through a frame while the receiver shows
   **Receiving frame**, then resume repeating. Only complete, authenticated
   frames may add a receipt. Record results from both laptops.

A listening session begins when encrypted mode is enabled, the key is changed,
**Start receiving** is selected, or simulation is toggled. Ordinary fades and transmitter restarts
preserve the session's duplicate history. An entirely missed transmission
produces no receipt. Scope verifies only frames decoded from received signal
strength. The sender has no delivery acknowledgment.

On the wire, `MC1 ` precedes uppercase, unpadded RFC 4648 Base32 containing
the 12-byte OS-generated nonce, ciphertext and full 16-byte AES-256-GCM tag,
in that order. The three ASCII bytes `MC1` are the associated data. A maximum
frame uses all 80 Morse characters. Airtime includes the two guards and all
Morse marks and gaps at 200 ms per unit. The dongles receive the ASCII envelope.
[RustCrypto AES-GCM](https://docs.rs/aes-gcm/0.11.1/aes_gcm/)

### Plaintext Morse

With a transmitter running the updated MalCom firmware, open its port in the
scope, type your text in **Morse message**, and click **Repeat message**.
To change a running loop, edit the text and click **Repeat message** again.
The new message begins after the current frame finishes. Use **Send once** for
a single transmission when the transmitter is idle.
The default greeting repeats every 26.2 seconds. The Sent plot shows the power envelope, and the scope log shows
`HELLO WORLD - frame 1 sent`, then an increasing count. Click **Stop Morse** to
return to the ordinary waveform. The same controls are available on USB serial
as `morse-loop <text>` and `morse-stop`, each followed by a newline.

For a one-time send on a MicroPython transmitter, run the following from the
repo root (substitute its port for COM3). This runs the local firmware from
a temporary mount and then restarts the board with its existing startup files.

```sh
mpremote connect COM3 mount firmware exec "import malcom; malcom.run_tx(message='HELLO WORLD')" + reset
```

To repeat the greeting until you press Ctrl+C, start the receiver first and
run this from the repo root with the transmitter's port:

```sh
mpremote connect COM3 mount firmware exec "import malcom; malcom.run_tx(message='HELLO WORLD', repeat=True)"
```

Run the updated receiver on the second dongle (replace `COM4` with its port):

```sh
mpremote connect COM4 mount firmware exec "import malcom; malcom.run_rx()"
```

Watch for `M,HELLO WORLD` between the receiver's `D,...` signal-strength lines.
Use separate terminals and keep the dongles about 1 m apart for the first run.
Close Thonny or the scope if it has either port open.

With the updated transmitter firmware running, open its USB serial port at
115200 baud and send the following line with a newline:

```text
morse hello world
```

The command `morse` alone sends the same greeting. A message can contain
up to 80 characters using letters, digits and spaces. Each command sends
once. Wait for `I,morse complete` before sending another. The usual shape
then continues. Close the scope if it holds the transmitter port.

The receiver can read the message from RSSI. During marks the selected
waveform varies within 15.5–20 dBm of transmit power. Gaps use 2 dBm and
packets continue at the normal 50 Hz rate. Pick a threshold between the
observed low and high RSSI bands and time their transitions using the RX
timestamp (the last field of each `D` line). One unit is 200 ms. Dots
and dashes last 1 and 3 units. Gaps between marks, letters and words last
1, 3 and 7 units. A low guard of 10 units brackets the message.

`HELLO WORLD` reads `.... . .-.. .-.. --- / .-- --- .-. .-.. -..`.
The scope shows the waveform. The message is decoded twice, independently:

- **On the receiver dongle.** It decodes the message from RSSI and prints the
  text on its USB serial port as `M,<text>`. The scope shows it as "dongle read".
- **In the scope.** The line "Morse read from signal strength" shows the last
  message the scope itself read from the same signal, and the one being read
  while it arrives. It prints each finished message on the terminal as
  `MORSE <text>`, plus a `STATUS` line every 5 seconds.

The scope's decoder judges each packet strong or weak against a level that
follows the signal packet by packet, because on the real link the whole
signal swings by about 10 dB within a second. Once four characters have been
read, a letter it cannot make out is shown as `?` and reading goes on. A
silent stretch only ends a message if weak packets kept arriving in it; a
dropout does not. How it fares on recordings of the real link is in
[STATUS.md](STATUS.md).

With the transmitter on USB, the Send Morse box sends one message.
To exercise the encoder without dongles, run
`python -m unittest discover -s tests` from the repository root.

## The UI

```
./start.sh            # macOS and Linux: connects to every dongle plugged in
./start.sh --sim      # no hardware: simulated link
start.bat             # Windows; options work the same way
```

`start.sh` and `start.bat` build MalCom Scope and open it. They need
[Rust](https://rustup.rs) and say so if it is missing. On Linux and Windows
they run `cargo run --locked --release` in `ui/`.

On macOS `start.sh` builds and opens the packaged app (`ui/package-macos.sh`)
instead of the bare program. What the scope prints then goes to
`~/Library/Logs/MalCom Scope/malcom-scope.log`. Close the scope with its window or Cmd-Q.

### The Messages panel

At the right of the window, beside every tab:

- **Who is on the air.** Each dongle heard, by the name it announced or the
  last four characters of its address (`dongle 85A4`), with its signal while
  its packets are arriving (green dot) or when it was last heard.
- **This machine.** A name of up to 8 letters and digits. **Say once** sends
  `ID <name>` one time. **Keep saying** makes the dongle repeat it between
  messages, in the Start both role so that it still hears; a listener then
  shows the name against that dongle and on its messages. A name that changes
  has to be heard twice before it is taken up, and repeats of a known name
  are not listed again.
- **The mailbox.** Everything sent and received in one list. Each entry has a
  number, the time of day, who it is from, the text, and how it travelled:
  plain or lossless, read by the scope, the dongle or both, confirmed or not,
  typed here or sent by an agent. The numbers are the order in which things
  were sent or finished arriving on this machine, so they do not depend on
  the two machines' clocks agreeing. On the lossless stream the order is also
  the sender's: its messages are delivered in the order they were added.
- **A message the sender keeps repeating** is one entry: the same text again
  from the same dongle, with nothing in between, adds to a count shown as
  "×6, last 18:52:14" and does not beep again. So another side's **Repeat
  message** does not fill the list.
- **The box at the bottom** sends what is typed: plain Morse, or on the
  lossless stream while that is on. A message can be typed and sent at any
  time, also while another is on the air: each is listed at once, marked
  **WAITING TO BE SENT**, then **ON THE AIR NOW**, then as sent, and they go
  out in the order typed. One that could not be sent stays listed as **NOT
  SENT** with the reason. By sound, a message typed while the speaker is
  playing waits for it in the same way.
- **Beep** plays a short sound when a message arrives.
- **Sound link.** Messages sent and heard in the Sound tab are in the same
  list, marked "by sound".

The mailbox, the name, the MCP port and the sound link's preset and role are
kept between runs, on macOS in `~/Library/Application Support/MalCom Scope/`
(`mailbox.tsv`, `name.txt`, `mcp-port.txt`, `sound.txt`): the scope starts
with the sound link as it was left, listening again if it was, unless a
preset is given on the command line. The last 300 entries are read back at the start. Delete
`mailbox.tsv` with the scope closed to empty the mailbox. `--sim` keeps
nothing.

Who a message is from is reported by the receiving dongle, on firmware from
2026-12-13 or later (`tools/deploy.sh`); before that every sender shows as
"the other dongle".

### What the Radio scope tab shows

- **Who sends what.** A dongle never hears itself. With one dongle that only
  sends, **We send** and its graph show this dongle's own transmit power.
  Once another dongle is heard, **They send** and the violet graph are the
  other dongle's transmission as its packets state it, and **We receive**
  (green) is how strongly those packets arrive here; the two follow each
  other, which is what "their sent vs our received match" measures. A dongle
  in the both role sends as well, and then **We send** (blue) is drawn above
  them: three graphs, ours and the two ends of theirs.
- **They send** names the shape the other dongle says it is sending.
- **Detected from signal strength** is worked out from the received signal
  only: find how often it repeats, average it onto one cycle, compare that
  cycle with each shape. In place of a shape it says **NO SIGNAL** when no
  dongle here is printing anything, **SENDING ONLY** when this machine's
  dongle only sends, so there is nothing received to look at, and **NOBODY
  HEARD** when the dongle is listening and no other dongle's packets arrive:
  the other dongle then is not sending (it needs Start sending or Start
  both), is out of range, or is on old firmware.
- **Repeat rate** is the strongest repeat between 40 and 180 per minute; the
  heart shape reads 72.
- The shape buttons change the transmitter's shape when it is on USB too.
- **Body sensing** is described [below](#body-sensing).

The scope keeps reading and decoding while its window is hidden or covered.

### The microphone on macOS

macOS gives audio only to an app the person has allowed; one that is not
allowed gets silence and no error. It files that permission under whatever
started the program. Opened as the packaged app, that is MalCom Scope: the
first time you click **Start listening** macOS shows its prompt, and listening
starts once you allow it. Run as the bare program from a terminal or an
editor, the permission belongs to that terminal or editor, and if the
microphone is off for it the scope can do nothing about it. That was the case
on 2026-12-13 when the scope was run from inside an editor.

If the microphone has been refused, **Start listening** says so and shows
**Open Microphone settings**. `./start.sh --microphone-status` prints where
the program stands (`Allowed`, `NotAsked` or `Refused`) without opening a
window. The app is signed afresh on every build, so macOS may ask again after
one.

### Options and terminal output

| Option | What it does |
|---|---|
| `--sim` | Simulated link, no dongles. Labelled as simulated in the window. |
| `--body` | Starts with Body sensing on and asks the dongles for measurements. |
| `--sound`, `--audible` | Opens the Sound tab with Audible two-tone selected. |
| `--two-tone` | Opens the sound tab with Fast two-tone selected. |
| `--record <file>` | Appends every line the dongles print to the file. |
| `--commands <file>` | Sends each line appended to the file to every connected dongle, for example `echo csi >> commands.txt`. |
| `--screenshot <file>` | Saves a picture of the window as a PNG after 6 seconds (`--screenshot-after <seconds>` to change that) and closes. With `--sim`, a way to see the scope without dongles or to check a change to its look. |
| `--agents` | Opens the Agents tab. |
| `--mcp` | No window: MalCom's MCP server on standard input and output, for an AI agent. Run it through `tools/mcp.sh`; see [MCP.md](MCP.md). |
| `--mcp-port <n>`, `--no-mcp` | The scope serves MCP at `http://127.0.0.1:47800/mcp`. These move it to another port, or start with it stopped; both can be changed in the Agents tab. |
| `--microphone-status` | No window: prints whether macOS allows this program the microphone. |
| `--replay <file>` | No window: runs the decoders over a recorded file. Prints what the ordinary decoder reads, then frame by frame what the transmitter sent (rebuilt from each packet's own record of its power) beside what the frame decoder read from the signal, and what the lossless test made of it. |

Put options after `--` when using `cargo run`. On the terminal the scope prints:

- `STATUS ...` every 5 seconds: packets, percentage lost, the shape sent and
  detected, signal strength, how well sent and received match, and the Morse
  message being read.
- `BODY ...` every 5 seconds while measurements arrive: how many, how many
  per second, and the breathing and heartbeat readings.
- `MORSE <text>` for each message the scope decodes, and `DONGLE_MORSE <text>`
  for each one the receiver dongle decodes itself.

`--record` with `--commands` is the way to work a dongle from a script while
the scope stays attached; see the USB note under [Known limits](#known-limits).

## Body sensing

The receiver joins the transmitter's Wi-Fi access point (`malcom-tx`). The
transmitter then sends it a steady stream of small packets, and for each one
the receiver reports the Wi-Fi channel measurement: the strength of 64
subcarriers. A chest moving between the dongles changes those strengths
slightly. The scope looks for a repeat at 6 to 30 per minute (breathing) and
at 48 to 130 per minute (heartbeat).

1. Both dongles on the current firmware (`tools/deploy.sh`). The transmitter
   matters: only the current firmware holds steady full power while a
   receiver is measuring. Its shapes and Morse pause for that time.
2. Dongles about 1 m apart, raised off the desk, nothing between them but the
   person.
3. In the scope attached to the receiver, click **Body sensing** (or send the
   receiver `csi`; `nocsi` turns it off). The log shows `joining malcom-tx`,
   then `channel measurements on`.
4. The person sits still between the dongles. Nothing is shown for the first
   30 seconds; a rate read from a few breaths is noise.
5. Read **Breathing** and **Heartbeat (experimental)**, each with a "repeat
   strength". Treat a reading as real only if it is steady from one window to
   the next and follows the person: it should fall apart when they leave, and
   move when they breathe in time with a clock at a different rate.

How many measurements arrive depends on signal strength. About 20 per second
is what a healthy link gives. Below about -85 dBm the Wi-Fi link falls back to
a slow mode that carries no measurement and they slow to a trickle.

What has and has not been shown is in [STATUS.md](STATUS.md). In short: the
measurements flow; no reading has yet been tied to a person.

## Switching a dongle between sending and receiving

Each connected dongle has its own row at the top of the scope: what it is
doing now and four buttons.

| Button | The dongle then | Row shows |
|---|---|---|
| **Start sending** | transmits only | SENDING |
| **Start receiving** | listens only | RECEIVING |
| **Start both** | transmits and listens at the same time (full duplex) | SENDING + RECEIVING |
| **Stop** | turns its radio off | STOPPED |

With both dongles on **Start both**, each machine sends its own waveform and
Morse and at the same time reads the other's, so the two sides do not have to
take turns, and the lossless stream can confirm delivery. Body sensing is not
available in that role.

The dongle remembers the last choice and comes back in it after a power
cycle. A stopped dongle prints nothing more, so the plots stand still until
it is started again.

The same on USB serial: `tx`, `rx`, `duplex` or `idle` followed by a newline.
The dongle answers `I,malcom role=<role>`, and says it again whenever a
program connects.

## Known limits

- **The Mac's serial port jams if a dongle sends while no program has its
  port open**, and then only unplugging and replugging the dongle helps (six
  times on 2026-12-13). The scope and the firmware guard against it: the
  dongle only sends while the scope's heartbeat keeps arriving, and the scope
  tells it to go quiet when you close the window or disconnect a port. Since
  that went in the scope has been stopped and started fifteen times, twice
  during body sensing, without a jam. So close the scope with its window, not
  by killing it. To stop it from a script, append `quiet` to its `--commands`
  file first, wait a second, then stop it. `tools/deploy.sh` needs the port to
  itself: close the scope first. Thonny, `mpremote` and builds of the scope
  from before this do not send the heartbeat and can still jam the port.
- **The signal between the dongles has been weak**, about -66 dBm at full
  power even at 1 m, where much stronger is normal. The cause has not been
  found. A likely one is the dongle's small antenna sitting right against the
  laptop or hub it is plugged into; a short USB extension cable and a clear
  line between the two dongles is the first thing to try. At the lowest transmit
  power 10 to 30% of packets are lost.
- **Morse survives that link but not everything.** On 15 minutes of the real
  link with 27% of packets lost, the scope read 18 of 28 messages exactly and
  another with one wrong letter. A fade that wipes out several letters still
  loses the message; the next repeat usually gets through. The lossless
  stream repairs the damage one fade does to a frame, not more.
- **The lossless stream is slow on this link.** One part is about two minutes
  on the air, and a fade that breaks a frame comes about once a minute, so
  most parts need several passes. It has not yet delivered a whole message
  over the air on our side.
- Signal strength is reported in whole dB and the radio has about eleven power
  steps, so a sine and a triangle look alike; the UI shows the match with
  every shape. While Morse is being sent the shape reading means nothing.
- **With Body sensing on, the shape link is starved**: the receiver spends its
  time on channel measurements and reports only a few shape packets a second,
  so Morse and shape detection are unreliable until it is turned off.
- **Body sensing readings are not yet tied to a person**, and the heartbeat
  reading is experimental: a heartbeat changes the signal far less than
  breathing does. The published ESP32 result (Pulse-Fi, see `papers/`) needs a
  trained model and a still, seated person.

## Laptop sound link

1. Open an updated copy of Scope on every laptop. In **Sound**, select **Audible two-tone (1.1–2.6 kHz)** on the sending laptop. A listener hears every preset at once, whichever is selected on it, so the receiving laptops need no matching setting. From a checkout, use `./start.sh --audible` or `start.bat --audible`. The audio link works offline once built.
2. On the receiving laptop, choose the built-in microphone, click **Start listening**, allow microphone access and wait for **Ready**.
3. On the sending laptop, choose the built-in speaker, leave **Send a backup copy** checked, type `HELLO` and click **Send message**. Keep the laptops close for the first test. The first pass takes about 3 seconds and both passes take 6 seconds. With **Classic** selected on both laptops those times are about 19 and 37 seconds.
4. Look under **Received messages** on the receiving laptop for the exact text. Longer messages show how many parts the microphone has verified. Keep the listener running through the second pass if parts are missing. The sender reports when playback ends. Delivery confirmation is visible on the receiver.

A custom **Starting frequency** is the exception: a band tuned with the slider is heard only by a listener tuned to the same value. Between runs, stop the listener and select the same **Starting frequency** on both machines to test intermediate two-tone bands. [Frequency trial procedure](../sound/README.md#find-the-frequency-range-that-works-between-two-laptops)

The blue plot shows speaker output. The green plot shows microphone input level in both two-tone modes and the measured 22 kHz level in **Classic**. A verified message is the delivery check. Use one acoustic sender at a time. If a message is missing, let the backup finish and select **Copy sound diagnostics** on each machine. Save the reports together before changing devices or moving the laptops. Record whether you could hear the tones at each receiver. To compare modes, change the mode on the sending laptop. Selecting the same mode on the listener as well makes its **Ready** line and level meter refer to that mode; it is not needed for the message to arrive.

**Roles, as for a dongle.** The row at the top of the Sound tab says what
the sound link is doing on this laptop and changes it:

| Button | The laptop then | Row shows |
|---|---|---|
| **Start sending** | sends when you send; microphone off | SENDING |
| **Start receiving** | listens; sending from here is switched off | RECEIVING |
| **Start both** | listens all the time and sends when you send | SENDING + RECEIVING |
| **Stop** | microphone off, any playback stopped | STOPPED |

With **Start both** on two laptops each can send to the other without anyone
changing a setting in between. It is not two conversations at once: two
messages played at the same moment on the same preset drown each other, so
take turns, or let the backup copy carry it. A laptop that listens while its
own speaker plays hears its own message; the Messages panel lists that as
"our own message, heard back" and does not beep for it.

**IDs and confirmed delivery.** Every message by sound goes out with the
sender's ID and a number in front of the text, as in `NASH#12 Hi`: the
machine's name from the Messages panel, or four characters made up once if it
has none. With it:

- two messages with the same words are two messages, and each says who sent
  it; the receiving side shows the text and "from NASH#12";
- the receiver answers `ACK NASH#12` once the sender's backup copy has ended,
  and the sender's Messages panel then shows the message as **confirmed by
  the other side**;
- without a confirmation the message is sent again with the same ID, three
  times in all, and then shown as **not confirmed**. A receiver that already
  has it does not list it twice, and confirms again;
- a laptop's own message heard by its own microphone is recognised by its ID.

Both laptops need **Start both** for this: confirming takes a speaker, and
hearing a confirmation takes a microphone. Nothing is sent a second time
until another machine has been heard using IDs, because a laptop on an older
build would list every repeat as a new message; to such a laptop a message
looks like `NASH#12 Hi`, and it shows as **not confirmed** here. On **Classic**
the ID adds about 11 seconds a copy and a confirmation takes about half a
minute; on the two-tone presets both are a second or two. Confirmations are
not kept across a restart: a message confirmed before it shows as not
confirmed after.

The line "Backup verified: the second copy of the message above, nothing new"
is not a lost message. It is the backup copy of the one just listed.

The **Messages** panel's box sends by sound when **Send by: Sound** is chosen
there, with the preset, speaker and backup setting of the Sound tab, and
messages heard by sound are listed in the panel with everything else.

You can run both controls in one Scope window to check a single laptop. Active audio continues when you switch to **Radio scope**. On macOS, run `ui/package-macos.sh` from the repository root to build a Finder-launchable copy of Scope. [Audio setup and protocol](../sound/README.md)
