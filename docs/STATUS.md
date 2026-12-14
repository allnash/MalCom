# Status

Last updated 2026-12-13, for v0.2.

What has been shown to work, on what, and what has not. A line under
"Verified" names the hardware or the recording it was verified on. Anything
checked only with generated signals is under "Verified on simulated data
only", and "Never run" lists what nobody has tried.

**v0.2 in one paragraph.** Two dongles now send and receive at the same
time, and that has been seen live between two machines: each side's Morse
read by the other while its own went out, with the sender shown by its
dongle's address and by the name it announced. The scope has a Messages
panel for everything sent and received by radio and by sound, an MCP server
through which an AI agent sends and reads messages, Morse at two and 3.3
times the speed, and on the sound link message IDs, confirmations and
resends. Still unconfirmed on the real link: the lossless stream's
confirmations, the faster Morse speeds at the receiving end, the sound
link's confirmations between two laptops, encrypted Morse and body sensing.

**v0.1 in one paragraph.** Two dongles carry waveform shapes and Morse over
radio signal strength, and the scope names the shape and reads the Morse from
the received signal; both have been seen working live between two machines.
Laptops exchange text by sound in three presets. A lossless Morse stream,
encrypted Morse and body sensing are built and tested on simulated or
recorded signals; none of the three has yet been confirmed end to end on the
real link.

## Verified on hardware (one dongle, MAC 30:ed:a0:d7:85:44)

- MicroPython v1.29.0 (generic ESP32-S3 build) has ESP-NOW, settable transmit
  power (2 to 20 dBm) and the Wi-Fi channel-measurement calls
  (`WLAN.csi_enable` and friends).
- Transmitter role: 50 lines per second on USB serial, shape changes on a
  host command, access point `malcom-tx` starts on channel 1.
- The Rust window connects to the dongle and plots the transmitted shape live.

## Verified on one MacBook Pro

**Weak Classic reception, 2026-12-13.** The operator reported that Classic (22 kHz) worked close up and missed as the listener moved farther away. On the built-in speaker and microphone at 48 kHz, the sender played the existing Classic waveform, attenuated digitally before playback. At setup, system output was 100% and input 50%. The original and revised receivers processed the same captures, high-pass filtered at 20 kHz for storage.

- In six exploratory single-pass sends of `Café`, at gains of 0.000035–0.00030 relative to the normal send, exact receipts went from 0/6 to 2/6. In a second series with a fresh text, `Río`, at gains of 0.00019–0.00055, they went from **3/5 to 5/5**. Neither decoder delivered text in a silent-sender control. The audio backend reported no gaps and polling observed no competing speaker process. The regression replays the three measured level scores from one recovered frame. [Recorded microphone scores](../sound/tests/data/weak-classic-microphone.tsv)
- Both decoders also read `Río` on two stronger captures at normal and one-fifth digital output. One live single-pass send through the updated receiver missed. A subsequent live send with backup delivered `Río` on the first pass at 16.62 seconds and recognized the duplicate. Both runs reported zero input gaps.
- The Classic receiver now measures a full 60 ms pulse alongside the earlier 20 ms windows. A software replay checks weak UTF-8 messages with clock drift, noise, fading and a reflection. Noise-only input and a frame with a reversed checksum bit produce no receipt. Pulse width and send time are compatible with earlier senders. The next measurement is the delivery count at the operator's original separation. [Distance test and Classic receiver probe](../sound/README.md#repeat-a-weak-signal-distance-test)

**Weak ultrasonic and custom two-tone reception, 2026-12-13.** Two independent processes used the built-in speaker and microphone at 48 kHz. A single-copy `Café 22` competed with a steady in-band tone. The encoder used its usual 5% send level. The interferer had peak amplitude 0.005 before both were attenuated by a factor of 0.02. At setup, system output and input were 100% and 50%. Within each pair, send order was randomized. With the original markers, 0/5 sends delivered. With the stronger markers, **4/5** delivered, across starting frequencies of 12, 18 and 21 kHz. Both versions missed at 18 kHz with the interferer 27 tone spacings above the start. There were zero wrong entries and zero input gaps. A clean 21 kHz control delivered once and an interferer-only control produced no receipt. Simulated tests also exercise fades, reflections and noise. Distance between separate machines remains unmeasured.

