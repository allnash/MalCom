# Laptop sound link

MalCom Scope's **Sound** tab sends typed UTF-8 text through a speaker and displays messages decoded from a microphone. Both controls and their live level plots share the same window. The text travels as audio and the app can operate offline. This directory contains the Rust audio engine and the waveform code used by both Scope tabs.

## Run on two laptops

Open an updated **MalCom Scope** on each laptop and open **Sound**. On the sending machine select **Audible two-tone (1.1–2.6 kHz)**; [a listener hears every preset](#what-a-listener-hears) whichever is selected on it. A short series of audible tones carries the actual text. The fast modem is built into Scope. To run from source, keep the `ui/` and `sound/` directories together and run this command from their parent directory. The first build needs a current stable Rust toolchain, a C++ compiler and the Cargo dependencies.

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

## Investigate a missed sound message on the receiving computer

Scope saves a timestamped local sound log while you use the Sound tab. A second chat on the receiver can read it after a failure, even after Scope closes. The log contains device names, rates, selected bands, send sizes and backup settings, microphone gaps, verified part counts and delivery events. While listening in a two-tone mode it records the strongest 20 ms in-band level for each reporting interval (about one second). Message text and microphone samples stay out of the log. Scope keeps the current log and one previous 512 KiB segment.

| System | Local log |
|---|---|
| Windows | `%LOCALAPPDATA%\MalCom Scope\Logs\sound-link.log` |
| macOS | `~/Library/Logs/MalCom Scope/sound-link.log` |
| Linux | `$XDG_STATE_HOME/malcom-scope/sound-link.log`, normally `~/.local/state/malcom-scope/sound-link.log` |

**Handoff for the chat on the receiver.** Update this checkout from `main`, rebuild Scope with the start script and open **Sound**. Read the sound log on this machine, including `sound-link.previous.log` if it rolled over. For a fresh trial, start the listener at **1,125 Hz**, leave a few seconds of quiet, and have the other computer send `HELLO` once at **1,125 Hz** with backup enabled. Compare the quiet and send intervals, device and band, gap counts, and any part, damaged-frame or verified-message events. Check whether the speaker was also active on this receiver during the trial.

For an independent check, close Scope on the receiver and run this command there. It opens only the default microphone, prints **Ready**, and waits 45 seconds for the other computer's send. It exits successfully only for one exact matching message and zero wrong entries. Time to receipt in this mode starts when the receiver arms. Use this command once per trial.

```sh
cargo run --locked --release --manifest-path sound/Cargo.toml --example receipt_time -- --audible --listen-only 45 HELLO
```

If the remote send misses, run the same command on the receiver with `--listen-only 45` removed. This tests its own default speaker and microphone and reports the actual devices. A local pass and a remote miss narrow the next check to the two-computer path or differences in the selected devices and bands. A rise in band level can come from any sound in that range. A verified receipt establishes delivery. The log and probe can be investigated on the receiving machine without copying diagnostics into the sending computer's chat.

## Repeat a weak-signal distance test

For **Classic (22 kHz)**, update the receiving laptop. The listener now combines three 20 ms measurements over each 60 ms pulse and compares adjacent tone and quiet intervals. An existing Classic sender works at its usual speed. For **Audible two-tone**, update the receiver to filter out sounds outside the modem band. For **Fast two-tone** or a custom frequency, update the sender for stronger start and end markers.

At the position where a message used to miss, keep the same devices, orientation and volume. Wait for **Ready**, send `Río` with the same backup setting as before, and look for the exact text once under **Received messages**. Record the distance and how many of five sends arrived. Repeat at the close position as a control. For an independent Classic check on the receiver, use the command below and make one send from the other computer after it prints **Ready**.

```sh
cargo run --locked --release --manifest-path sound/Cargo.toml --example receipt_time -- --classic --listen-only 50 Río
```

## What a listener hears

A listener hears every preset at once: Audible two-tone, the ultrasonic
two-tone and Classic 22 kHz. The preset selected on the listening machine
only decides what its level meter and its **Ready** line refer to, and which
band it sends in. So two machines do not need the same preset selected for a
message to arrive.

The exception is a custom **Starting frequency**. The slider has 425
positions and the modem library has four receivers per program, so a band
tuned with the slider is heard only by a listener tuned to the same value
(that listener still hears the presets too). Classic and the ultrasonic
preset need the microphone running at 48 kHz or faster; on a slower stream
only the audible preset is heard.

Before 2026-12-13 a listener decoded only the preset selected on it, which
is why every machine had to be set the same way.

## Find the frequency range that works between two laptops

In **Sound**, stop listening and wait for playback to finish. Use **Starting frequency** on both machines. Drag the slider or click its numeric value and enter the same Hz on each. The modem rounds to the nearest 46.875 Hz step. The displayed **Tone band** covers all 32 tone centers, from the selected start through approximately 1,453 Hz above it. The two preset buttons restore the original low and high bands. Classic stays at 22 kHz.

1. Keep the speaker and microphone, system volume, input gain, laptop positions, message and backup setting fixed. Start at **1,125 Hz** to repeat the audible result. Click **Start listening**, wait for **Ready**, and send `HELLO` once. Count a new exact entry in **Received messages**.
2. Repeat with starting frequencies of **12,000**, **18,000** and **21,000 Hz**. At each setting, restart the listener so its strongest in-band level starts fresh. Compare the level in a quiet interval with the level after playback. Save **Copy sound diagnostics** from both ends after each run. It includes the actual band, devices, stream rates, strongest in-band level and microphone gaps.
3. If a lower band works and a higher one misses, repeat both and try halfway between them. A large drop in the in-band level narrows the problem to the sound path. Swapping sender and receiver checks the opposite direction. To distinguish speaker output from microphone pickup, repeat with a known working speaker or a reference microphone beside the receiver.

To repeat a single band on one machine using its default audio devices, run `cargo run --locked --release --manifest-path sound/Cargo.toml --example receipt_time -- --start-hz 12000 HELLO`. The example prints the actual band, devices, input gaps and receipt count.

The in-band reading is the strongest 20 ms RMS level in the selected frequency range since **Start listening**. Other sounds in that range also contribute. The green plot shows the overall microphone peak. A high setting whose upper tones approach or exceed the limit of a 44.1 kHz stream requires a device supporting at least 48 kHz.

## Fast two-tone

For an ultrasonic comparison, stop listening, select **Fast two-tone (21–22.45 kHz)** everywhere, and restart both listeners. The audible and ultrasonic two-tone modes use the same message framing, timing and error correction. Fast two-tone sends pairs of frequencies from 21.0 to 22.45 kHz with Reed–Solomon error correction. Scope requests a 48 kHz stream where available and supports streams up to 96 kHz. Both devices must pass the signal over this frequency band.

Every send has a new ID and contains 1–240 UTF-8 bytes in parts of up to 32 bytes. Scope checks each part's CRC-32 and keeps valid parts across passes and microphone reconnects. It displays the message once all the parts match the whole-message CRC-32 and form valid UTF-8. A backup repeats the same parts with the same ID. Sending the same text again starts a new message.

Each two-tone packet has stronger start and end markers. With the **Audible two-tone** preset and backup on, messages longer than 32 bytes also include one XOR parity frame after both ordinary passes. It adds about 5.4 seconds and can recover any one part missing from both passes. Earlier two-tone listeners can still read the ordinary copies. Use the updated receiver for parity recovery. Every reconstructed message must pass the whole-message checksum and UTF-8 check. If more parts are missing, Scope waits for more data. A new Send uses a new ID.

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
