# 22 kHz sound link

MalCom Scope's **22 kHz sound** tab sends typed UTF-8 text through a speaker and displays messages decoded from a microphone. Both controls and their live level plots share the same window. The text travels as audio and the app can operate offline. This directory contains the Rust audio engine and the waveform code used by both Scope tabs.

## Run on two laptops

Open **MalCom Scope** on each laptop and select **22 kHz sound**. To build it from source, keep the `ui/` and `sound/` directories together and run this command from their parent directory. The first build needs a current stable Rust toolchain and the Cargo dependencies.

```sh
cargo run --locked --release --manifest-path ui/Cargo.toml -- --sound
```

On macOS, `ui/package-macos.sh` builds **MalCom Scope.app** and prints its location (normally `ui/target/apps/`). The script uses Cargo, Python 3 and the macOS command-line tools. On Linux, install development packages for ALSA, libudev and eframe's windowing dependencies, plus a C compiler and pkg-config.

1. Place the laptops on the same desk. Select their built-in audio devices. Use speakers and a microphone that support a stream of at least 48 kHz. Use one acoustic sender at a time, including any other 22 kHz tests at the same desk.
2. On the receiving laptop, select **Start listening**. Allow microphone access if the OS asks. Wait for **Ready. Listening at 22 kHz.**
3. On the sending laptop, enter `HELLO`, leave **Send a backup copy** checked, and select **Send message**. The window shows the time for each pass and the total.
4. Watch the blue speaker-output plot and the green microphone plot. Each shows the last five seconds of signal level. Read the decoded text under **Received messages**. The listener stays active for the next message. **Stop listening** releases the microphone.

For a one-laptop check, follow steps 2 and 3 in the same window. Switching to **Radio scope** keeps active audio running. Use Command+L to toggle the listener and Command+Enter to send from the sound tab. On Windows and Linux use Ctrl in place of Command.

The traces can have different heights and shapes. The receiver measures the contrast between tone and quiet intervals. If the microphone plot stays near its background level throughout playback, check the device selections and bring the laptops closer. If you see an incomplete copy, keep listening through the backup. If the exact text still hasn't appeared after playback, send it again. The sender has no return channel to confirm delivery.

## Backup copies and longer text

Update both laptops to use the default backup mode. For up to 32 UTF-8 bytes it sends the original frame and then a marked backup. A listener can recover either copy and shows the message once. For longer text it sends parts of up to 32 data bytes. Each part has a send ID, index, total byte count, whole-message checksum and its own frame checksum. The second pass repeats the parts. The receiver keeps verified parts through a microphone gap or reconnect and can combine them across passes. Only a complete message that passes the whole-message checksum and UTF-8 validation enters the history.

| Text length | First pass with backup enabled | Both passes | Backup off |
|---|---:|---:|---:|
| `HELLO` (5 bytes) | 19 s | 37 s | 19 s |
| 105 bytes | 4 min 15 s | 8 min 30 s | 2 min 43 s |

For a listener running an older build, clear **Send a backup copy** to use the original single-frame format at any length. An older listener can also read the first pass of a short message. Protected messages over 32 bytes require the updated listener.

## Signal and verification

The sender uses the same normalized sine function as the radio scope in `ui/`. The audio code drives it at 22,000 Hz, with 8 ms fades. Each byte begins with a timing marker. Each data bit uses one mark and one gap, 60 ms apiece. A frame carries a sync word, payload length and payload followed by a CRC-32 over the length and payload. A typed message can occupy 1–240 UTF-8 bytes. Anyone with a suitable microphone and decoder can receive the text.

The microphone callback copies samples to a bounded two-second queue. A worker measures 20 ms Hann windows at 22 kHz and neighboring bands at 21.8 and 22.2 kHz. It compares tone and quiet intervals using both the background measured at startup and a quiet level estimated from the past second. This allows a microphone that reopens during playback to recover the timing of the next frame. The timing marker and eight mark/gap pairs determine which byte timing fits best.

A driver overload warning with continuous samples lets decoding continue. Measured gaps up to 250 ms are padded to preserve timing. If the timing marker survived, the decoder can reconstruct up to eight uncertain payload bits when exactly one assignment matches the complete received CRC. Larger gaps reset frame timing and preserve previously verified parts. A recoverable microphone device error triggers up to three reopen attempts after 1, 2 and 4 seconds.

Run `cargo test --locked --release --manifest-path sound/Cargo.toml` for software checks with noise, echoes, dropped samples and damage in different parts of the two passes. Run the opt-in physical tests serially on a machine with 22 kHz-capable speakers and a microphone. These checks exercise an interrupted transmission, a receiver that starts late, and a four-part 105-byte message.

```sh
cargo test --locked --release --manifest-path sound/Cargo.toml --lib -- --ignored --nocapture --test-threads=1
```

The `--sim` flag enables simulated dongle data on **Radio scope**. The sound tab always uses the selected audio hardware. [Scope run guide](../docs/RUNNING.md)
