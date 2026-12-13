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