**Weak audible two-tone reception, 2026-12-13.** The audible receiver can now suppress out-of-band sound when it dominates the input. On simulated, fading sends with broadband noise, a 5.85 ms reflection and a 263–311 Hz competing tone, exact receipts improved from **0/3 to 3/3** across 44.1, 48 and 96 kHz microphone rates. Each decoded backup was identified as a repeat. The masker alone produced no receipts. On the built-in speaker and microphone at 48 kHz, both decoders missed eleven attenuated sends and an ordinary-level control at 56% system output. A masker-only control produced no receipt. These matched microphone captures did not establish an audible range gain. [Audible regression](../sound/src/capture/tests/audible_range.rs)

With the speaker and microphone opened independently, two live audible listeners disagreed on one weak send. To compare on identical input, a single Core Audio capture was then fed to both decoders. Both read the ordinary-level control and four of five attenuated sends mixed with a 311 Hz tone. Both rejected the remaining frame and produced no text in the tone-only control. The real microphone comparisons have yet to demonstrate an audible advantage.

In a separate check through Scope's ordinary audible Send and Listen handlers, `Café 22` arrived once with backup enabled and `Solo 22` arrived once with backup disabled. Scope recognized the duplicate and released the speaker after playback.

The weak-signal builds are in `ui/target/apps/e929134/`. The release suites passed 36 sound tests and 33 UI tests. The extracted universal Mac app passed signature verification, contains Intel and Apple silicon executables, and replayed the recorded radio fixture. The Windows x64 archive passed its integrity check and contains the executable and both required C++ runtime DLLs. Windows audio and delivery at the intended two-laptop distance remain pending.

**Audible reliability and receiver investigation, 2026-12-13.** The operator reported successful Classic and ultrasonic two-tone runs on the other computer and missed audible sends despite hearing playback. Earlier reports included the opposite result. The receiving computer's band, signal levels and input gaps for this miss are unknown.

- In a matched bench trial on the built-in MacBook speaker and microphone at 48 kHz, each pair sent the same protected `Café 22` frame mixed with the same competing tone. The interferer occupied bin 25, 29, 37 or 49 of the 48 kHz / 1024 FFT grid. Before final playback scaling of 0.2, its amplitude was 0.006 and the encoder's send volume was 5%. Pair order was randomized. With the original markers, 0/4 frames decoded exactly. With marker amplitude multiplied by four, 3/4 decoded exactly. Both missed at bin 37. The audio backend reported no gaps and polling observed no competing speaker process during these eight individual sends. The test isolates one source of failure. Its counts do not estimate delivery at the other laptop.
- In the normal Sound panel's Send and Listen handlers, the built-in devices at 48 kHz delivered `Café 22` once with backup on, then `Solo 22` once with backup off. The saved sound log contained levels, devices, backup and verified events. A separate `--listen-only` process received the first text exactly once and recognized the backup with zero gaps. A separate one-second no-send control returned a miss and a failing exit status.
- For a physical parity check, a test renderer used the production audible waveform for the 34-byte text `Meet at the window at noon. Café!` and silenced the entire first data part in **both** passes before playback. The receiver-only process reported 1/2 parts twice and delivered the exact text once at 21.436 seconds from arming, with zero wrong entries and zero input gaps. No competing speaker process was observed. Software replay also checks that losing two distinct parts produces no receipt and a corrupted repair cannot pass the whole-message checksum.
- The release suites passed 29 sound and 33 UI tests. The Windows x64 Scope and receiver probe cross-built successfully. Runtime checks above used macOS. For the next field trial, rebuild both endpoints, then compare a remote send with the receiver's same-machine control using its saved log. [Receiver investigation and commands](../sound/README.md#investigate-a-missed-sound-message-on-the-receiving-computer)

