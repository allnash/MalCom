"""Research bench for a narrow-band ggwave link. See docs/SOUND-SPEED.md."""

import argparse
import ctypes as c
from contextlib import contextmanager
from pathlib import Path
import sys
import time
import zlib

import numpy as np

RATE = 48_000
BLOCK = 1024
PROTOCOL = 8  # GGWAVE_PROTOCOL_DT_FASTEST
BASE_BIN = 448  # 21,000 Hz at 48 kHz, 1024 samples per FFT
MAX_TEXT = 135  # ggwave variable payload limit (140) minus length and CRC


class Parameters(c.Structure):
    """ggwave_Parameters in the pinned upstream C header."""

    _fields_ = [
        ("payloadLength", c.c_int),
        ("sampleRateInp", c.c_float),
        ("sampleRateOut", c.c_float),
        ("sampleRate", c.c_float),
        ("samplesPerFrame", c.c_int),
        ("soundMarkerThreshold", c.c_float),
        ("sampleFormatInp", c.c_int),
        ("sampleFormatOut", c.c_int),
        ("operatingMode", c.c_int),
    ]


class Trial:
    def __init__(self, library):
        self.lib = lib = c.CDLL(str(library.resolve()))
        lib.ggwave_getDefaultParameters.restype = Parameters
        lib.ggwave_init.argtypes = [Parameters]
        lib.ggwave_encode.argtypes = [c.c_int, c.c_void_p, c.c_int, c.c_int,
                                      c.c_int, c.c_void_p, c.c_int]
        lib.ggwave_ndecode.argtypes = [c.c_int, c.c_void_p, c.c_int, c.c_void_p, c.c_int]
        lib.ggwave_setLogFile(None)
        for protocol in range(12):  # the 12 predefined protocols, custom ones default off
            lib.ggwave_rxToggleProtocol(protocol, protocol == PROTOCOL)
            lib.ggwave_txToggleProtocol(protocol, protocol == PROTOCOL)
        lib.ggwave_rxProtocolSetFreqStart(PROTOCOL, BASE_BIN)
        lib.ggwave_txProtocolSetFreqStart(PROTOCOL, BASE_BIN)

    @contextmanager
    def instance(self):
        instance = self.lib.ggwave_init(self.lib.ggwave_getDefaultParameters())
        if instance < 0:
            raise RuntimeError("ggwave initialization failed")
        try:
            yield instance
        finally:
            self.lib.ggwave_free(instance)

    def encode(self, packet):
        with self.instance() as tx:
            args = (tx, packet, len(packet), PROTOCOL, 5)
            size = self.lib.ggwave_encode(*args, None, 1)
            if size <= 0:
                raise ValueError("ggwave rejected the packet")
            waveform = c.create_string_buffer(size)
            if self.lib.ggwave_encode(*args, waveform, 0) != size:
                raise RuntimeError("incomplete waveform")
            return np.frombuffer(waveform.raw, dtype=np.float32)

    def receive_packets(self, blocks):
        with self.instance() as rx:
            recovered = c.create_string_buffer(256)
            for block in blocks:
                raw = np.asarray(block, dtype=np.float32).tobytes()
                n = self.lib.ggwave_ndecode(rx, raw, len(raw), recovered, len(recovered))
                if n > 0:
                    yield recovered.raw[:n]

    def receive(self, blocks):
        for packet in self.receive_packets(blocks):
            text = unpack(packet)
            if text is not None:
                yield text


def pack(text):
    data = text.encode("utf-8")
    if not 1 <= len(data) <= MAX_TEXT:
        raise ValueError(f"Enter 1–{MAX_TEXT} UTF-8 bytes")
    body = bytes([len(data)]) + data
    return body + zlib.crc32(body).to_bytes(4, "big")


def unpack(packet):
    if not 6 <= len(packet) <= MAX_TEXT + 5 or len(packet) != packet[0] + 5:
        return None
    body = packet[:-4]
    if zlib.crc32(body) != int.from_bytes(packet[-4:], "big"):
        return None
    try:
        return body[1:].decode("utf-8")
    except UnicodeDecodeError:
        return None


def pcm_blocks(samples):
    for offset in range(0, len(samples), BLOCK):
        yield samples[offset:offset + BLOCK]


