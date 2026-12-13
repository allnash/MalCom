# MalCom shape link for the LILYGO T-Dongle-S3 (MicroPython, ESP32-S3).
#
# TX: draws a waveform shape and transmits it over the air by changing its
#     radio transmit power packet by packet (ESP-NOW broadcast, 2.4 GHz).
# RX: measures the signal strength (RSSI) of every packet and prints one line
#     per packet on USB serial. The shape is recovered from the signal
#     strength alone; the payload only carries the ground truth to compare with.
#
# Serial line format (RX):  D,<seq>,<shape>,<tx_dbm>,<rssi_dbm>,<rx_ms>,<sender mac>,<packets per Morse unit>
# Serial line format (TX):  T,<seq>,<shape>,<tx_dbm>
# Both print "I,<text>" for information lines.
#
# Host commands on USB serial: a shape name + newline (sine, square, triangle,
# saw, heart, flat) or "next" for the transmitter; "csi" / "nocsi" for the
# receiver. "duplex" is both at once: the dongle sends its own packets and
# reports every packet it hears from the other one, so two dongles can talk in
# both directions at the same time. "hello", "hb" and "quiet" tell the dongle whether a program is
# listening (see print below). Either role also takes "tx", "rx" or "idle": the dongle switches to
# sending, to receiving, or stops both, and remembers it for the next power-up.
#
# Body sensing ("csi"): the transmitter is also a Wi-Fi access point. On "csi"
# the receiver joins it, asks for a steady stream of small packets, and prints
# the Wi-Fi channel measurement of each one (64 subcarriers, raw I/Q bytes):
#   C,<source mac>,<timestamp us>,<rssi_dbm>,<hex I/Q>
import sys, time, math, struct, select, socket, binascii
import network, espnow, framebuf
import builtins

# The Mac's USB serial port jams when the dongle keeps sending while no program
# has the port open: after that even opening the port hangs, and only a replug
# helps (three times out of three when the scope was restarted during body
# sensing, which prints ten times more than usual). So the dongle must send
# nothing while nobody is listening. It cannot see whether the port is open,
# so a program that wants to be safe tells it:
#   hello   I am listening (also ends "quiet")
#   hb      still here; send it a few times a second
#   quiet   I am about to close the port: say nothing until the next "hello"
# Once a program has said hello or hb, lines are only written while a hb has
# arrived within the last second. A program that never says either (mpremote,
# Thonny, an older scope) gets every line, as before. Every print in this file
# goes through here.
try:
    _out = select.poll()
    _out.register(sys.stdout, select.POLLOUT)
except Exception:
    _out = None
_quiet = False          # told to be quiet until "hello"
_heartbeat = None       # ticks_ms of the last hello/hb, None until the first one
HEARTBEAT_MS = 1000


def print(*args):
    if _quiet:
        return
    if _heartbeat is not None and time.ticks_diff(time.ticks_ms(), _heartbeat) > HEARTBEAT_MS:
        return
    if _out is None or _out.poll(0):
        builtins.print(*args)


_role = ""              # the role running now, announced to a program that says hello
_speed = 10             # packets per Morse unit when sending: 10 (200 ms), 5 or 3
SPEEDS = (10, 5, 3)


def _listener(word):
    """True if `word` was one of the listening words (and has been handled)."""
    global _quiet, _heartbeat, _speed
    if word == "hb":
        _heartbeat = time.ticks_ms()
    elif word == "hello":
        _quiet, _heartbeat = False, time.ticks_ms()
        if _role:
            print("I,malcom role=%s" % _role)
            print("I,speed %d" % _speed)
    elif word == "quiet":
        _quiet = True
    elif word == "speed" or word.startswith("speed "):
        # Packets per Morse unit for what this dongle sends. Fewer is faster
        # and needs a better link. The packets say which, so a receiver follows.
        try:
            want = int(word[5:])
        except ValueError:
            want = 0
        if want in SPEEDS:
            _speed = want
            morse.UNIT_MS = _speed * 1000 // RATE_HZ
        print("I,speed %d" % _speed)
    else:
        return False
    return True

