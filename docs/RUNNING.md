# Running the MalCom shape link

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

## The UI

```
cd ui && cargo run --release            # connects to every dongle plugged in
cd ui && cargo run --release -- --sim   # no hardware: simulated link
```

- **Sent** is the shape the transmitter says it is sending.
- **Detected from signal strength** is worked out from the received signal
  only: find how often it repeats, average it onto one cycle, compare that
  cycle with each shape.
- **Repeat rate** is the strongest repeat between 40 and 180 per minute; the
  heart shape reads 72.
- The shape buttons change the transmitter's shape when it is on USB too.
- **Body sensing** asks the receiver to join the transmitter's Wi-Fi access
  point and report the Wi-Fi channel measurement (64 subcarriers) of every
  packet, and looks for a breathing-rate and a heartbeat-rate repeat in it.

## Known limits

- **The dongle's USB serial port stops answering** after a few minutes with no
  program connected to it (seen twice on 2026-12-13). Unplug and replug it,
  and keep the UI running so the port stays open.
- Signal strength is reported in whole dB and the radio has about eleven power
  steps, so a sine and a triangle look alike; the UI shows the match with
  every shape.
- **Body sensing has only been run on simulated data.** The firmware path for
  it has not been run on two dongles yet, and the heartbeat reading is
  experimental: a heartbeat changes the signal far less than breathing does.
  The published ESP32 result (Pulse-Fi, see `papers/`) needs a trained model
  and a still, seated person.