def protected_probe(trial):
    # Replay Scope's original four wire frames. Only the sending process opens this fixture.
    fixture = Path(__file__).resolve().parents[1] / "sound/tests/data/fast-multipart.hex"
    packets = [bytes.fromhex(line) for line in fixture.read_text().splitlines()
               if line and not line.startswith("#")]
    by_index = {packet[12]: packet for packet in packets}  # index in Scope's part header
    waves = [trial.encode(by_index[i]) for i in range(4)]
    parts = []
    for omitted in (1, 2):
        for i, wave in enumerate(waves):
            parts.append(np.zeros_like(wave) if i == omitted else wave)
            parts.append(np.zeros(RATE // 4, dtype=np.float32))
    return np.concatenate(parts)


def listen(trial, timeout, *, capture_frames=False):
    import sounddevice as sd

    def microphone(stream):
        while time.monotonic() < deadline:
            block, overflow = stream.read(BLOCK)
            if overflow:
                # Start a fresh decoder at a capture break.
                return
            yield block

    deadline = time.monotonic() + timeout
    with sd.InputStream(channels=1, samplerate=RATE, dtype="float32") as stream:
        status = sys.stderr if capture_frames else sys.stdout
        print("Ready. Listening on the default microphone.", file=status, flush=True)
        count = 0
        while time.monotonic() < deadline:
            for packet in trial.receive_packets(microphone(stream)):
                if capture_frames:
                    print(packet.hex(), flush=True)
                    count += 1
                else:
                    text = unpack(packet)
                    if text is not None:
                        print(f"Verified {text!r}")
                        return True
        if capture_frames:
            print(f"Captured {count} frames.", file=status)
            return count > 0
        print("Listening timed out.", file=status)
        return False


def stress(trial):
    from scipy.signal import resample_poly

    messages = [
        "HELLO", "Café ☕", "A\nB", "Meet at 7 — east door",
        "The microphone recovered this longer message in four pieces. Café is open. "
        "Meet by the window at midday.",
    ]
    print("condition,exact,missed,unexpected")
    unexpected = 0
    for condition in ("clean", "noise+echo", "clock", "fade64", "fade256",
                      "truncated", "bad-crc", "silence"):
        exact = missed = wrong = 0
        for index in range(12):
            text = messages[index % len(messages)]
            rng = np.random.default_rng(990 + index)
            packet = pack(text)
            if condition == "bad-crc":
                packet = packet[:-1] + bytes([packet[-1] ^ 4])
            wave = trial.encode(packet)
            if condition.startswith("fade"):
                width = 48 * int(condition[4:])
                start = rng.integers(24_000, len(wave) - 24_000 - width)
                wave = wave.copy()
                wave[start:start + width] = 0
            elif condition == "truncated":
                wave = wave[:len(wave) // 2]
            elif condition == "silence":
                wave = np.zeros_like(wave)
            elif condition == "clock":
                wave = resample_poly(wave, 5001 if index % 2 else 4999, 5000)
            data = np.pad(wave, (RATE + rng.integers(1, BLOCK), RATE))
            if condition == "noise+echo":
                data[250:] += 0.5 * data[:-250].copy()
                data += rng.normal(0, 0.015, len(data))
            receipts = list(trial.receive(pcm_blocks(data)))
            if receipts == [text]:
                exact += 1
            elif receipts:
                wrong += 1
            else:
                missed += 1
        print(f"{condition},{exact},{missed},{wrong}")
        unexpected += wrong
        if condition in ("truncated", "bad-crc", "silence"):
            unexpected += exact
        elif condition == "clean":
            unexpected += missed
    return int(unexpected > 0)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("library", type=Path, help="path to the compiled ggwave shared library")
    parser.add_argument("mode", choices=["simulate", "stress", "loopback", "send", "listen",
                                         "protected-send", "protected-listen"])
    parser.add_argument("text", nargs="?", help="text to send or simulate")
    parser.add_argument("--timeout", type=float, help="listener timeout in seconds")
    args = parser.parse_args()
    needs_text = args.mode in ("simulate", "send", "loopback")
    if not needs_text and args.text is not None:
        parser.error("this mode takes no text argument")
    if needs_text and args.text is None:
        parser.error("supply the text to send or simulate")
    trial = Trial(args.library)
    if args.mode == "stress":
        return stress(trial)
    if args.mode in ("listen", "protected-listen"):
        capture = args.mode == "protected-listen"
        timeout = args.timeout if args.timeout is not None else (60 if capture else 30)
        return 0 if listen(trial, timeout, capture_frames=capture) else 1

    if args.mode == "protected-send":
        wave = protected_probe(trial)
        print(f"105-byte protected probe, {len(wave) / RATE:.3f} s on air", flush=True)
    else:
        wave = trial.encode(pack(args.text))
        print(f"{len(args.text.encode())} UTF-8 bytes, {len(wave) / RATE:.3f} s on air", flush=True)
    # Offset the recording relative to the FFT blocks and leave time for end detection.
    samples = np.pad(wave, (RATE + 377, RATE))
    if args.mode != "simulate":
        import sounddevice as sd

        if args.mode in ("send", "protected-send"):
            sd.play(samples, RATE, blocking=True)
            print("Playback complete.")
            return 0
        samples = sd.playrec(samples, RATE, channels=1, dtype="float32", blocking=True)
        status = sd.get_status()
        if status:
            print(f"Audio stream reported {status}")
    received = list(trial.receive(pcm_blocks(samples)))
    print(f"Received {received!r}")
    return 0 if received == [args.text] else 1


if __name__ == "__main__":
    raise SystemExit(main())
