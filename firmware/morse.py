"""Morse amplitude envelope for the MalCom 50 Hz transmitter."""

UNIT_MS = 200
GUARD_UNITS = 10
DEFAULT_MESSAGE = "HELLO WORLD"

CODES = dict(zip(
    "ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789",
    (".-", "-...", "-.-.", "-..", ".", "..-.", "--.", "....", "..",
     ".---", "-.-", ".-..", "--", "-.", "---", ".--.", "--.-", ".-.",
     "...", "-", "..-", "...-", ".--", "-..-", "-.--", "--..",
     "-----", ".----", "..---", "...--", "....-", ".....", "-....",
     "--...", "---..", "----."),
))
LETTERS = {code: letter for letter, code in CODES.items()}


def encode(message):
    """Return one byte per time unit, including low guards at each end."""
    if not message.strip() or len(message) > 80:
        raise ValueError("send 1 to 80 characters")
    units = bytearray(GUARD_UNITS)
    for wi, word in enumerate(message.upper().split()):
        if wi:
            units.extend(bytes(7))
        for li, letter in enumerate(word):
            if letter not in CODES:
                raise ValueError("use letters A-Z, digits 0-9 and spaces")
            if li:
                units.extend(bytes(3))
            for si, symbol in enumerate(CODES[letter]):
                if si:
                    units.append(0)
                units.extend(b"\x01" if symbol == "." else b"\x01\x01\x01")
    units.extend(bytes(GUARD_UNITS))
    return units


def amplitude(mark, carrier):
    """Scale a normalized carrier into the mark band or the gap level."""
    return 0.75 + 0.25 * carrier if mark else 0.0


class Receiver:
    """Recover guarded Morse frames from timestamped RSSI samples."""

    def __init__(self, ticks_diff):
        self._elapsed = ticks_diff
        self.unit_ms = UNIT_MS      # the sender's unit; it says so in its packets
        self.reset()

    def reset(self):
        self._history = []
        self._next = 0
        self._last = None
        self._mark = False
        self._edge = None
        self._candidate = None
        self._guard = False
        self._armed = False
        self._symbols = ""
        self._text = []

    def _letter(self):
        letter = LETTERS.get(self._symbols)
        if letter is None:
            self._armed = False
        else:
            self._text.append(letter)
        self._symbols = ""

    def _finish_guard(self):
        if self._armed and self._symbols:
            self._letter()
        message = "".join(self._text) if self._armed else ""
        self._symbols = ""
        self._text = []
        self._armed = self._guard = True
        return message or None

    def feed(self, now, rssi):
        """Return a decoded message at the closing guard, or None."""
        unit_ms = self.unit_ms
        if self._last is None or self._elapsed(now, self._last) >= unit_ms:
            self.reset()
            self._edge = now
        self._last = now

        # At 50 packets/s this window holds a gap even during a 600 ms dash.
        if len(self._history) < 64:
            self._history.append(rssi)
        else:
            self._history[self._next] = rssi
            self._next = (self._next + 1) % len(self._history)
        mark = rssi >= min(self._history) + 7

        # Allow one unit of timing slack at the edge of a ten-unit guard.
        guard_ms = (GUARD_UNITS - 1) * unit_ms
        if mark == self._mark:
            self._candidate = None
            if not mark and not self._guard and self._elapsed(now, self._edge) >= guard_ms:
                return self._finish_guard()
            return None
        if self._candidate is None:
            self._candidate = now
            return None
        if self._elapsed(now, self._candidate) < unit_ms // 5:
            return None

        duration = self._elapsed(self._candidate, self._edge)
        units = (duration + unit_ms // 2) // unit_ms
        message = None
        if not self._mark and not self._guard and duration >= guard_ms:
            message = self._finish_guard()
        elif self._armed and self._mark:
            if units in (1, 3) and len(self._symbols) < 5:
                self._symbols += "." if units == 1 else "-"
            else:
                self._armed = False
        elif self._armed and not self._guard:
            if units in (3, 7):
                self._letter()
                if units == 7 and self._armed:
                    self._text.append(" ")
            elif units != 1:
                self._armed = False
        self._edge, self._candidate = self._candidate, None
        self._mark, self._guard = mark, False
        return message
