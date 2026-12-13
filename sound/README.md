# Laptop sound link

MalCom Scope's **Sound** tab sends typed UTF-8 text through a speaker and displays messages decoded from a microphone. Both controls and their live level plots share the same window. The text travels as audio and the app can operate offline. This directory contains the Rust audio engine and the waveform code used by both Scope tabs.

## Run on two laptops

Open an updated **MalCom Scope** on each laptop and select **Sound → Audible two-tone (1.1–2.6 kHz)** on every machine. A short series of audible tones carries the actual text. The fast modem is built into Scope. To run from source, keep the `ui/` and `sound/` directories together and run this command from their parent directory. The first build needs a current stable Rust toolchain, a C++ compiler and the Cargo dependencies.

```sh
./start.sh --audible       # macOS or Linux
# On Windows: start.bat --audible
```

On macOS, `ui/package-macos.sh` builds **MalCom Scope.app** and prints its location (normally `ui/target/apps/`). The script uses Cargo, Python 3 and the macOS command-line tools. For a native Windows source build, use the MSVC Rust toolchain with Visual Studio C++ Build Tools and the Windows SDK. On Linux, install development packages for ALSA, libudev and eframe's windowing dependencies, plus a C++ compiler and pkg-config.

1. Place the laptops on the same desk. Select their built-in audio devices. Audible two-tone supports 44.1–96 kHz streams. Use one acoustic sender at a time, including any other 22 kHz tests at the same desk.
2. On the receiving laptop, select **Start listening**. Allow microphone access if the OS asks. Wait for **Ready** and the audible frequency range.
3. On the sending laptop, enter `HELLO`, leave **Send a backup copy** checked, and select **Send message**. The blue **characters/s** estimate counts the characters in your draft once and includes the full playback time. For example, five characters in 6.1 s is about **0.82 characters/s**. The byte counter above the backup checkbox shows how much of the 240-byte limit your text uses.
4. Watch the blue speaker-output plot and the green microphone plot. Each shows the last five seconds of signal level. Read the decoded text under **Received messages**. The listener stays active for the next message. **Stop listening** releases the microphone.

For a one-laptop check, follow steps 2 and 3 in the same window. Switching to **Radio scope** keeps active audio running. Use Command+L to toggle the listener and Command+Enter to send from the sound tab. On Windows and Linux use Ctrl in place of Command.

In either two-tone mode the green plot shows the microphone's overall peak input level, which also picks up room noise. Keep listening through the backup. If the exact text hasn't appeared after playback, select **Copy sound diagnostics** on each machine before retrying. Note whether you heard the tones at each receiver. The report includes the mode, actual stream devices and rates, recent microphone peak, input gaps, pending parts and number of received messages. Delivery is confirmed in the receiving laptop's history.

When the microphone skips samples, the listener shows how many gaps it measured and the total missing time. The count stays visible after a receipt or an automatic device reconnect. Selecting **Start listening** again starts a fresh count. The sender shows when backup playback begins.

## Fast two-tone

For an ultrasonic comparison, stop listening, select **Fast two-tone (21–22.45 kHz)** everywhere, and restart both listeners. The audible and ultrasonic two-tone modes use the same message framing, timing and error correction. Fast two-tone sends pairs of frequencies from 21.0 to 22.45 kHz with Reed–Solomon error correction. Scope requests a 48 kHz stream where available and supports streams up to 96 kHz. Both devices must pass the signal over this frequency band.

Every send has a new ID and contains 1–240 UTF-8 bytes in parts of up to 32 bytes. Scope checks each part's CRC-32 and keeps valid parts across passes and microphone reconnects. It displays the message once all the parts match the whole-message CRC-32 and form valid UTF-8. A backup repeats the same parts with the same ID. Sending the same text again starts a new message.

| Message | Fast first copy | Fast with backup | Classic with backup |
|---|---:|---:|---:|
| `HELLO` (5 bytes) | 2.83 s | 6.09 s | 37.44 s |
| 105 UTF-8 bytes | 19.27 s | 39.33 s | 509.76 s |

