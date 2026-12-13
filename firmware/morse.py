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