import morse
from machine import Pin, SPI, SoftSPI

RATE_HZ = 50            # packets per second
CHANNEL = 1
P_MIN, P_MAX = 2.0, 20.0   # dBm range the shape is mapped onto
SHAPES = ("sine", "square", "triangle", "saw", "heart", "flat")
PERIOD_S = {"sine": 2.0, "square": 2.0, "triangle": 2.0, "saw": 2.0,
            "heart": 60 / 72, "flat": 2.0}     # heart = 72 beats per minute
AP_SSID, AP_KEY, AP_IP, UDP_PORT = "malcom-tx", "malcom-demo", "192.168.4.1", 4210
BCAST = b"\xff" * 6
MAGIC = 0x4D43          # "MC"
ROLES = ("tx", "rx", "idle", "duplex")


def shape_value(name, ph):
    """Shape amplitude 0..1 at phase ph (0..1 of one period)."""
    if name == "sine":
        return 0.5 + 0.5 * math.sin(2 * math.pi * ph)
    if name == "square":
        return 1.0 if ph < 0.5 else 0.0
    if name == "triangle":
        return 2 * ph if ph < 0.5 else 2 - 2 * ph
    if name == "saw":
        return ph
    if name == "heart":
        # One heartbeat: small P bump, sharp R spike, broad T bump.
        g = lambda c, w: math.exp(-((ph - c) / w) ** 2)
        return min(1.0, 0.18 * g(0.18, 0.045) + 1.0 * g(0.36, 0.022) + 0.32 * g(0.62, 0.07))
    return 0.5  # flat


# ---------------------------------------------------------------- display ---
W, H, XOFF, YOFF = 160, 80, 1, 26


def _rgb(r, g, b):
    v = ((r & 0xF8) << 8) | ((g & 0xFC) << 3) | (b >> 3)
    return ((v & 0xFF) << 8) | (v >> 8)


BG, GRID, FG, DIM = _rgb(8, 12, 20), _rgb(30, 44, 60), _rgb(18, 199, 156), _rgb(150, 160, 170)
RED, AMBER = _rgb(255, 70, 70), _rgb(255, 180, 40)