Times are for 48 kHz playback. A ready listener can verify the first copy before it ends. With backup enabled, Scope waits out the time saved on the first copy and sends every backup part at its original time. This preserves the recovery window for a microphone that starts late. The characters/s display uses the full playback time including that wait. For the two-laptop trial, send a short greeting and a longer message, compare the exact text, then swap sender and receiver. [Hardware results](../docs/STATUS.md)

To reproduce the two one-laptop hardware checks, run these individually with the built-in microphone and speakers selected as system defaults. The first drives the sound panel's regular Send and Listen controls for a greeting with backup enabled and a second greeting with backup off. The second opens the microphone after the first part of a long message has played.

```sh
cargo test --locked --release --manifest-path ui/Cargo.toml fast_sound_panel_delivers_one_verified_receipt_with_backup_and_without -- --ignored --nocapture
cargo test --locked --release --manifest-path sound/Cargo.toml fast_late_listener_recovers_long_text_across_passes -- --ignored --nocapture
```

For a local audible check using the selected system devices:

```sh
cargo run --locked --release --manifest-path sound/Cargo.toml --example receipt_time -- --audible HELLO
```

## Classic mode and older listeners

Select **Classic (22 kHz)** on both machines for the original pulsed signal. With backup enabled it sends the original frame and a marked backup for texts up to 32 UTF-8 bytes. Longer messages use the same indexed parts and CRC checks described above, carried by the original pulsed signal.

| Text length | First pass with backup enabled | Both passes | Backup off |
|---|---:|---:|---:|
| `HELLO` (5 bytes) | 19 s | 37 s | 19 s |
| 105 bytes | 4 min 15 s | 8 min 30 s | 2 min 43 s |

For a listener running an older build, select **Classic** on the sender. Clear **Send a backup copy** to use the original single-frame format at any length. An older listener can also read the first pass of a short Classic message. Protected messages over 32 bytes require a listener that supports multipart frames.

## Classic signal and verification

The sender uses the same normalized sine function as the radio scope in `ui/`. The audio code drives it at 22,000 Hz, with 8 ms fades. Each byte begins with a timing marker. Each data bit uses one mark and one gap, 60 ms apiece. A frame carries a sync word, payload length and payload followed by a CRC-32 over the length and payload. A typed message can occupy 1–240 UTF-8 bytes. Anyone with a suitable microphone and decoder can receive the text.

The microphone callback copies samples to a bounded two-second queue. A worker measures 20 ms Hann windows at 22 kHz and neighboring bands at 21.8 and 22.2 kHz. It compares tone and quiet intervals using both the background measured at startup and a quiet level estimated from the past second. This allows a microphone that reopens during playback to recover the timing of the next frame. The timing marker and eight mark/gap pairs determine which byte timing fits best.

A driver overload warning with continuous samples lets decoding continue. Measured gaps up to 250 ms are padded to preserve timing. If the timing marker survived, the decoder can reconstruct up to eight uncertain payload bits when exactly one assignment matches the complete received CRC. Larger gaps reset frame timing and preserve previously verified parts. A recoverable microphone device error triggers up to three reopen attempts after 1, 2 and 4 seconds.

Run `cargo test --locked --release --manifest-path sound/Cargo.toml` for software checks with noise, echoes, dropped samples and damage in different parts of the two passes. Run the opt-in physical tests serially on a machine with 22 kHz-capable speakers and a microphone. These checks exercise an interrupted transmission, a receiver that starts late, and a four-part 105-byte message.

```sh
cargo test --locked --release --manifest-path sound/Cargo.toml --lib -- --ignored --nocapture --test-threads=1
```

The `--sim` flag enables simulated dongle data on **Radio scope**. The sound tab always uses the selected audio hardware. [Scope run guide](../docs/RUNNING.md)

To repeat the Fast two-tone receiver comparison on one computer, run these commands from the repository root with the speaker free. Each run listens through the full playback and reports the time to the first exact receipt, extra copies and any input gaps.

```sh
cargo run --locked --release --manifest-path sound/Cargo.toml --example receipt_time -- --no-backup 'Café test'
cargo run --locked --release --manifest-path sound/Cargo.toml --example receipt_time -- 'Café test'
```
