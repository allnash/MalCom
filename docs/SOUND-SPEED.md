# Faster acoustic text on laptop speakers

Research bench, December 13, 2026. The comparison is for Scope's native 22 kHz UTF-8 sound tab. The browser's encrypted audible-tone demo uses different framing.

**Recommendation.** Take the protected two-tone modem to a two-laptop trial. On one MacBook it carried Scope's 105-byte message and backup in **39.33 seconds** and recovered the exact text with a different part missing from each pass. Scope's Classic mode schedules **509.76 seconds** for those same two passes. Those figures measure playback duration. In an earlier run with the updated Scope receiver, the text appeared after 326 seconds. The protected modem is now selectable as **Fast two-tone** in the sound tab on each laptop. The table below preserves the research comparison. The shipping format also protects short messages, so its five-byte greeting takes 3.04 s per pass and 6.09 s with backup. Distance, direction and reliability on the intended pair remain to be measured. [Scope hardware history](STATUS.md)

## What takes the time

Classic holds each mark or gap for 60 ms. A byte occupies 24 such intervals including its timing marker, for 1.44 s per byte. Two sync bytes, one length byte, four CRC bytes and the outer quiet intervals bring a single frame to `1.44 × (text bytes + 8)` seconds. The speaker's 48 kHz sample rate sets how finely the waveform is rendered. Raising that setting alone changes none of these durations. [Scope encoder](../sound/src/protocol.rs)

| UTF-8 payload | Scope, single frame | Scope, first / both passes with backup | Shorter Scope pulses, single frame | Two-tone trial, single frame |
|---|---:|---:|---:|---:|
| `HELLO`, 5 bytes | 18.72 s | 18.72 / 37.44 s | 4.68 s | 1.77 s |
| `Café ☕`, 9 bytes | 24.48 s | 24.48 / 48.96 s | 6.12 s | 2.03 s |
| Scope's test sentence, 105 bytes | 162.72 s | 254.88 / 509.76 s | 40.68 s | 10.73 s |

These are waveform durations, including on-air framing. Allow extra time for opening devices, arming a listener, and any retry. Scope splits long messages into 32-byte parts in backup mode and can recover different parts on each pass. The two-tone pilot sends one frame of up to 135 text bytes. Comparing single frames gives a 10.6× airtime gain for the greeting and 15.2× for the sentence. Turning off Scope's backup already halves playback for short messages. It buys no earlier first receipt, and it removes the second chance to receive the message.

## What other systems demonstrate

