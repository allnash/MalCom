# Bluetooth transfer and acoustic bench notes

The [radio paper guide](../papers/README.md) connects the ESP32-S3 bench to Wi-Fi respiration sensing and Bluetooth privacy. It includes a measurement of how encrypted acoustic message duration varies with byte length.

## Current workflow

### Send HELLO at 22 kHz to a second laptop

1. Open [the sender on this Mac](http://127.0.0.1:8000/listener.html). Under **22 kHz HELLO**, click **Save page for the receiving laptop** and copy the downloaded HTML file to that laptop. The receiver runs from this single file.
2. Place the laptops close together. Select this Mac's built-in speakers and the receiving laptop's built-in microphone. On the receiver, open the copied page in Chrome, click **Listen at 22 kHz**, and allow the microphone. Keep both pages visible. If the browser restricts microphone access from a file, run `python3 -m http.server 8000 --bind 127.0.0.1` in the file's folder on the receiving laptop and open [its local page](http://127.0.0.1:8000/listener.html) there.
3. When the receiver says **Ready**, click **Send HELLO at 22 kHz** on this Mac. The transmission takes about nine seconds. Read **Received on this laptop** on the receiver. **Stop** cancels a run. If listening times out, check the selected devices, move the laptops closer and arm the receiver again. Each audio path needs to pass 22 kHz, even when both devices report a 48 kHz sample rate.

The earlier [native microphone test](#send-and-receive-hello) found a weak carrier. The app uses the same 160 ms Morse timing and estimates its detection threshold from one second of local background and the neighboring 21.8 and 22.2 kHz bands. On December 13, 2026, a Chrome sender played at this Mac's existing 6% output volume. In a separate Chrome instance, the downloaded page decoded **H → HE → HEL → HELL → HELLO** through the built-in microphone at 50% input and released the microphone. The sender requested no microphone access. Browser tests also recovered a weak HELLO and the reversed word OLLEH from simulated input. A silent input timed out with no letters, and Stop released the microphone for another run. The next physical check is to repeat steps 1–3 with the other laptop and record the distance and the letters it displays.

### Send HELLO to the ESP32 and read it in Thonny

The app sends the five ASCII bytes `HELLO` to a writable Bluetooth Low Energy characteristic. The ESP32 prints a line only when its receiver reads those five bytes. Thonny displays the line over USB.

1. Connect the ESP32-S3 by USB. In Thonny, select **MicroPython (ESP32)** and the board's current serial port. Open [esp32_hello.py](esp32_hello.py) from this computer and press **Run**. The shell should say **Ready. Select Thonny-HELLO in the app.**
2. Open [the local sender](http://127.0.0.1:8000/listener.html), click **Send HELLO to ESP32**, and select **Thonny-HELLO** in the browser's Bluetooth device picker. If the browser doesn't offer a picker, open the same URL in Chrome. If the local server has stopped, run `python3 -m http.server 8000 --bind 127.0.0.1 --directory bench` from the repository root.
3. Check for a new line containing **HELLO** in Thonny. The app reports the Bluetooth write acknowledgement; the line in the shell confirms that the board's program handled it. Ctrl+C in the shell stops the receiver and its advertising.

The receiver runs from a local editor tab and uses MicroPython's built-in Bluetooth module. On December 13, Chrome for Testing 151 on this Mac sent `48 45 4C 4C 4F` with a write requiring a response to a simulated ESP32 service. Cancelling the picker produced no write, and a rejected write left the button ready to retry. Separately, a simulated board-side write produced the expected shell line. The physical ESP32 was disconnected; confirming the line in Thonny after reconnecting the board is the remaining test. [MicroPython Bluetooth API](https://docs.micropython.org/en/v1.29.0/library/bluetooth.html) · [Web Bluetooth device selection and writes](https://developer.chrome.com/docs/capabilities/bluetooth)

### Transfer a file between computers

Use [Bluetooth File Exchange](https://support.apple.com/guide/mac-help/mchle7fa9e15/mac) for the first radio transfer. Bluetooth is enabled on the sending Mac. [HELLO.txt](HELLO.txt) contains the five bytes `HELLO`. The file-transfer instructions are under **Send a file to another computer** on the bench page.

When the second computer is available, pair the devices. A receiving Mac can enable Bluetooth Sharing and select **Ask What to Do** for incoming items. A Windows receiver should open Bluetooth file transfer and select **Receive files** before the sender starts. On this Mac, choose the prepared file in Bluetooth File Exchange, select the intended receiver, and send it. Confirm that the receiver opens the file and reads `HELLO`. Receipt on a second device is pending. [Apple receiving settings](https://support.apple.com/guide/mac-help/mchlp1673/mac) · [Microsoft receiving instructions](https://support.microsoft.com/en-us/windows/hardware/bluetooth/send-and-receive-files-over-bluetooth-in-windows)

## What we know

On December 13, 2026, the Mac exposed one Espressif USB serial device. Thonny identified the board as a generic ESP32-S3 running MicroPython 1.29.0. Core Audio reported a built-in microphone and speakers, both operating at 48 kHz. The board's exact carrier model and any attached acoustic components still need a physical check.

The ESP32-S3 can generate a square wave with hardware PWM. An electrical signal needs a transducer to become sound. For shaped audio waveforms, the S3 supports I²S for an external audio converter. [Espressif peripheral table](https://docs.espressif.com/projects/arduino-esp32/en/latest/libraries.html)

## Send an encrypted message between laptops

1. Open [the bench](listener.html) on both laptops. **Save receiver page for computer B** downloads a standalone copy you can transfer. If the browser restricts a local file, run `python3 -m http.server 8000 --bind 127.0.0.1` in its folder on that laptop and open [the local bench](http://127.0.0.1:8000/listener.html).
2. Set the laptops on the same desk with speakers and microphone selected. Agree on a private passphrase, such as several randomly chosen words, and enter it exactly the same way on both.
3. On B, click **Listen for tones**, allow microphone access and wait for **Ready**. On A, type a message and click **Send encrypted tones** within 60 seconds. Keep both pages visible until playback ends. The byte count and estimated duration appear under the message.
4. Read **Decrypted message** on B. A short or damaged recording can fail, as can a mismatched passphrase. Check the passphrase and speaker volume, move the laptops closer, and arm B again before resending. Either laptop can send a reply by reversing roles.

The sender supports 1–240 bytes of UTF-8 text, including newlines and emoji. It generates a fresh 16-byte salt and 12-byte IV for each send. Web Crypto derives a 256-bit key from the passphrase with PBKDF2-SHA-256 (600,000 iterations) and encrypts with AES-GCM (128-bit tag). The version and length are authenticated. An audible 800 or 1200 Hz tone carries each 30 ms bit. A sync word identifies the packet and start/stop bits recover timing on every byte. The receiver shows plaintext only after authentication. A recording can be replayed. [Web Crypto key derivation](https://developer.mozilla.org/en-US/docs/Web/API/SubtleCrypto/deriveKey) · [AES-GCM parameters](https://developer.mozilla.org/en-US/docs/Web/API/AesGcmParams)

A separate Chromium receiver opened the exported file and recovered `Meet at 7 — café ☕` through a simulated microphone from the sender's audio. A wrong passphrase, a changed ciphertext tone and truncated audio each produced no plaintext. Stop and all three failure paths released the microphone. A software trial at 44.1 kHz recovered a full 240-byte message with added echo, noise and clock skew. In an early same-Mac live trial the receiver recognized the packet start and reported an interruption. Later checks found the speaker output muted. A complete live encrypted receipt on one Mac or between two physical laptops remains unverified. For the next check, send a short message across the desk with the sender audibly playing and record the exact text displayed on B.

## Local model feasibility, December 13, 2026

The installed `llama-server` (build 12359) on the 32 GB M6 Mac served a byte-identical copy of the bench page with `--path bench` and answered a tool-call request on the same loopback port. Only the sending laptop needs the model. Bluetooth File Exchange on this Mac declares a scriptable `send` command with file and device arguments. A handler using those terms compiled and decompiled successfully. Transfer to a paired computer still needs a physical check. [Apple's Bluetooth File Exchange guide](https://support.apple.com/en-mo/guide/mac-help/mchle7fa9e15/mac)

Two offline CPU trials used Liquid AI's Q4_K_M weights, temperature zero, one `send_message(text)` tool and automatic tool selection. Each model saw the same eight prompts with a fresh conversation per prompt. Four requested a send, including punctuation and Unicode. Four asked for a draft, cancelled a send, asked how to send, or omitted the message. The test recorded calls in memory.

| Model | Weight file | Exact messages on four send requests | Unwanted calls on four other prompts |
| --- | ---: | ---: | ---: |
| [LFM2.5-350M](https://huggingface.co/LiquidAI/LFM2.5-350M-GGUF/tree/657e078c94084481950a2d555a941481f715536b) | 229 MB | 3/4 | 3/4 |
| [LFM2.5-1.2B-Instruct](https://huggingface.co/LiquidAI/LFM2.5-1.2B-Instruct-GGUF/tree/8ed288026e23958ad9dfa92d53ed773a8eee7125) | 731 MB | 1/4 | 2/4 |

The 350M model returned `HELLO` in 0.30 seconds after loading. It also requested transmission for “Do not send ‘Bench ready’.” A separate trial constrained its answer to a send/skip JSON object. It copied all four requested messages exactly, but chose send for “How do I send ‘HELLO’?” and invented a greeting for “Send a message.” These are examples from one prompt setup. [Liquid AI tool-use guide](https://docs.liquid.ai/lfm/key-concepts/tool-use)

The page's encryption, audio encoder, tone detector, byte reader and decryption recovered the actual 350M tool arguments `HELLO` and `Café ☕ 09-B` from clean in-memory samples. Their audio lengths were 18.18 and 21.15 seconds. The model never saw the test passphrase.

For the radio pilot, first verify [HELLO.txt](HELLO.txt) arrives intact through Bluetooth File Exchange. Then try one model tool, `send_hello()`, on the Mac. The operator selects the recipient and enables one send. A valid call hands the prepared five-byte file to Bluetooth File Exchange once. The local application owns the file and destination. The experiment is useful for learning tool calling. For a fixed greeting alone, the existing file transfer already does the job.

For arbitrary text, let the model propose the wording in an editable field and let **Send** transmit the visible message. The current [ESP32 BLE receiver](esp32_hello.py) recognizes exactly `HELLO` written to its characteristic. That board would use a BLE write from the sender and needs no model. The laptop file-transfer and ESP32 BLE paths require separate receipt checks.

## Send and receive HELLO

Open [the acoustic bench](listener.html). **Test HELLO on this Mac** arms the microphone and sends the five letters through the speakers as audible 800 Hz Morse. The receiver measures sound and silence durations and displays letters as it decodes them. **Stop** ends the test.

On December 13, 2026, the in-app browser on this Mac showed **HELLO** after a live speaker-to-microphone test. Independent browser checks supplied **HELLO** and **OLLEH** as microphone fixtures and received each word in its original order. A silent microphone produced no letters even while the local sender played.

**22 kHz microphone decode, December 13, 2026.** Playing [HELLO-22kHz.wav](HELLO-22kHz.wav) once on the built-in speakers at 6% volume produced 16 pulses on the MacBook's built-in microphone at 50% input. A separate native receiver measured the 22 kHz band in 20 ms windows at 48 kHz. It compared the carrier with the pre-playback background and the 21.8 and 22.2 kHz bands, then decoded the pulse lengths and gaps using the bench's 160 ms Morse unit. The measured dots lasted 160–200 ms and the dashes 480–500 ms. The receiver recovered `.... . .-.. .-.. ---` → **HELLO** using only microphone measurements. The same decoder found zero pulses in an equal-length microphone run with playback off. The browser's **Receive message** button uses 800 Hz. A second-device ultrasound decode remains untested.

A later same-Mac frequency check played the fixed HELLO timing once at 19 kHz while **Receive message** was ready. Playback completed. **Received text** stayed at `—` and the 30-second receive window expired. With the same timing supplied through simulated microphone inputs, the listener decoded **HELLO** at 800 Hz in 10 seconds and timed out at 19 kHz. The message listener measures the 800 Hz band. At the time, the separate tone-only calibration detected 19 kHz through the microphone.

For the first physical two-computer test:

1. On this Mac, use **Save receiver page for computer B** and copy the downloaded HTML file to the second computer. It includes the complete sender and receiver.
2. Place the computers on the same desk. Open the file on B, click **Receive message**, allow microphone access, and wait for **Ready**. Keep B's tab visible. If local file microphone access is restricted, use the localhost instructions below on B.
3. Within 20 seconds of **Ready**, click **Send HELLO** on A. Use A's speakers and B's microphone. Watch **Received text** on B and record the actual letters displayed.

The second laptop was unavailable during the first test. The first physical A-to-B receipt is pending.

### Can these tones carry encrypted data?

On December 13, 2026, a software check encrypted `HELLO` with AES-GCM using a one-time test key. It encoded the 12-byte nonce, five ciphertext bytes and 16-byte authentication tag as two audible sine tones (800 Hz for 0, 1200 Hz for 1). At 48 kHz and 20 ms per bit, the 33 bytes occupied 5.28 seconds. A decoder given clean samples and the bit boundaries recovered all 33 bytes. Decryption returned `HELLO`, and changing one ciphertext bit caused authentication to fail. This early check established the two carrier frequencies used by the encrypted bench above. [AES-GCM parameters](https://developer.mozilla.org/en-US/docs/Web/API/AesGcmParams)

The linked Arduino generator is a poor fit for this bench. At the 800 Hz setting and zero phase, its sample formula traverses only 0.018 of a sine cycle per 100-sample block and then restarts. Its I²S data and word-clock pins (GPIO22 and GPIO25) are also absent on the ESP32-S3. Use the pending laptop-to-laptop Morse test to check the physical path before investing in a board port. [Generator source](https://github.com/lily-osp/esp32-waveform-generator/blob/658877a64de3375fb61a9bf12bf1d9d87fc442ff/ESP32_Waveform_Generator.ino#L168-L217) · [ESP32-S3 pin table](https://docs.espressif.com/projects/esp-idf/en/stable/esp32s3/api-reference/peripherals/gpio.html)

## Tone-only calibration

Published work demonstrated near-ultrasonic signals on consumer phones in the 18.5–20 kHz band. Speaker and microphone response on the two intended computers is the open question. Some listeners can hear tones in this band. [Getreuer et al., Ultrasonic Communication Using Consumer Hardware](https://getreuer.info/papers/getreuer2018ultrasonic/index.html)

[speaker-check.wav](speaker-check.wav) is a three-second mono PCM clip sampled at 48 kHz. Both tones peak at −26 dBFS and fade in and out. The file's format, frequencies and silence intervals were verified from the saved samples.

| Time from start | Signal |
| --- | --- |
| 0.50–1.00 s | 1 kHz audible reference |
| 2.00–2.50 s | 22 kHz ultrasound |
| Remaining time | Silence |

**22 kHz result, December 13, 2026.** The built-in speakers and microphone were both running at 48 kHz. Two same-Mac browser runs detected the upper tone but missed the 1 kHz reference, including a repeat with an extra second of microphone lead-in. An independent native microphone measurement used one playback of the saved WAV at the existing 6% output and 50% input settings. It measured a 22 kHz response during the pulse, 22.4 dB above its pre-tone baseline and 27.7 dB above neighboring frequencies. The 1 kHz reference was weaker than neighboring sound. The ultrasound was detectable on this Mac; the complete physical calibration sequence remained unconfirmed.

[22kHz.wav](22kHz.wav) isolates the same half-second pulse, with two seconds of silence before it and half a second after it. On December 13, one playback through the built-in speakers at 6% output produced a weak, timed response on the built-in microphone at 50% input. The median 22 kHz level during the measurement window rose 16.9 dB above its pre-playback baseline and was 30.4 dB above the stronger of the 21.8 and 22.2 kHz comparison bands. The native meter measured −121.5 dBFS, below its −76 dBFS absolute detection threshold. Reception on a second device remains open. The usual upper limit of human hearing is about 20 kHz and varies by listener. [Open University hearing range](https://www.open.edu/openlearn/mod/oucontent/view.php?id=3509&section=9.1)

### Upper-frequency measurements on a 14-inch M6 MacBook Pro

On December 13, 2026, a 14-inch M6 MacBook Pro (`Mac18,1`) played equal-amplitude tones through its built-in speakers and captured the built-in microphone. At the usual 48 kHz device rate, **22.8 kHz** was the highest tested frequency within 3 dB of the received 21 kHz tone. By **23.0 kHz** the signal had lost about 19 dB. Even **23.9 kHz** was detectable in short bursts, about 110 dB below 21 kHz. This is the response of the whole same-laptop path, including macOS filtering. Apple specifies the microphone array and beamforming without a frequency-response curve. [Apple technical specifications](https://www.apple.com/macbook-pro/liquid-retina-xdr-display/specs/) · [All tested frequencies and detection counts](../docs/measurements/macbook-pro-mic-tones.tsv)

| Tone | Detections at 48 kHz in the 10-repeat run | Median recorded peak relative to 21 kHz |
|---|---:|---:|
| 21.00 kHz | 10/10 | 0 dB |
| 22.46 kHz | 10/10 | −1.1 dB |
| 22.80 kHz | 10/10 | −2.8 dB |
| 22.90 kHz | 10/10 | −8.4 dB |
| 23.00 kHz | 10/10 | −18.8 dB |
| 23.40 kHz | 10/10 | −56.7 dB |
| 23.90 kHz | 10/10 | −110.4 dB |

Each burst lasted 120 ms with 8 ms fades and a peak of 0.05 full scale in both speaker channels. System volume read 100% output and 50% input. Tone order and silent control slots were randomized. Two audible timing markers aligned the microphone samples with the test. A detection required the recorded tone in a 50 ms Hann window to be at least 12 dB above both its level in the following quiet interval and the strongest neighboring comparison band (100 or 160 Hz away). The 10-repeat run produced zero detections in 60 silent control slots. Scope was also using the speaker during that run. At 22.00 kHz only 5/10 bursts cleared the detector's margin, although their recorded level was strong. A final run with no competing speaker output observed detected 8/8 bursts at each of 22.00, 22.46, 22.80, 23.00 and 23.90 kHz, with zero detections in 20 silent slots. The table's relative levels describe equal digital drive at this placement and volume. They cannot be converted to sound pressure at the microphone.

Device rate mattered. With both devices at 96 kHz, two runs detected 10/11 bursts at 22.46 kHz and 0/121 across the sampled frequencies from 23 to 47 kHz. Holding the speaker at 48 kHz and switching the microphone to 96 kHz also weakened the 22.46 kHz response substantially. One attempted reverse-rate comparison lost timing alignment and was excluded. A 96 kHz *client stream* with both devices still at 48 kHz gave a different result again. Core Audio confirmed both devices were back at 48 kHz after the final test.

For an unfamiliar laptop pair, 18–20 kHz is a reasonable first near-ultrasonic band to test. A published experiment with an HP and a Lenovo demonstrated two-way transmission centered at 19 kHz. Scope has verified messages near 22 kHz on this MacBook. To establish the mic's own upper limit, use an independent wideband source, verify its output at the microphone position with a calibrated reference mic, and repeat at the intended level and distance. [Laptop experiment](https://eurasip.org/Proceedings/Eusipco/Eusipco2021/pdfs/0001681.pdf) · [Scope hardware results](../docs/STATUS.md#verified-on-one-macbook-pro)

### On one computer

Open [listener.html](listener.html), select the built-in speakers and microphone as the system output and input, then click **Test this computer**. Allow microphone access and leave the page visible. The page starts listening first, then plays the same three-second calibration signal once at its original level. The two result rows show which tones the microphone picked up. Headphones route playback away from the built-in microphone.

**Check detector** runs the same pattern through the detector digitally with silent output and the microphone off. Use it to check the software if the microphone test fails. If the audible reference alone is heard, try a different audio input or output with better high-frequency response.

### On two computers

Place both computers on the same desk. Copy [listener.html](listener.html) to the receiving computer and open the file in a browser. Keep [speaker-check.wav](speaker-check.wav) on the sending computer.

1. On the receiver, click **Listen**, allow the browser to use the microphone, and keep the tab visible. Wait for **Ready**.
2. Play the WAV once at low volume on the sender. The receiver checks for a sustained 1 kHz reference followed about 1.5 seconds later by the 22 kHz tone.
3. Read the two results. A match confirms that the calibration signal reached the receiver. If only the reference appears, ordinary audio got through and the high tone fell below the detector's threshold. If neither appears, check the selected microphone, speaker output, and playback timing.

The page analyzes the microphone locally. The microphone turns off on a match, after 12 seconds of listening, on **Stop**, or when the page is hidden. If a browser restricts microphone access to a local file, open a terminal in the folder containing `listener.html` on the **receiving** computer, run `python3 -m http.server 8000 --bind 127.0.0.1`, and open [the local listener](http://localhost:8000/listener.html) there. On Windows with the Python launcher, use `py` in place of `python3`. [Browser microphone permissions](https://developer.mozilla.org/en-US/docs/Web/API/MediaDevices/getUserMedia)

Chromium 151 on this Mac recognized the saved WAV through a simulated microphone. Silence, either tone alone, and both tones with the wrong spacing did not produce a match. The microphone track closed on success, timeout, and Stop. We also reproduced the original same-Mac failure in Chromium: switching to another tab to play the WAV stopped the microphone. The same-page test avoids that switch.

The earlier 19 kHz calibration on December 13 used this MacBook Pro's built-in speakers and native microphone input at 48 kHz. One playback produced both tones, with detected onsets 1.504 seconds apart. In the ChatGPT in-app browser, **Test this computer** also completed over localhost with both rows showing **Heard** and the microphone off. Chromium tests confirmed that a silent microphone cannot produce a pass from the page's own playback. A two-computer over-air measurement is still pending.

## Dedicated ultrasound option

For a 40 kHz hardware experiment, each computer can use USB to communicate with its own board. One board needs a transmitter and driver. The other needs a matched receiver and input circuit. A standard 48 kHz audio recording can directly represent frequencies below 24 kHz. The dedicated receiver would handle the 40 kHz signal and report the detection over USB. Murata's MA40S4S transmitter and MA40S4R receiver are examples of a matched pair. [Murata datasheet](https://www.murata.com/-/media/webrenewal/products/sensor/ultrasonic/open/datasheet_maopn.ashx?cvid=20200529021910000000&la=en)
