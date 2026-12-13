# 22 kHz sound link

Two native Rust windows send UTF-8 text from a laptop speaker to another laptop's microphone. The applications operate offline. The sender plays one transmission when you select **Send**. The listener processes microphone samples locally and keeps verified messages in the window until you close it.

## Run on two laptops

Copy this source folder to the other laptop, or use an app built for its operating system and CPU. With a current stable Rust toolchain, run these commands from the repository root in the appropriate terminals. Cargo downloads dependencies on the first build. The resulting binaries can run with networking disabled.

| Laptop | Command |
| --- | --- |
| Receiving laptop | `cargo run --locked --release --manifest-path sound/Cargo.toml --bin listener` |
| Sending laptop | `cargo run --locked --release --manifest-path sound/Cargo.toml --bin sender` |

On macOS, `sound/package-macos.sh` builds **Sound Sender.app** and **Sound Listener.app** under Cargo's target directory in `apps/`. The script uses Cargo, Python 3 and the macOS command-line tools. On Linux the source build also needs the platform development packages for CPAL and eframe, including ALSA, a C compiler and pkg-config.

1. Place the laptops on the same desk. Select their built-in audio devices. Use speakers and a microphone that support a stream of at least 48 kHz.
2. In **Sound Listener**, select **Start listening**. Allow microphone access if the OS asks. Wait for **Ready** while it measures the background.
3. Enter a short message in **Sound Sender** and select **Send**. The window estimates the duration in seconds. Command+Enter on macOS or Ctrl+Enter on Windows and Linux activates the main button in either window.
4. Watch the blue speaker-output plot and green microphone plot. Each shows the last five seconds of signal level. Read the exact text under **Received messages**. The listener stays active for the next message. **Stop** releases its microphone.

If the microphone plot stays near its background level throughout playback, check the device selections and bring the laptops closer. The hardware's response at 22 kHz determines range. A rejected or interrupted packet produces no message in the history. Send it again when the listener is ready.

## Signal and verification

The sender uses the same normalized sine function as the radio scope in `ui/`. The audio code drives it at 22,000 Hz, with 8 ms fades. Each byte begins with a timing marker. Each data bit uses one mark and one gap, 60 ms apiece. A packet carries a sync word, a UTF-8 byte length, 1–240 bytes of text and a CRC-32 over the length and text. On-air time is about 23 seconds for eight text bytes. Anyone with a suitable microphone and decoder can receive the text.

The listener measures a 20 ms Hann window at 22 kHz and in neighboring bands at 21.8 and 22.2 kHz. It ranks candidate byte timings by the contrast of the marker and the eight mark/gap pairs. This tolerates the short acoustic tail measured after a pulse on the MacBook Pro. Only complete packets with a valid checksum and UTF-8 payload are displayed.

Run `cargo test --locked --manifest-path sound/Cargo.toml` for software checks. The following opt-in check sends two messages through the default speakers and microphone, with an interrupted message between them.

```sh
cargo test --locked --manifest-path sound/Cargo.toml --release --lib speaker_to_microphone -- --ignored --nocapture
```

The existing dongle waveform scope is available with `cargo run --release --manifest-path ui/Cargo.toml -- --sim`. It shows simulated radio signals when started this way. The two sound apps plot the audio produced and measured on their own laptop. [Repo run guide](../docs/RUNNING.md)
