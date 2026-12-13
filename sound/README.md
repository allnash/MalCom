# 22 kHz sound link

MalCom Scope's **22 kHz sound** tab sends typed UTF-8 text through a speaker and displays messages decoded from a microphone. Both controls and their live level plots share the same window. The text travels as audio and the app can operate offline. This directory contains the Rust audio engine and the waveform code used by both Scope tabs.

## Run on two laptops

Open **MalCom Scope** on each laptop and select **22 kHz sound**. To build it from source, keep the `ui/` and `sound/` directories together and run this command from their parent directory. The first build needs a current stable Rust toolchain and the Cargo dependencies.

```sh
cargo run --locked --release --manifest-path ui/Cargo.toml -- --sound
```

On macOS, `ui/package-macos.sh` builds **MalCom Scope.app** and prints its location (normally `ui/target/apps/`). The script uses Cargo, Python 3 and the macOS command-line tools. On Linux, install development packages for ALSA, libudev and eframe's windowing dependencies, plus a C compiler and pkg-config.

1. Place the laptops on the same desk. Select their built-in audio devices. Use speakers and a microphone that support a stream of at least 48 kHz.
2. On the receiving laptop, select **Start listening**. Allow microphone access if the OS asks. Wait for **Ready. Listening at 22 kHz.**
3. On the sending laptop, enter `HELLO` and select **Send message**. The window estimates how many seconds the transmission will take.
4. Watch the blue speaker-output plot and the green microphone plot. Each shows the last five seconds of signal level. Read the decoded text under **Received messages**. The listener stays active for the next message. **Stop listening** releases the microphone.

For a one-laptop check, follow steps 2 and 3 in the same window. Switching to **Radio scope** keeps active audio running. Use Command+L to toggle the listener and Command+Enter to send from the sound tab. On Windows and Linux use Ctrl in place of Command.

If the microphone plot stays near its background level throughout playback, check the device selections and bring the laptops closer. The hardware's response at 22 kHz determines range. A rejected or interrupted packet produces no message in the history. Send it again when the listener is ready.

## Signal and verification

The sender uses the same normalized sine function as the radio scope in `ui/`. The audio code drives it at 22,000 Hz, with 8 ms fades. Each byte begins with a timing marker. Each data bit uses one mark and one gap, 60 ms apiece. A packet carries a sync word, a UTF-8 byte length, 1–240 bytes of text and a CRC-32 over the length and text. On-air time is about 23 seconds for eight text bytes. Anyone with a suitable microphone and decoder can receive the text.

The listener measures a 20 ms Hann window at 22 kHz and in neighboring bands at 21.8 and 22.2 kHz. It ranks candidate byte timings by the contrast of the marker and the eight mark/gap pairs. This tolerates the short acoustic tail measured after a pulse on the MacBook Pro. Only complete packets with a valid checksum and UTF-8 payload are displayed.

Run `cargo test --locked --manifest-path sound/Cargo.toml` for software checks. The following opt-in check sends two messages through the default speakers and microphone, with an interrupted message between them.

```sh
cargo test --locked --manifest-path sound/Cargo.toml --release --lib speaker_to_microphone -- --ignored --nocapture
```

The `--sim` flag enables simulated dongle data on **Radio scope**. The sound tab always uses the selected audio hardware. [Scope run guide](../docs/RUNNING.md)
