# Faster acoustic text on laptop speakers

Research bench, December 13, 2026. The comparison is for Scope's native 22 kHz UTF-8 sound tab. The browser's encrypted audible-tone demo uses different framing.

## What takes the time

Scope holds each mark or gap for 60 ms. A byte occupies 24 such intervals including its timing marker, for 1.44 s per byte. Two sync bytes, one length byte, four CRC bytes and the outer quiet intervals bring a single frame to `1.44 × (text bytes + 8)` seconds. The speaker's 48 kHz sample rate sets how finely the waveform is rendered. Raising that setting alone changes none of these durations. [Scope encoder](../sound/src/protocol.rs)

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

**Shorter pulses on the same carrier.** In a scratch copy of the sound crate, the experiment kept the 22,000 Hz carrier and existing packet reader. It changed the chip from 60 to 15 ms, the Hann window from 20 to 5 ms, fades from 8 to 2 ms, and reference offsets from ±200 to ±800 Hz. Calibration stayed at 1.2 s. The four protocol tests passed. The capture replay tested 12 varying messages (`Café ☕ 00` through `11`) with the existing 2.5 ms echo, seeded noise, and a single missing interval at a different payload position each time. Both pulse speeds used the same relative positions.

| Missing input | Current pulses, exact / 12 | Shorter pulses, exact / 12 |
|---|---:|---:|
| None | 12 | 12 |
| 60 ms | 10 | 9 |
| 120 ms | 10 | 0 |
| 240 ms | 9 | 0 |

Every other outcome was a missed message. A fixed-duration gap can erase four times as many chips at the faster setting. The backup option matters on a machine that drops microphone buffers.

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

Each row used the same five texts in rotation with deterministic offsets or fade locations. Noise standard deviation was 0.015 relative to full-scale PCM. These separate conditions measure specific failure modes. They do not give a room-level delivery probability. The pulse experiment drops callback samples and exercises Scope's capture recovery. The two-tone experiment mutes PCM, modeling a signal fade.

**Lossless compression.** Raw DEFLATE changed the five-byte greeting to seven bytes, the nine-byte Unicode greeting to eleven, and the 105-byte test sentence to 92. A highly repetitive 240-byte test string shrank to nine bytes. Compression helps predictable long text. If added, measure the compressed size plus format overhead before choosing it, and verify the checksum of the original bytes after decompression. The airtime measurements above used the original text. [DEFLATE specification](https://www.rfc-editor.org/rfc/rfc1951)

**Confirmed delivery.** A checksum lets a listener reject detected corruption. A lost frame can still leave the receiver silent, and a CRC has a residual chance of undetected error. For a sender-visible receipt, have the receiver acknowledge the message ID and whole-message checksum after reassembly. On timeout, retry with a limit and show “unconfirmed” when the limit is reached. For long sends, a bitmap of missing parts can save airtime over a second full pass. A lost acknowledgement must allow another acknowledgement without displaying the text twice. This adds a return path and turnaround time, which matters particularly for short sends. [IETF link retransmission guidance](https://www.rfc-editor.org/rfc/rfc3366)

## Hardware checkpoint

The native Scope build has already recovered text on the built-in MacBook speaker and microphone. The 15 ms pulse profile and shifted dual-tone modem have passed software checks. Their on-air comparison comes next, followed by a two-laptop test at the intended distance. [Verified Scope runs](STATUS.md)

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