| Evidence | What applies here |
|---|---|
| Getreuer et al. transmitted short tokens at 94.5 **raw** bits/s in 18.5–20 kHz on smartphones, reliably at 2 m and often at 10 m. | Spreading one symbol across a known sequence helps a receiver tolerate reflections, motion and narrow-band interference. This is a design for dependable small messages. [IEEE paper and authors' summary](https://getreuer.info/papers/getreuer2018ultrasonic/index.html) |
| Tabak, Lin and Singer measured 4 kbit/s at 18–20 kHz on two laptops with coherent modulation and an adaptive equalizer. Table II reported bit error rates below the measurement limit at 2 m. At 5 m, even at full output, one direction had a 1% bit error rate. | The closest hardware match. A receiver can learn and compensate for echoes from a training sequence. A faster physical layer still needs error correction and packet checks. Test both directions. [EUSIPCO paper, experiments and Table II](https://arxiv.org/abs/2103.11261) |
| BatNet reported over 600 bit/s using eight phase states on a selected carrier in 20–24 kHz between tested smartphones, up to 6 m. Its experiments showed strong dependence on orientation. | A strict near-22-kHz requirement still leaves room to carry several bits per symbol. Phase tracking and finding a usable carrier on each pair add engineering work. [BatNet, sections 3–4](https://arxiv.org/abs/2008.00136) |
| ggwave supplies multi-frequency modulation and Reed–Solomon correction. Its stock six-tone ultrasound profile begins at 15 kHz and spans about 4.5 kHz. The source also exposes dual-tone modulation and configurable start frequencies. | An inexpensive way to test carrying a byte with two simultaneous tones. We shifted the dual-tone profile to keep every data tone near 22 kHz. Ordinary ggwave presets and Scope will each need their own matching listener. [Upstream design](https://github.com/ggerganov/ggwave) · [Protocol definitions used here](https://github.com/ggerganov/ggwave/blob/060aec73dd7123ccac200442f75bdc7369795ffe/include/ggwave/ggwave.h) |
| BatComm exceeded 47 kbit/s at about 10 cm using a dedicated ultrasound transmitter above 40 kHz and an ordinary receiving microphone. | This figure depends on different transmitting hardware. The laptop-to-laptop measurements above are a better guide for Scope. [BatComm paper](https://web.eecs.utk.edu/~jliu/publications/bai2020batcomm.pdf) |

## Two reversible experiments

**Shorter pulses on the same carrier.** In a scratch copy of the sound crate, the experiment kept the 22,000 Hz carrier and existing packet reader. It changed the chip from 60 to 15 ms, the Hann window from 20 to 5 ms, fades from 8 to 2 ms, and reference offsets from ±200 to ±800 Hz. Startup calibration stayed at 1.2 s. The adaptive quiet-level estimator needed to follow the shorter timing too. Preserving its 50-window history gave it 250 ms of audio and restored decoding after calibration on an active carrier. All six protocol tests then passed. The capture replay tested 12 varying messages (`Café ☕ 00` through `11`) with the existing 2.5 ms echo, seeded noise, and a single missing interval at a different payload position each time. Both pulse speeds used the same relative positions.

| Missing input | Current pulses, exact / 12 | Shorter pulses, exact / 12 |
|---|---:|---:|
| None | 12 | 12 |
| 60 ms | 10 | 9 |
| 120 ms | 10 | 0 |
| 240 ms | 9 | 0 |

Every other outcome was a missed message. A fixed-duration gap can erase four times as many chips at the faster setting. An operator has already reported incomplete receipts and skipped microphone samples between two laptops on an earlier build. That makes the fixed-duration dropout particularly relevant to the decision. [Hardware history](STATUS.md)

**Two tones near 22 kHz.** The trial uses ggwave's DT Fastest profile at FFT bin 448, with 48,000 samples/s and 1,024 samples per FFT. A symbol selects one of 16 frequencies for each half of a byte. The tone centers run from 21,000 to 22,453 Hz. Three FFT frames carry each coded byte in 64 ms. Markers, length and Reed–Solomon redundancy are included in the reported airtime. The pilot also checks its own length, CRC-32 and UTF-8 before displaying a receipt. Useful throughput for the 105-byte message was 78 payload bits per second of generated audio. [Runnable trial](../tools/sound_speed_trial.py)

| Software condition, 12 trials each | Exact | No receipt | Other receipt |
|---|---:|---:|---:|
| Clean, varying start offsets | 12 | 0 | 0 |
| Echo at 5.21 ms at half amplitude plus Gaussian noise | 12 | 0 | 0 |
| Receiver clock mismatch, alternating +200 and −200 ppm | 12 | 0 | 0 |
| One 64 ms fade | 12 | 0 | 0 |
| One 256 ms fade | 4 | 8 | 0 |
| Second half cut off | 0 | 12 | 0 |
| Valid modem frame carrying a bad application CRC | 0 | 12 | 0 |
| Silence | 0 | 12 | 0 |

Each row used the same five texts in rotation with deterministic offsets or fade locations. Noise standard deviation was 0.015 relative to full-scale PCM. These separate conditions measure specific failure modes. They do not give a room-level delivery probability. A separate frequency-response test attenuated the waveform by 40 dB, added −72 dBFS RMS white noise and swept a single notch across the data band. Across 12 distinct messages it recovered 12 with a flat response, 10 with a 125 Hz-wide notch, and 5 with a 400 Hz-wide notch. A device can pass a single 22 kHz tone while some of the frequencies needed for this modem are weak. The pulse experiment drops callback samples and exercises Scope's capture recovery. The two-tone experiment mutes PCM, modeling a signal fade.

**Keeping Scope's existing backup protection.** A separate software experiment sent the *actual four binary frames* produced by Scope for the 105-byte test sentence through the two-tone modem. They include the existing message ID, position, length, per-frame CRC and whole-message CRC. Each pass occupied 18.67 s of waveform plus four 250 ms gaps. Both complete passes took **39.33 s**, compared with **509.76 s** in Classic mode. The test muted part 2 on pass one and part 3 on pass two. The modem returned the other six frames. Scope's own packet reader and assembler delivered the exact sentence once, then identified the final repeat. This gives a path to about **13× shorter protected playback** while preserving current recovery behavior for this case. This waveform also passed a physical microphone test using the packet reader from `dc42c99`. The protected probe commands below replay the four Scope frames with the same planned omissions.

**If both machines must stay on the single 22 kHz carrier.** A second way to reduce airtime is to change the backup. For the four-part, 105-byte sentence, one extra 32-byte parity part can recover any one missing part. A byte-level XOR check recovered the original text and whole-message CRC for all four single-part omissions. Assuming the existing 10-byte part header, this would take 326.88 s including parity, 36% shorter than two full passes. Two missing data parts would need another repair part or a resend. This is a framing estimate and byte test. Scope would need to implement the parity format. [IETF packet parity examples](https://datatracker.ietf.org/doc/html/rfc5109#section-10)

**Lossless compression.** Raw DEFLATE changed the five-byte greeting to seven bytes, the nine-byte Unicode greeting to eleven, and the 105-byte test sentence to 92. A highly repetitive 240-byte test string shrank to nine bytes. Compression helps predictable long text. If added, measure the compressed size plus format overhead before choosing it, and verify the checksum of the original bytes after decompression. The airtime measurements above used the original text. [DEFLATE specification](https://www.rfc-editor.org/rfc/rfc1951)

**Confirmed delivery.** A checksum lets a listener reject detected corruption. A lost frame can still leave the receiver silent, and a CRC has a residual chance of undetected error. For a sender-visible receipt, have the receiver acknowledge the message ID and whole-message checksum after reassembly. On timeout, retry with a limit and show “unconfirmed” when the limit is reached. For long sends, a bitmap of missing parts can save airtime over a second full pass. A lost acknowledgement must allow another acknowledgement without displaying the text twice. This adds a return path and turnaround time, which matters particularly for short sends. [IETF link retransmission guidance](https://www.rfc-editor.org/rfc/rfc3366)

## One-way broadcast recovery

Scope's broadcast is one-way. Each listener stays silent and verifies the text locally. The sender-visible receipt discussed above requires a different operating mode.

The [broadcast trial plan](SOUND-BROADCAST-PLAN.md) describes how to establish the loss pattern at two silent receivers and decide whether a different backup is worth the change.

A packet-level comparison used the [recorded 105-byte message](../sound/tests/data/fast-multipart.hex). The audible backup currently sends four original parts, repeats the four, then sends XOR parity. The candidate replaced the first three repeats with independent repair packets. Both schedules used nine payloads of 32, 32, 32, 9, 32, 32, 32, 9 and 32 bytes, preserving the first pass and the airtime budget.

| Whole packets erased | Patterns tried | Exact recoveries with current backup | Exact recoveries with coded backup |
|---|---:|---:|---:|
| 2 | 36 | 36 | 36 |
| 3 | 84 | 80 | 84 |
| 4 | 126 | 96 | 126 |

To reproduce the calculation, zero-pad the final data part to 32 bytes. Use GF(256) with polynomial `0x11d` and repair coefficients `(4 XOR j) / (i XOR j)` for data columns `j = 0..3`. Use repair rows `i = 5, 6, 7` in the three replaced slots. Row 4 is the existing XOR tail. Erase each combination of slots, solve for the four data parts, truncate to 105 bytes and compare with the fixture. These counts cover exact byte recovery under whole-packet erasures. The proposed repair packets still need modem playback and multi-laptop testing. For that trial, compare both schedules at the same band, placement and duration. Include a short greeting as a control for misses that occur before even one packet decodes.

## What happened on this MacBook Pro

Both streams used the built-in devices at 48 kHz. System output was 100%, input was 50%, and the two-tone test waveform peaked at 0.05 full scale. The one-way checks ran the sender and listener in separate processes. The listener saw only microphone samples. Timing below starts with a ready listener.

| Two-tone message | On air | Sender launch to verified listener exit |
|---|---:|---|
| `HELLO` | 1.77 s | 2.81 s |
| `Café ☕` | 2.03 s | No receipt within 18 s |
| `Meet at 7 — east door` | 3.31 s | No receipt within 18 s |
| 105-byte test sentence | 10.73 s | 11.83 s |

The isolated four-send run yielded two exact receipts and two misses. The launch times include the pilot's one-second lead-in. An earlier exploratory `HELLO` also arrived while a separate Scope sound test was running. It is excluded from the table. The 15 ms single-carrier experiment recovered both `HELLO` (4.68 s on air) and `Café ☕` (6.12 s) through the same speaker and microphone.

**Retest after the reliability fix.** With the other senders stopped and Scope idle, eight more single-frame sends went through separate sender and microphone processes. All eight produced exactly the submitted text. They included the four texts above, a multiline message, two repeated greetings and `Room 07 — ready?`. Launch-to-receipt took 2.79–2.83 s for `HELLO`, 3.04–3.05 s for `Café ☕`, and 11.81 s for the 105-byte sentence. Across the two isolated series, ten of twelve sends arrived and two timed out. The independent two-tone listener did not use Scope's updated calibration, so the later successes do not establish that the Scope fix improved this modem.

**Protected hardware run.** The speaker transmitted six of the eight scheduled frames. The microphone recorded the signal at 48 kHz. A fresh modem instance decoded that recording and returned parts **1, 3, 4, 1, 2, 4**. The packet reader from `dc42c99` combined the parts across passes, verified the whole-message CRC and UTF-8, returned the original 105-byte sentence once, and identified the last frame as a duplicate. A second physical run used the documented `protected-send` and `protected-listen` commands in separate processes. The listener captured the same six frames and passed the native exact-once verification again. As a negative control, removing the only received copy of part 2 from that capture produced zero messages. Both runs used one MacBook. These captures used the standalone research sender and receiver. The sound tab now includes a native implementation of the same protected format. [Mic-decoded frame capture](../sound/tests/data/fast-multipart.hex)

## Repeat the trial

From the repository root on macOS, build the pinned upstream library in a temporary directory. The pilot needs Python, NumPy and sounddevice. The seeded stress test also uses SciPy.

```sh
trial_dir=$(mktemp -d)
git clone -q https://github.com/ggerganov/ggwave.git "$trial_dir/ggwave"
git -C "$trial_dir/ggwave" checkout -q 060aec73dd7123ccac200442f75bdc7369795ffe
c++ -std=c++11 -O2 -shared -fPIC -I"$trial_dir/ggwave/include" \
  "$trial_dir/ggwave/src/ggwave.cpp" -o "$trial_dir/libggwave.dylib"
python3 -m venv "$trial_dir/venv"
"$trial_dir/venv/bin/python" -m pip install numpy scipy sounddevice
trial() { "$trial_dir/venv/bin/python" tools/sound_speed_trial.py "$trial_dir/libggwave.dylib" "$@"; }
trial stress
trial simulate 'Café ☕'
```

`trial loopback 'Café ☕'` opens the system speaker and microphone on one computer. For a real link, prepare the trial on both laptops. On B run `trial listen`, wait for **Ready**, then run `trial send 'Café ☕'` on A. Only B can print the verified text. The listener exits after a receipt or after its 30 s timeout and releases the microphone. Linux can build the same C++ source as a shared object and may need the system PortAudio library.

### Reproduce the protected comparison

The protected probe sends the fixed four-part test sentence with one different part muted on each pass. On the receiving laptop, use the same setup as above and run the first command. On the sending laptop, wait for **Ready** and run the second command. Each laptop uses its own local build of the trial library.

```sh
# Receiver, from the repository root. Ready and status stay visible on stderr.
trial protected-listen > "$trial_dir/received.hex"

# Sender, from the repository root on the other laptop.
trial protected-send
```

When the receiver's 60-second capture finishes, run the following on that laptop. The receiver stored the frames it actually heard. Scope's native packet reader checks them and the test passes only when it delivers the exact sentence once.

```sh
MALCOM_FAST_CAPTURE="$trial_dir/received.hex" cargo test --locked --release \
  --manifest-path sound/Cargo.toml --lib fast_multipart_microphone_capture_delivers_one_exact_message -- --nocapture
```

For the two-laptop field test, open Scope’s **22 kHz sound** tab and choose **Fast two-tone** on both laptops. Set the laptops at the intended separation and use the same devices, volume and orientation for both modes. Send the 105-byte sentence and distinct short messages in both directions, then repeat in **Classic** for comparison. Record exact receipts, misses, duplicates, and elapsed time through any retry. A reproducible difference between directions or repeated misses matters more to the choice of default than the one-Mac airtime gain.

## Fast two-tone receipt timing trials

The December 13 follow-up compares the integrated Fast two-tone sender to the 250 ms per-frame gap in the starting build. The measurement starts before the normal Send call opens the speaker. It ends when the microphone decoder reports the exact submitted text. The bench continues through the backup and counts extra deliveries, wrong text and misses. All live measurements in this section use one MacBook Pro's built-in devices at 48 kHz.

The accepted sender gives a one-part primary 40 ms of total quiet around the frame. For a multipart primary it removes at most 100 ms per frame and 400 ms per message. The backup begins on the old schedule, with the original data, wave samples and spacing. With backup on, the full playback time stays at 6.09 s for `HELLO` and 39.33 s for the 105-byte sentence. For a single frame, 105 ms of the removed silence precedes the signal and 105 ms follows it. With backup off, the first copy occupies 2.83 s and 19.27 s respectively.

### First exact receipt on the built-in microphone

The table gives the median of exact receipts during sends with no competing output observed. Core Audio process activity was sampled twice a second. The speaker was at 100% system output and the microphone at 50% input. All sends used backup and the same device placement. Sender startup and receiver processing are included. The text check compares the full submitted UTF-8 string, including surrounding spaces.

| Message | Baseline | Earlier primary | Time saved | Sends used, baseline / earlier primary |
|---|---:|---:|---:|---:|
| `HELLO` | 2.774 s | 2.641 s | 0.133 s (4.8%) | 2 / 4 |
| `Café ☕` with two spaces on each side | 3.542 s | 3.424 s | 0.118 s (3.3%) | 2 / 4 |
| 105-byte test sentence | 19.382 s | 19.040 s | 0.342 s (1.8%) | 1 / 3 |
| 80 coffee-cup characters, 240 bytes | 41.655 s | 41.249 s | 0.406 s (1.0%) | 1 / 1 |

Including exploratory sends, timeouts and sends with other output active, the baseline produced one exact history entry on **16/17 sends**, and the accepted timing on **13/13 sends**. The TSV also includes all nine sends using the rejected 40 ms setting on both passes. One of those sends produced an unexpected additional entry. The earlier probe did not log its contents. A “duplicate frame” in this file is a backup the receiver suppressed. The trials measure this Mac's behavior; the sample is small and some interleaved physical runs encountered competing playback. [Every timing and receipt count](measurements/fast-two-tone-receipts.tsv)

Two additional hardware checks exercised the normal Scope panel and late startup. The panel recorded one exact `Café 22` and suppressed the backup. A microphone opened after the first part of the 105-byte message kept three primary parts, verified the sentence at 24.8 s when its missing part arrived, and suppressed three remaining backups.

### Where shorter gaps started losing messages

The replay sweep compared primary and backup gaps of 250, 200, 150, 80, 40 and 0 ms, then tried shorter primaries with 250 ms backups. Each A/B used identical encoded frames, seed, gain and echo. It drove Scope's microphone decoder at 48 and 96 kHz with six texts, two alignment offsets, a fixed 240 ms interruption, late starts, and whole-part losses. Rendering each original backup again and comparing every sample also checked compatibility with existing Fast two-tone receivers.

The table counts baseline successes that became misses in the 160-case sweep. At 80 and 40 ms one further case took over a second longer despite eventually arriving.

| Primary gap | New misses with the same short gap on backup | New misses with backup on its original 250 ms schedule |
|---:|---:|---:|
| 250 ms | 0 | 0 |
| 200 ms | 4 | 0 |
| 150 ms | 8 | 0 |
| 80 ms | 20 | 8 |
| 40 ms | 32 | 8 |
| 0 ms | 32 | 8 |

Shortening both passes moved the backup ahead of a microphone that opened at the original start. At 40 ms this lost even short messages. Keeping the backup on time solved that failure, but a fixed interruption on the primary could still erase the start of the following frame. On the 240-byte message a 150 ms primary gap lost four of seven adjacent-part cases at each rate. A 200 ms gap on that message preserved all seven. The accepted schedule matched the baseline in all **160** main comparisons, including **136 exact deliveries** and **24 expected rejections** when the same part was missing from both copies. Both schedules also recovered all **56** adjacent-loss cases at fixed wall-clock positions across all multipart counts. Each delivered text matched exactly and appeared once.

To repeat the comparisons, run these from the repo root. The first two use generated microphone samples. The third uses the default physical microphone and speaker. The receipt probe continues through the backup to catch extra history entries. The measurement baseline used the modem from `9bd05c4`. Checkout `158e065` has that modem and the runnable receipt probe together.

```sh
cargo test --locked --release --manifest-path sound/Cargo.toml compare_guard_times -- --ignored --nocapture
cargo test --locked --release --manifest-path sound/Cargo.toml compare_fixed_erasures -- --ignored --nocapture
cargo run --locked --release --manifest-path sound/Cargo.toml --example receipt_time -- 'HELLO' '  Café ☕  '
```