class Lcd:
    def __init__(self):
        self.cs, self.dc = Pin(4, Pin.OUT, value=1), Pin(2, Pin.OUT)
        self.rst, self.bl = Pin(1, Pin.OUT), Pin(38, Pin.OUT)
        self.spi = SPI(1, baudrate=27_000_000, polarity=0, phase=0, sck=Pin(5), mosi=Pin(3))
        self.buf = bytearray(W * H * 2)
        self.fb = framebuf.FrameBuffer(self.buf, W, H, framebuf.RGB565)
        self.rst(0); time.sleep_ms(20); self.rst(1); time.sleep_ms(120)
        self.cmd(0x11); time.sleep_ms(120)
        self.cmd(0x3A, b"\x05"); self.cmd(0x36, b"\x68"); self.cmd(0x21)
        self.cmd(0x13); self.cmd(0x29)
        self.bl(0)  # backlight is active-low

    def cmd(self, c, data=b""):
        self.cs(0); self.dc(0); self.spi.write(bytes([c]))
        if data:
            self.dc(1); self.spi.write(data)
        self.cs(1)

    def flush(self):
        x0, x1, y0, y1 = XOFF, XOFF + W - 1, YOFF, YOFF + H - 1
        self.cmd(0x2A, bytes([0, x0, 0, x1])); self.cmd(0x2B, bytes([0, y0, 0, y1]))
        self.cs(0); self.dc(0); self.spi.write(b"\x2C"); self.dc(1)
        self.spi.write(self.buf); self.cs(1)

    def scope(self, title, right, trace, lo, hi, color, cursor=None):
        """Title row + an oscilloscope trace of len(trace) samples scaled lo..hi."""
        fb = self.fb
        fb.fill(BG)
        fb.text(title, 2, 2, color)
        fb.text(right, W - 8 * len(right) - 2, 2, DIM)
        top, bot = 14, H - 3
        fb.hline(0, top, W, GRID); fb.hline(0, bot, W, GRID); fb.hline(0, (top + bot) // 2, W, GRID)
        n = len(trace)
        span = (hi - lo) or 1
        px = py = None
        for i in range(n):
            x = i * (W - 1) // (n - 1)
            v = min(1.0, max(0.0, (trace[i] - lo) / span))
            y = bot - int(v * (bot - top))
            if px is not None:
                fb.line(px, py, x, y, color)
            px, py = x, y
        if cursor is not None:
            fb.vline(int(cursor * (W - 1)), top, bot - top, AMBER)
        self.flush()


_led = None


def led(r, g, b, level=4):
    global _led
    if _led is None:
        _led = SoftSPI(baudrate=1_000_000, polarity=0, phase=0, sck=Pin(39), mosi=Pin(40), miso=Pin(44))
    _led.write(bytes([0, 0, 0, 0, 0xE0 | (level & 31), b, g, r, 0xFF, 0xFF, 0xFF, 0xFF]))


# ------------------------------------------------------------------ radio ---
def radio():
    sta = network.WLAN(network.STA_IF)
    sta.active(True)
    try:
        sta.disconnect()
    except Exception:
        pass
    for k, v in (("channel", CHANNEL), ("pm", getattr(sta, "PM_NONE", 0))):
        try:
            sta.config(**{k: v})
        except Exception as e:
            print("I,config %s failed: %s" % (k, e))
    e = espnow.ESPNow()
    e.active(True)
    return sta, e


_poll = select.poll()
_poll.register(sys.stdin, select.POLLIN)
_line = ""


def host_command():
    """Non-blocking: a complete line typed by the host, or None."""
    global _line
    while _poll.poll(0):
        c = sys.stdin.read(1)
        if c in ("\n", "\r"):
            out, _line = _line.strip().lower(), ""
            if out and not _listener(out):
                return out
        else:
            _line += c
    return None


class Hearing:
    """For a dongle that also sends: report each shape packet heard from the
    other dongle as a D line, and read Morse out of their signal strength."""

    def __init__(self):
        self.decoder = morse.Receiver(time.ticks_diff)
        self.source = None
        self.last = time.ticks_ms()
        self.rssi = None

    def drain(self, e):
        while True:
            mac, msg = e.recv(0)
            if not mac:
                return
            if not msg or len(msg) != 9:
                continue
            magic, seq, sid, q = struct.unpack("<HIBh", msg)
            if magic != MAGIC:
                continue
            now = time.ticks_ms()
            try:
                rssi = e.peers_table[mac][0]
            except Exception:
                rssi = 0
            unit, sid = (sid >> 4) or 10, sid & 15
            shape = SHAPES[sid] if sid < len(SHAPES) else "?"
            print("D,%d,%s,%.2f,%d,%d,%s,%d" % (seq, shape, q / 4, rssi, now, mac.hex(), unit))
            if rssi:
                self.rssi = rssi
                if self.source is None or time.ticks_diff(now, self.last) >= 1000 \
                        or self.decoder.unit_ms != unit * 1000 // RATE_HZ:
                    self.source = mac
                    self.decoder.unit_ms = unit * 1000 // RATE_HZ
                    self.decoder.reset()
                if mac == self.source:
                    self.last = now
                    text = self.decoder.feed(now, rssi)
                    if text:
                        print("M,%s" % text)


def run_tx(start="sine", message=None, repeat=False, listen=False):
    """Send shapes, one Morse frame, or repeating Morse frames. With `listen`
    (the duplex role) also report what is heard from the other dongle."""
    me = "duplex" if listen else "tx"
    hearing = Hearing() if listen else None
    if repeat and message is None:
        message = morse.DEFAULT_MESSAGE
    frame = morse.encode(message) if message is not None else None
    sta, e = radio()
    try:
        e.add_peer(BCAST)
    except OSError:
        pass   # still registered from an earlier spell as transmitter
    try:
        lcd = Lcd()
    except Exception as ex:
        lcd = None
        print("I,lcd failed: %s" % ex)
    button = Pin(0, Pin.IN, Pin.PULL_UP)
    udp, peer, peer_at, ap = None, None, 0, None
    try:
        # The access point is for body sensing, which the duplex role leaves out:
        # two dongles would both offer it, and the loop has enough to do.
        if not listen:
            ap = network.WLAN(network.AP_IF)
            ap.active(True)
            ap.config(ssid=AP_SSID, channel=CHANNEL, security=3, key=AP_KEY)
            udp = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
            udp.bind(("0.0.0.0", UDP_PORT))
            udp.setblocking(False)
            print("I,access point %s on channel %d" % (AP_SSID, CHANNEL))
    except Exception as ex:
        print("I,access point failed: %s" % ex)
    shape, sid = start, SHAPES.index(start)
    preview = [shape_value(shape, i / 79) for i in range(80)]
    seq, t0, was_down = 0, time.ticks_ms(), False
    frame_start = t0
    loop_text = message.upper() if repeat else None
    next_loop = None
    completed = 0
    step = 1000 // RATE_HZ
    nxt = time.ticks_add(t0, step)
    print("I,tx mac=%s rate=%d channel=%d" % (sta.config("mac").hex(), RATE_HZ, CHANNEL))
    while True:
        # --- shape selection: BOOT button or a host command
        cmd = host_command() if message is None or repeat else None
        if cmd in ROLES and cmd != me:
            # Stop sending: radio quiet, access point down, hand over to the new role.
            for close in (lambda: udp and udp.close(), lambda: ap and ap.active(False),
                          lambda: e.active(False), lambda: led(0, 0, 0, 0)):
                try:
                    close()
                except Exception:
                    pass
            return cmd
        down = button.value() == 0
        if (down and not was_down) or cmd == "next":
            cmd = SHAPES[(sid + 1) % len(SHAPES)]
        was_down = down
        if cmd == "morse-stop":
            frame, repeat, loop_text, message = None, False, None, None
            next_loop = None
            print("I,Morse stopped")
        elif cmd == "morse-loop" or (cmd and cmd.startswith("morse-loop ")):
            requested = cmd[10:].strip().upper() or morse.DEFAULT_MESSAGE
            try:
                if repeat and requested == loop_text:
                    next_loop = None
                    print("I,Repeating " + loop_text)
                elif repeat:
                    next_loop = (requested, morse.encode(requested))
                    print("I,Next message: " + requested)
                else:
                    frame = morse.encode(requested)
                    loop_text, completed, repeat = requested, 0, True
                    frame_start = time.ticks_ms()
                    print("I,Repeating " + loop_text)
            except ValueError as ex:
                print("I,morse: %s" % ex)
        elif cmd == "morse" or (cmd and cmd.startswith("morse ")):
            if frame is not None:
                print("I,morse busy")
            else:
                try:
                    frame = morse.encode(cmd[6:] or morse.DEFAULT_MESSAGE)
                    frame_start = time.ticks_ms()
                    print("I,morse sending")
                except ValueError as ex:
                    print("I,morse: %s" % ex)
        if cmd in SHAPES and cmd != shape:
            shape, sid = cmd, SHAPES.index(cmd)
            preview = [shape_value(shape, i / 79) for i in range(80)]
            t0 = time.ticks_ms()
            print("I,shape %s" % shape)
        # --- one sample of the shape -> transmit power -> one packet
        period_ms = int(PERIOD_S[shape] * 1000)
        ph = (time.ticks_diff(time.ticks_ms(), t0) % period_ms) / period_ms
        v = shape_value(shape, ph)
        if frame is not None:
            unit = time.ticks_diff(time.ticks_ms(), frame_start) // morse.UNIT_MS
            if unit < len(frame):
                v = morse.amplitude(frame[unit], v)
            else:
                if repeat:
                    completed += 1
                    print("I,%s - frame %d sent" % (loop_text, completed))
                    frame_start = time.ticks_add(frame_start, len(frame) * morse.UNIT_MS)
                    if next_loop is not None:
                        loop_text, frame = next_loop
                        next_loop, completed = None, 0
                        print("I,Repeating " + loop_text)
                    v = morse.amplitude(frame[0], v)
                else:
                    print("I,morse complete")
                    frame = None
                    if message is not None:
                        return
        streaming = peer is not None and time.ticks_diff(time.ticks_ms(), peer_at) < 5000
        if streaming:
            # A receiver is taking channel measurements: hold full power so that
            # only what moves between the dongles changes the signal.
            v = 1.0
        dbm = P_MIN + (P_MAX - P_MIN) * v
        try:
            sta.config(txpower=dbm)
            e.send(BCAST, struct.pack("<HIBh", MAGIC, seq, sid | (0 if _speed == 10 else _speed << 4), int(dbm * 4)), False)
        except Exception as ex:
            print("I,send failed: %s" % ex)
        print("T,%d,%s,%.2f" % (seq, shape, dbm))
        if udp:
            # A receiver that wants channel measurements says hello once a second;
            # it then gets one small packet per tick addressed to it alone.
            try:
                _, addr = udp.recvfrom(16)
                if peer != addr:
                    print("I,streaming to %s at steady full power" % addr[0])
                peer, peer_at = addr, time.ticks_ms()
            except OSError:
                pass
            if streaming:
                try:
                    udp.sendto(struct.pack("<HI", MAGIC, seq), peer)
                except OSError:
                    pass
        if hearing:
            hearing.drain(e)
        led(0, int(40 + 215 * v), int(120 * v), 1 + int(14 * v))
        if lcd and not listen and seq % 5 == 0:   # 10 frames per second
            lcd.scope("TX " + shape, "%2ddBm" % dbm, preview, 0, 1, FG, cursor=ph)
        elif lcd and seq % 10 == 0:   # duplex: 5 a second, the loop is busier
            heard = "--" if hearing.rssi is None else "%d" % hearing.rssi
            lcd.scope("BOTH " + shape, heard + "dB", preview, 0, 1, FG, cursor=ph)
        seq += 1
        d = time.ticks_diff(nxt, time.ticks_ms())
        if d > 0:
            time.sleep_ms(d)
        nxt = time.ticks_add(nxt, step)
        if time.ticks_diff(time.ticks_ms(), nxt) > 200:   # fell behind: resync
            nxt = time.ticks_add(time.ticks_ms(), step)


def run_rx():
    sta, e = radio()
    try:
        lcd = Lcd()
    except Exception as ex:
        lcd = None
        print("I,lcd failed: %s" % ex)
    trace = [-60] * 80
    n, last_draw, last_rx, shape = 0, time.ticks_ms(), time.ticks_ms(), "?"
    csi_want, csi_on, udp, hello_at, frame = False, False, None, 0, None
    decoder = morse.Receiver(time.ticks_diff)
    morse_source, last_sample = None, last_rx
    print("I,rx mac=%s channel=%d" % (sta.config("mac").hex(), CHANNEL))
    if lcd:
        lcd.scope("RX waiting", "", trace, -80, -20, DIM)
    while True:
        mac, msg = e.recv(20 if csi_on else 200)
        now = time.ticks_ms()
        # --- body sensing: join the transmitter's access point on request
        cmd = host_command()
        if cmd in ROLES and cmd != "rx":
            for close in (lambda: csi_on and sta.csi_disable(), lambda: csi_want and sta.disconnect(),
                          lambda: udp and udp.close(), lambda: e.active(False), lambda: led(0, 0, 0, 0)):
                try:
                    close()
                except Exception:
                    pass
            return cmd
        if cmd == "csi" and not csi_want:
            csi_want = True
            try:
                sta.connect(AP_SSID, AP_KEY)
                print("I,joining %s" % AP_SSID)
            except Exception as ex:
                print("I,join failed: %s" % ex)
        elif cmd == "nocsi" and csi_want:
            csi_want = False
            try:
                if csi_on:
                    sta.csi_disable()
                sta.disconnect()
            except Exception as ex:
                print("I,leave failed: %s" % ex)
            csi_on = False
            print("I,channel measurements off")
        if csi_want and not csi_on and sta.isconnected():
            try:
                # Joining turns Wi-Fi power saving back on: the radio then sleeps
                # between beacons, misses most shape packets and gets the
                # measurement packets late and in bursts.
                sta.config(pm=getattr(sta, "PM_NONE", 0))
                sta.csi_enable(buffer_size=32)
                udp = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
                udp.setblocking(False)
                csi_on = True
                print("I,channel measurements on")
            except Exception as ex:
                csi_want = False
                print("I,channel measurements failed: %s" % ex)
        if csi_on:
            if time.ticks_diff(now, hello_at) > 1000:
                hello_at = now
                try:
                    udp.sendto(b"hello", (AP_IP, UDP_PORT))
                except OSError:
                    pass
            try:
                while udp.recvfrom(16):
                    pass
            except OSError:
                pass
            for _ in range(8):
                frame = sta.csi_read(frame) if frame else sta.csi_read()
                if not frame:
                    break
                print("C,%s,%d,%d,%s" % (bytes(frame[2]).hex(), frame[3], frame[0],
                                          binascii.hexlify(frame[5]).decode()))
        if mac and msg and len(msg) == 9:
            magic, seq, sid, q = struct.unpack("<HIBh", msg)
            if magic == MAGIC:
                try:
                    rssi = e.peers_table[mac][0]
                except Exception:
                    rssi = 0
                unit, sid = (sid >> 4) or 10, sid & 15
                shape = SHAPES[sid] if sid < len(SHAPES) else "?"
                print("D,%d,%s,%.2f,%d,%d,%s,%d" % (seq, shape, q / 4, rssi, now, mac.hex(), unit))
                if rssi:
                    if morse_source is None or time.ticks_diff(now, last_sample) >= 1000 \
                            or decoder.unit_ms != unit * 1000 // RATE_HZ:
                        morse_source = mac
                        decoder.unit_ms = unit * 1000 // RATE_HZ
                        decoder.reset()
                    if mac == morse_source:
                        last_sample = now
                        message = decoder.feed(now, rssi)
                        if message:
                            print("M,%s" % message)
                n += 1
                last_rx = now
                if n % 2 == 0:
                    trace.pop(0); trace.append(rssi)
                led(0, 0, 255 if n % 10 < 5 else 40, 3)
        if lcd and time.ticks_diff(now, last_draw) > 120:
            last_draw = now
            if time.ticks_diff(now, last_rx) > 1000:
                lcd.scope("RX no signal", "", trace, -80, -20, RED)
                led(255, 0, 0, 2)
            else:
                lo, hi = min(trace), max(trace)
                lcd.scope("RX " + shape, "%ddB" % trace[-1], trace, lo - 2, hi + 2, FG)


def run_idle():
    """Radio off. Waits on USB serial for any role that turns it on again."""
    try:
        network.WLAN(network.AP_IF).active(False)
        network.WLAN(network.STA_IF).active(False)
    except Exception as ex:
        print("I,radio off failed: %s" % ex)
    try:
        Lcd().scope("IDLE", "", [0.5, 0.5], 0, 1, DIM)
    except Exception as ex:
        print("I,lcd failed: %s" % ex)
    led(0, 0, 0, 0)
    while True:
        cmd = host_command()
        if cmd in ROLES and cmd != "idle":
            return cmd
        time.sleep_ms(50)


def run(role=None):
    """Run a role until a host command asks for another one, then switch."""
    if role is None:
        try:
            role = open("role").read().strip()
        except OSError:
            role = "rx"
    global _role
    while True:
        if role not in ROLES:
            role = "rx"
        _role = role
        print("I,malcom role=%s" % role)
        try:
            with open("role", "w") as f:
                f.write(role)
        except OSError:
            pass
        if role == "tx":
            role = run_tx()
        elif role == "duplex":
            role = run_tx(listen=True)
        elif role == "idle":
            role = run_idle()
        else:
            role = run_rx()
        role = role or "idle"
