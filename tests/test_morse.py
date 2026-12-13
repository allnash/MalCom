"""Check the transmitter envelope using only simulated receiver measurements."""
import itertools
import math
import random
import unittest

from firmware import morse


class MorseTest(unittest.TestCase):
    def test_hello_world_from_rssi(self):
        # The receiver has its own clock, sees whole-dB RSSI and misses packets.
        # Recover transitions from RSSI only. Compare to an independent fixture.
        units = morse.encode("hello world")
        rng = random.Random(42)
        edges = []
        for ms in range(0, len(units) * morse.UNIT_MS, 20):
            if rng.random() < 0.03:
                continue
            carrier = (1 + math.sin(2 * math.pi * ms / 2000)) / 2
            tx_dbm = 2 + 18 * morse.amplitude(units[ms // morse.UNIT_MS], carrier)
            rssi = round(tx_dbm - 58 + rng.uniform(-1.5, 1.5))
            mark = rssi > -49
            if not edges or edges[-1][1] != mark:
                edges.append((ms, mark))

        symbols = ""
        for (start, mark), (end, _) in zip(edges, edges[1:]):
            duration = round((end - start) / morse.UNIT_MS)
            if mark:
                symbols += {1: ".", 3: "-"}[duration]
            elif start != edges[0][0]:
                symbols += {1: "", 3: " ", 7: " / "}[duration]
        self.assertEqual(symbols, ".... . .-.. .-.. --- / .-- --- .-. .-.. -..")
        self.assertFalse(edges[-1][1])
        self.assertEqual(units[-10:], bytes(10))

    def test_receiver_decodes_repeated_frames_from_rssi(self):
        decoder = morse.Receiver(lambda now, previous: now - previous)
        frame = morse.encode("Hello world")
        rng = random.Random(42)
        messages = []
        # Begin halfway through the first frame. Only guarded frames should decode.
        for ms in range(len(frame) * 100, 3 * len(frame) * morse.UNIT_MS, 20):
            if rng.random() < 0.03:
                continue
            unit = (ms // morse.UNIT_MS) % len(frame)
            carrier = (1 + math.sin(math.tau * ms / 2000)) / 2
            path_loss = 58 if ms < 2 * len(frame) * morse.UNIT_MS else 69
            rssi = round(2 + 18 * morse.amplitude(frame[unit], carrier) - path_loss
                         + rng.uniform(-1.5, 1.5))
            message = decoder.feed(ms, rssi)
            if message:
                messages.append(message)
        self.assertEqual(messages, ["HELLO WORLD", "HELLO WORLD"])

    def test_receiver_discards_frame_after_signal_loss(self):
        decoder = morse.Receiver(lambda now, previous: now - previous)
        frame = morse.encode("TEST")
        frame_ms = len(frame) * morse.UNIT_MS
        messages = []
        for ms in range(0, frame_ms * 2, 20):
            if 3200 <= ms < 3700:
                continue
            unit = (ms // morse.UNIT_MS) % len(frame)
            message = decoder.feed(ms, -40 if frame[unit] else -56)
            if message:
                messages.append(message)
        self.assertEqual(messages, ["TEST"])

    def test_spacing_and_validation(self):
        runs = [(level, len(list(group))) for level, group in
                itertools.groupby(morse.encode("  a   T  "))]
        self.assertEqual(runs, [(0, 10), (1, 1), (0, 1), (1, 3), (0, 7),
                                (1, 3), (0, 10)])
        for text in ("", "  ", "hello!", "A" * 81):
            with self.assertRaises(ValueError):
                morse.encode(text)


if __name__ == "__main__":
    unittest.main()