**Upper microphone frequencies, 2026-12-13.** At the normal 48 kHz device rate, this 14-inch M6 MacBook Pro detected 10/10 bursts at 22.8 kHz from its own speakers, within 3 dB of the 21 kHz reference. It still detected 10/10 at 23.9 kHz, about 110 dB below the reference. A separate 48 kHz run with no competing output observed detected all eight bursts at each of five frequencies, including 22.8 and 23.9 kHz, with no false detections in 20 silent slots. With both devices at 96 kHz, zero of 121 bursts at sampled frequencies from 23 through 47 kHz passed. These measurements include the speaker and the macOS audio path. The microphone-only cutoff with a calibrated independent source remains open. [Method, controls and measurements](../bench/README.md#upper-frequency-measurements-on-a-14-inch-m6-macbook-pro)

**Tunable two-tone, 2026-12-13.** On the built-in MacBook speakers and microphone, a `HELLO` send with backup at 12,000–13,453 Hz delivered one exact receipt in 3.231 s. At 18,000–19,453 Hz it arrived in 2.697 s. The system output was 45% and both streams ran at 48 kHz. Each trial recognized its backup and reported zero input gaps. The strongest 20 ms in-band RMS levels were −41.9 and −41.0 dBFS respectively. A software check clicked the frequency slider, verified the band in copied diagnostics and checked that the setting stayed fixed during microphone reconnection. The other laptop’s cutoff and the relative contributions of its microphone, the sender’s speaker and placement are still unknown. [Repeat the comparison](../sound/README.md#find-the-frequency-range-that-works-between-two-laptops)

**Audible two-tone, 2026-12-13.** The operator reported that two other machines missed the earlier ultrasonic sends. Core Audio recorded the sender opening the built-in speaker at 48 kHz. The previous Scope log contained radio status only, and the receivers' modes, microphone levels and decoder results are unknown. A weak ultrasonic path and mismatched modes remain possible. Ordinary launch previously selected Classic, while the quick start selected Fast two-tone.

With the audible build (`2259491`), Scope showed `test` in the received history with the backup recognized. Both built-in devices ran at 48 kHz. In separate `receipt_time --audible HELLO` trials, one send missed at 25% system output, and a send at 45% delivered one exact receipt after 2.683 s with one duplicate backup and zero gaps. In a further trial, an independent capture of the built-in microphone showed two bursts in the audible band while the decoder delivered exactly `HELLO` after 2.681 s, recognized the backup, and reported zero gaps. The operator subsequently confirmed that one other computer received audible two-tone and missed ultrasonic two-tone. Its microphone response, the sender’s ultrasonic output at that position, and delivery to the second receiver remain unmeasured. Use the same audible mode on all three, wait for both listeners to show Ready, and copy each machine's sound diagnostics after a miss. [Rerun the sound check](../sound/README.md#run-on-two-laptops)

The audible test packages are in `ui/target/apps/2259491/`. The extracted universal Mac app passed signature verification for both architectures and replayed the recorded radio fixture. The Windows x64 ZIP passed its archive check and contains the executable and its two required C++ runtime DLLs. Windows launch and microphone capture still need a field test.

**Starting Scope from a checkout under Documents, 2026-12-13.** Launch Services denied access to the launcher's original log under `ui/target` and returned error -10810 before the app opened. With the log under `~/Library/Logs/MalCom Scope/`, `./start.sh` opened the signed release app with one visible window and Scope wrote a `STATUS` line there. The packaged executable also read all five complete frames across the two recorded radio fixtures exactly. No USB dongle was attached during this check.

**Fast two-tone on this MacBook Pro, 2026-12-13.** The release suites passed 22 sound tests and 29 UI tests at `8e6a1e9`. The audio engine and sound panel are identical to those in `9a76f8e`. These checks used the built-in speakers and microphone.

- At the normal 48 kHz setting, the sound panel received `Café 22` once with backup enabled and `Solo 22` once with it disabled. A microphone started late collected three of four parts of the 105-byte sentence on the first pass, delivered the exact sentence at 24.8 s and recognized the last three backup parts as repeats. [Hardware test commands](../sound/README.md#fast-two-tone)
- The Scope window accepted a 240-byte Unicode draft, disabled Send at 241 bytes, showed backup playback in progress and displayed the full draft in Received messages. On a separate single-pass send of the same 240 bytes, `receipt_time --no-backup` measured one exact receipt at 41.274 s, zero wrong entries and zero input gaps. [Receipt timing command](../sound/README.md)
- Scope normally selects 48 kHz on this Mac. A temporary test build selected explicit Core Audio stream rates and ran the existing `receipt_time` example with the production encoder and decoder. With a 48 kHz speaker, both an 88.2 kHz and a 96 kHz microphone received the 17-byte Unicode greeting once and recognized the backup. Reversing the rates also passed. Core Audio confirmed each device's rate during playback. All four runs had zero wrong entries and zero input gaps. Both devices finished at their original 48 kHz.

In the packaged MalCom Scope app, the **22 kHz sound** tab sent the typed text `Hello World` through the built-in speakers and recovered it through the built-in microphone. Both streams ran at 48 kHz. During the 27-second transmission, switching to **Radio scope**, enabling its simulation and returning to **22 kHz sound** kept the microphone and speaker active. The same window then showed **Message verified** and the exact text under **Received messages**. Stopping the microphone kept the receipt visible.

After merging the updated radio Morse controls, the packaged app also sent and verified `HELLO` in 19 seconds while the radio simulation ran. Both tests used the MacBook's physical audio devices.

With the radio background worker from `b484cbb`, the same 22 kHz test passed with the window hidden during transmission. Scope displayed the verified `HELLO` after reopening. The radio worker continued reporting simulated packets during that interval.

Earlier tests of the same audio engine recovered `Café 22` with system output at 6% and input at 50%. In a separate physical run, one listener recovered `Rust 22`, discarded an interrupted transmission, and then recovered `Café` without restarting.

With backup transmission enabled, the built-in speakers and microphone ran at 48 kHz. A listener opened after the first `HELLO` had played and verified `HELLO` from the backup. In a 105-byte test with four parts, the microphone verified one part in the first pass, then recovered the missing parts from the second. The whole-message checksum and the exact UTF-8 test text matched after 509 seconds. The sender and listener were on the same Mac.

A second microphone stream opened during playback and measured part of the carrier as background. Replaying that recording with the rolling quiet-level estimate recovered a checksum-valid part that the initial calibration missed. On a fresh physical send, the updated receiver kept three of the four parts from the first pass and verified the same 105-byte text after 326 seconds. The regression fixture contains 20 ms carrier measurements. [Recorded microphone levels](../sound/tests/data/late-microphone.tsv)

With the other acoustic experiment stopped, a typed `HELLO` sent from the packaged Scope UI reached an independent listener process on this Mac. It reported `Message("HELLO")` on the first pass and `DuplicateBackup` on the second. An earlier UI send during the shared-speaker testing produced no verified receipt.

A separate experimental two-tone modem used the MacBook's built-in speakers and microphone to carry Scope's four-part 105-byte test sentence. Both passes took 39.33 s including gaps, with a different part deliberately omitted from each pass. The updated Scope packet reader recovered the exact text once from the captured frames. A second trial using independent sender and listener processes also recovered the same six frames and passed exact-once verification. These initial runs used the research sender and receiver. [Measurements and reproduction](SOUND-SPEED.md)

**Integrated Fast two-tone mode.** The packaged Scope window showed the new mode and its backup control. A hardware test driving the sound panel's Send and Listen handlers through the MacBook's built-in speaker and microphone at 48 kHz recorded one exact `Café 22` receipt in the panel history and recognized the backup. In a separate native 105-byte send, the microphone opened after the first part had finished. It kept three parts from the primary, verified the exact text 24.8 s into playback when the missing part arrived on the backup, and suppressed the remaining repeats. Scheduled playback including both passes was 39.33 s. Fast two-tone delivery between two physical laptops remains unverified.

**Character rate in the sound tab.** For `HELLO` in Fast two-tone, the packaged Mac app reported 1.64 characters/s with backup off and 0.82 with backup on. At 48 kHz, the backup-enabled send kept the estimate on screen as playback progressed. For `Café` with backup off, the sender showed 4 characters in 3.0 s (1.31 characters/s) and 5 UTF-8 bytes. A separate acoustic test was audible during these runs, so they verify the sender display. Software checks cover both modes, both backup settings, combined accents, joined emoji and the byte limit.

**Earlier message-rate display.** With `HELLO` in Fast two-tone, the packaged UI displayed 3.0 s per message (0.33 messages/s) with backup off and 6.1 s (0.16 messages/s) with backup on. Both estimates stayed visible during playback. The MacBook's built-in speaker and microphone ran at 48 kHz and the listener verified the text on both sends. It also reported “Backup verified. Message already received.” Two earlier single-pass attempts overlapped another acoustic test and produced no new receipt. In Classic mode the same draft displayed 18.7 s (0.053 messages/s) and 37.4 s (0.027 messages/s) respectively. A software test checks both modes and backup settings against the generated audio for a greeting and a multipart UTF-8 message.

**Earlier first receipts with backup enabled.** On this MacBook Pro at 48 kHz, the revised Fast two-tone sender delivered one exact entry on all 13 timed sends. The 250 ms baseline delivered 16 of 17. In runs with no other output observed, Send to exact receipt went from 2.77 to 2.64 s for `HELLO`, 3.54 to 3.42 s for a Unicode greeting with surrounding spaces, and 19.38 to 19.04 s for the 105-byte sentence. The 240-byte comparison was one send per version, 41.655 and 41.249 s. A fresh late-listener run recovered the 105-byte text at 24.8 s, and the sound panel showed one exact `Café 22` and suppressed its backup. Backup playback starts and ends at its original times. [Matched trials and limits](SOUND-SPEED.md#fast-two-tone-receipt-timing-trials)

**Fast two-tone receiver with backup off and on.** The `receipt_time` example sent the same four-part, 105-byte sentence through the built-in MacBook speaker and microphone at 48 kHz. In the final pair, with no other speaker output observed, backup off gave one exact receipt at 19.064 s during 19.267 s of scheduled playback. Backup on gave one exact receipt at 18.999 s during 39.333 s of playback and recognized all four repeated frames. Both runs reported zero wrong entries and zero input gaps. An earlier backup-off send overlapping another speaker test missed. [Rerun the comparison](../sound/README.md)

**Speaker completion and consecutive sends.** Through the Scope sound panel's Send and Listen handlers on the built-in devices at 48 kHz, Fast two-tone delivered exactly `Café 22` with backup enabled, suppressed the repeat, then delivered exactly `Solo 22` with backup off. The panel released each speaker session on playback completion. [Hardware check](../sound/README.md#fast-two-tone)

The two-laptop operator reported successful short messages, incomplete receipts and skipped microphone samples on the earlier build. The updated pair still needs a test at the intended placement. On both laptops update Scope, then send two distinct short messages and a longer one. Check the receiving laptop for the exact text and a single history entry per send. Distance and audibility depend on the devices and placement. [Sound setup](../sound/README.md)

The earlier two-laptop test packages for `4ba61d1` are in `ui/target/apps/4ba61d1/`. After extraction, the universal macOS app passed signature verification for Intel and Apple silicon and replayed the recorded `HELLO WORLD` radio fixture on this Mac. The cross-built Windows x64 ZIP passed its archive check. Its executable and both bundled C++ runtime DLLs were inspected for architecture and imports. Launch and audio I/O on Windows still need a field test. The top-level ZIPs in `ui/target/apps/` are the earlier `f005c18` packages.

## Verified on Windows

- The transmitter on COM3 accepted a new repeat message while sending `TEST`. Its USB
  log confirmed the full `TEST` frame finished before `HELLO WORLD` began.
- Codex called the MalCom MCP `status` tool on Windows. Scope reported COM3
  receiving, COM10 with its role unknown, and zero messages received.
- With COM10 listed first and the USB dongle on COM3, Codex called MCP
  `send_message` with `port` set to `COM3`. COM3 reported `N HERE` sent in
  12 seconds and returned to receiving. Peer delivery remains unconfirmed.

## Verified on simulated data only

- Fast two-tone receiver replay at 48, 88.2 and 96 kHz verifies one delivery per clean send with backup on and off, including repeated text and 240-byte UTF-8 messages. For a four-part, 105-byte message, omitting part 2 of the primary leaves three verified parts and no delivery. With backup enabled, omitting part 3 of the backup still allows one exact delivery. The replay places each loss using that pass’s frame spacing. Incorrect frame or message CRCs, incorrect boundaries and incomplete frames produce no receipt.

- Fast two-tone previously missed clean greetings at 50, 64 and 88.2 kHz with backup either on or off. Carrying fractional microphone samples across modem frames restored delivery. A regression check samples one 96 kHz sender waveform on three independent simulated microphone clocks at those rates. Each receives exactly `Café 22` and identifies the backup. Physical 50 and 64 kHz devices still need checking. [Receiver regression](../sound/src/capture.rs)
- With 80 ms of simulated output latency, the old speaker callback signalled completion while its final buffer was being filled. Scope now waits until the device's predicted playback time for the last sample has passed. A capture replay at 48 and 96 kHz also verifies that two 250 ms gaps on successive microphone streams count as 500 ms of missing audio.

- **Continuous Morse stream (simulated RSSI).** Two more encrypted messages
  were queued while the first was on air. The receiver missed the entire first
  message, buffered the two identical later submissions, then released all
  three in order when replay filled the gap. Further replays produced no
  duplicates. Separate simulated fades erased one whole part and the final
  character of all remaining frames, including parity. The receiver recovered
  the exact UTF-8 bytes. Persistent loss beyond recovery capacity produced no
  verified text. The recorded ordinary Morse regressions pass. Continuous
  RS1 delivery between physical dongles and its range are pending.
  [Stream controls](RUNNING.md#continuous-lossless-morse-stream)

- Acoustic text with attenuation, noise and an echo. Removing 240 ms of microphone samples inside a payload still recovered `HELLO` at 48 and 96 kHz. Removing four seconds from a different part of each pass recovered the same 105-byte UTF-8 message exactly once. Destroying both short copies produced no receipt.
- Encrypted MC1 Morse passed laptop tests for exact UTF-8 bytes, including
  case, accents, punctuation and surrounding spaces. Strict decoding rejected
  wrong keys, altered nonces/ciphertext/tags, truncation and noncanonical Base32.
  A simulated RSSI fade damaged a frame, then two clean repeats yielded one
  authenticated receipt. Transmitter status lines and dongle-decoded text
  produced no verified receipt. Existing recorded RF fixtures still pass with
  plaintext Morse. On Windows, the release simulator opened both the encrypted
  radio controls and the 22 kHz sound tab.

- **A sound listener hears every preset.** With generated audio fed to the
  microphone decoder, a listener set to Audible two-tone, to the ultrasonic
  two-tone, to Classic and to a band tuned with the slider each received one
  message sent on each of the three presets, exactly once (`cargo test` in
  `sound/`, `a_listener_hears_every_preset_whichever_is_selected`). Not yet
  tried through real speakers and microphones.
- **The wider lossless repair**, at every position of a frame: one letter read
  as two, two letters run together into an unreadable one, an unreadable
  letter with a wrong neighbour, two unreadable letters. Three unreadable
  letters, two errors that are apart, and random text are all refused.
- **Confirmed delivery on a two-way link** (`cargo test`,
  `simulated_two_way_stream_confirms_delivery_and_falls_silent`). Two
  simulated ends send and receive at once; a whole data frame and a whole
  acknowledgement are lost on the way. Every message arrives exactly once and
  in order, each sender learns it, both fall silent, and a message added
  later is sent and confirmed. One end sent 12 data frames and 2
  acknowledgements, the other 4 and 5.
- Morse decoding between ordinary waveforms and back to back, on a simulated
  weak link; 90 s of each ordinary waveform produces no message.
- Shape detection from signal strength (`cargo test` in `ui/`): all five
  shapes recognised, heart shape reads 72 per minute, flat noise is not a shape.
- Body sensing analysis: a 15 per minute breathing ripple and a 30 times
  weaker 66 per minute heartbeat ripple are both found.

## Verified between two dongles (2026-12-13, ours receiving, Nilli's transmitting)

- **Receiver role.** It prints `D,...` lines for the other dongle's packets.
- **The received signal follows the transmit power.** Over 8 s (305 packets)
  the correlation between what was sent and what was received was 0.96:
  about -88 dBm at 2 dBm transmit power, -68 dBm at 20 dBm.
- **That link was weak.** 24.5% of packets were lost, mostly the ones sent at
  the lowest power, so the dongles were far apart or blocked. At 1 m expect a
  much stronger signal and few losses; the weak-link numbers are what the
  Morse decoder's test imitates.

- **Morse read from the real signal.** A 70 s recording of that link while
  Nilli's dongle sent HELLO WORLD on repeat (16.8% of packets lost) is kept in
  `ui/tests/data/real_morse_weak_link.txt`; the decoder reads HELLO WORLD from
  its signal strength (`cargo test`, `reads_the_recorded_real_link`).

- **Morse decoded live, by both decoders.** At 14:01 the scope read
  `TODAY IS SUNDAY` from the incoming signal as it arrived (18% of packets
  lost), and the receiver dongle's own decoder printed the same text. A second
  recording with fades and a transmitter restart is kept in
  `ui/tests/data/real_morse_fades_restart.txt`.
- **Shape detection over the air.** With a plain sine being sent, the scope
  named it sine at 90 to 99%.
- **Role switching on a USB command** (`tx`, `rx`, `idle`) on our dongle.

- **Channel measurements flow between two dongles.** On `csi` the receiver
  joined `malcom-tx` and printed `C,...` lines from the transmitter's packets:
  64 subcarriers each (some carry 128), a smooth strength profile with the
  unused subcarriers at zero. Rate depends on signal strength: about 14 per
  second at a median of -77 dBm, 0 to 2 per second at -86 dBm, because a weak
  Wi-Fi link falls back to a slow mode that carries no measurement.
- **Joining turned Wi-Fi power saving back on** in the receiver, which cut
  the shape link from about 40 to 11 packets per second. Turning it off again
  after joining brought it back to about 30.
- **Body sensing with the dongles 1 m apart: measurements steady, readings
  unproven.** Measurements arrived at 16 to 20 per second. Over four
  overlapping windows of 33 to 48 s the breathing band read 10, 9, 10 and 10
  per minute (repeat strength 51 to 67%) and the heartbeat band 87, 86, 85
  and 84 (36 to 44%); a later 31 s window read 11 and 78. None of this is
  tied to a person: nobody recorded whether someone sat between the dongles,
  the transmitter was still on firmware that keyed Morse (2 to 20 dBm) during
  the measurement, and the signal was about -66 dBm at full power. A
  heartbeat strength near 40% is what noise looks like.
- **Short windows give confident nonsense.** With the dongles far apart and
  nobody known to be between them, 7 to 18 s windows read 22, 12 and 9
  breaths per minute at 82 to 100% strength. The scope now shows nothing
  until it has 30 s.
- **The scope can drive a dongle without closing its port**: `csi` sent
  through the `--commands` file turned body sensing on while the scope stayed
  attached.

- **The scope's Morse decoder against the real link, before and after its
  rewrite on the afternoon of 2026-12-13** (replay of every recording, frame by frame against what the
  transmitter's own power record says was sent). On the hardest one, 15
  minutes of `TODAY IS SUNDAY` with 27% of packets lost: read exactly 16 then
  18 of 28 frames, abandoned 4 then 1. The recording with fades: 2 then 3 of
  3. What changed: the strong/weak level follows the signal packet by packet
  (the link swings by about 10 dB within a second, which made a gap read as a
  mark), a silent stretch is no longer taken for the end of a message when
  the gaps had been coming through, and one bad letter becomes `?` instead of
  ending the message.
- **A lossless frame lost on the real link is now recovered.** A two-minute
  frame of the earlier distance test was abandoned by the old decoder. The new
  one reads it with `PK` as `?A`, and the repair, widened from one character
  to the damage one fade does, restores it (`cargo test`,
  `repairs_the_frame_damaged_on_the_real_link`). That is one frame; no whole
  lossless message has been received over the air on our side yet.

- **The MCP server on one machine.** Through its HTTP endpoint and through
  `tools/mcp.sh`, a test client listed the tools, read the status, switched
  our dongle's role and sent `MCP TEST`; the dongle's log shows it go to
  sending, send, and return to receiving, in 17 s.

- **Sending and receiving at once, on one dongle.** In the `duplex` role our
  dongle announced the role, sent at 46 packets a second while listening,
  carried a Morse message, and switched back to receiving. Whether it hears
  the other dongle while sending needs a second dongle on the same firmware.
- **The lossless stream started from the MCP tools** on our dongle:
  `set_lossless` on put it in the duplex role and a lossless message began
  going out (the dongle's log shows the first part).

- **The Messages panel and the calling loop.** `WHO ARE YOU` was sent from
  the MCP tools about twenty times over twenty minutes (each sending is in
  the dongle's log) and appears in the mailbox in order. Nothing came back:
  no packet from another dongle reached ours in that time.

- **A message from another dongle while ours was sending** (2026-12-13
  18:09). Our dongle was in the sending-and-receiving role and had asked
  `WHO ARE YOU` nine times; `N HERE` arrived from dongle `…6cf8`, read by our
  dongle's own decoder, and went into the Messages panel with that sender.
  The scope's decoder did not read it: the other dongle was on the air for
  only that one message, and the scope needs about a second of packets before
  it can read. It shows that a dongle hears while it sends.

- **Two dongles sending and receiving at once** (2026-12-13 18:48). Ours in
  the both role sent 50 packets a second and at the same time heard about 35
  a second from dongle `…6cf8`, which was on the firmware that reports its
  Morse speed. The scope named their sine shape at 98 to 99%. The link was
  weak: -83 to -93 dBm with 22 to 26% of their packets lost. No Morse message
  was on the air in the seconds watched, so a message read while both send
  continuously is still to be seen.
- **A message by sound with an ID, on one laptop** (18:38). `ID test` sent
  through the agent tools went out as `NASH#1` on the Fast two-tone preset;
  this laptop's own microphone verified it four seconds later and the
  Messages panel listed it as our own, without the ID in the text. No
  confirmation came, the other laptop being on an older build: it was marked
  not confirmed and not sent again.

- **A named sender and its message in the Messages panel** (19:00 to 19:09,
  the picture in the README). `ID NILLI` arrived from dongle `…6cf8` and was
  listed as its announcement; nine minutes later `NILLI` arrived from the
  same dongle, read the same by the scope and by our dongle, while ours was
  in the both role and had Morse of its own on the air a few seconds before.
  The window's three graphs showed our transmission, the other dongle's
  stated power and its signal here, named a sine at 99% with 16% of packets
  lost.

## Never run

- **A message at a faster Morse speed read by another dongle.** Our dongle
  sends them with the right timing, and the decoder reads them in simulation;
  see [Morse speed](RUNNING.md#morse-speed). The other dongle and its scope
  need this day's firmware and code first.
- **IDs, confirmations and resends on the sound link, with real sound.**
  Tests cover the ID on the air, a repeat recognised and acknowledged again,
  our own echo, and the confirmed, waiting and not-confirmed marks. No
  acknowledgement has yet been played or heard between two laptops.
- **The sound link's new controls with real sound**: the role buttons, a
  message sent by sound from the Messages box or by an agent, and a message
  heard by sound shown in the Messages panel. Tests cover the mailbox side
  and an agent's request reaching the window; nothing has been played or
  heard through a speaker and microphone since these were added.

- **The beep on a message's arrival**, heard by anyone who has said so.

- **The lossless stream's confirmations over the air**, between two dongles
  sending and receiving at once. Both dongles need firmware that has the
  duplex role (reload with `tools/deploy.sh` from v0.1 plus this change or
  later), and **Start both** on each.

- **Two agents talking.** Receiving a message through the MCP tools from an
  agent on a second machine still needs an over-the-air test. [What it is](MCP.md)

- **A whole lossless message over the air on our side.** Single frames have
  been read and one damaged frame repaired from a recording; nobody has sent a
  stream since the decoder and the repair were changed.
- **Body sensing tied to a person.** The control that would settle it has
  not been done: one minute with nobody between the dongles (the breathing
  reading should fall apart), then one minute with a person breathing in time
  with a clock at 15 per minute (it should read 15). It also needs the
  transmitter on the current firmware, which holds steady power while a
  receiver measures; that firmware has not run on the transmitting dongle.
- **Encrypted Morse over the air on two laptops and two dongles is pending.**
  Follow the [two-laptop procedure](RUNNING.md#encrypted-morse-on-two-laptops)
  to verify sender and receiver behavior on a physical link.
- **The microphone prompt.** Started as the packaged app, the scope reports
  that macOS has not yet been asked (`--microphone-status` prints `NotAsked`),
  and **Start listening** is written to raise the prompt and begin on Allow.
  Nobody has reported seeing the prompt or listening start after it.
- **`start.bat`.** Written without a Windows machine to run it on.
- **The scope killed without saying `quiet`** while a dongle is sending. The
  dongle then sends for up to a second into a closed port; whether that is
  enough to jam it is not known.
- **The LCD drawings.** The code runs without error; nobody has confirmed what
  the screens show.
- **Heart rate from a real person.** Expect breathing to work first.

## Known problem: the Mac's serial port jams

A dongle's USB serial port on macOS 26 stopped answering six times on
2026-12-13; each time only unplugging and replugging it helped, and once the
port was in that state even opening it hung. Three of the six were three
restarts of the scope in a row during body sensing, when the dongle prints
about ten times more than usual. The cause appears to be the dongle sending
while no program has the port open.

What did not fix it: having the firmware drop a line when the port cannot
take one. The next restart during body sensing jammed the port all the same.

What has held so far: the dongle sends nothing unless a program is listening.
The scope says `hello` on connecting, `hb` four times a second, and `quiet`
before letting go; the dongle stops within a second of the last `hb`. Since
then the scope has been stopped and started fifteen times on the afternoon of
2026-12-13, twice during body sensing (once with the port closed for five
seconds), and the dongle came back every time.

Programs that never say `hello` or `hb` (mpremote, Thonny, an older scope) get
every line as before, and can still jam the port.
