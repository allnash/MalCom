# Status

Last updated 2026-12-13.

## Verified on hardware (one dongle, MAC 30:ed:a0:d7:85:44)

- MicroPython v1.29.0 (generic ESP32-S3 build) has ESP-NOW, settable transmit
  power (2 to 20 dBm) and the Wi-Fi channel-measurement calls
  (`WLAN.csi_enable` and friends).
- Transmitter role: 50 lines per second on USB serial, shape changes on a
  host command, access point `malcom-tx` starts on channel 1.
- The Rust window connects to the dongle and plots the transmitted shape live.

## Verified on one MacBook Pro

The [22 kHz Rust sound apps](../sound/README.md) used the built-in speakers and microphone at 48 kHz, with system output at 6% and input at 50%. The listener displayed the exact text `Café 22` entered in the sender window. In a separate physical run, one listener recovered `Rust 22`, discarded a transmission stopped after its length field, and then recovered `Café` without restarting. The blue plot shows the sender's output level and the green plot shows the carrier level measured by the microphone. The radio scope ran separately with `--sim`.

Reception distance, audibility on the intended hardware, and delivery to a second laptop still need a physical check. Start the receiving app on that laptop, wait for Ready, then send two distinct short messages at the intended distance.

## Verified on simulated data only

- Shape detection from signal strength (`cargo test` in `ui/`): all five
  shapes recognised, heart shape reads 72 per minute, flat noise is not a shape.
- Body sensing analysis: a 15 per minute breathing ripple and a 30 times
  weaker 66 per minute heartbeat ripple are both found.

## Never run

- **Receiver role.** Only one dongle has been connected so far. First things
  to check when a second one is available:
  1. the receiver prints `D,...` lines (it hears the transmitter);
  2. the received signal strength actually follows the transmit power
     (`sent vs received match` in the window should be near 1.0);
  3. no packets lost at 1 m (`lost` in the window).
- **Body sensing on two dongles.** Open questions, in order:
  1. does the receiver join `malcom-tx` and print `I,channel measurements on`;
  2. do `C,...` lines arrive at about 50 per second (they come from small
     packets the transmitter sends to the receiver alone; broadcast packets
     are sent at a rate that carries no channel measurement);
  3. does joining the access point disturb the shape link.
- **The LCD drawings.** The code runs without error; nobody has confirmed what
  the screens show.
- **Heart rate from a real person.** Expect breathing to work first.

## Known problem

The dongle's USB serial port stops answering after a few minutes with no
program connected (seen three times on macOS 26 on 2026-12-13; cause not
found). A replug fixes it. Keeping the window open keeps the port alive.
