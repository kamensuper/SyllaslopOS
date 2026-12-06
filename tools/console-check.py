"""Drive the guest through PS/2 and COM1 and capture its VGA scanout via QMP."""
import argparse
import json
import os
from pathlib import Path
import re
import select
import shlex
import subprocess
import time
import tty

from screens import publish

TIMEOUT = 15
ANSI = re.compile(rb"\x1b\[[0-9;]*[A-Za-z]")
BACKDROP = bytes((12, 13, 17))
# QEMU queues only a few PS/2 packets and keeps any remainder for the next
# input event, so pointer motion is sent in steps one packet can carry.
MOUSE_STEP = 100


def read_available(fd, deadline):
    remaining = deadline - time.monotonic()
    if remaining <= 0 or not select.select([fd], [], [], remaining)[0]:
        raise TimeoutError("timed out waiting for QEMU")
    data = os.read(fd, 8192)
    if not data:
        raise EOFError("QEMU disconnected")
    return data


class Guest:
    def __init__(self, command, folder):
        self.folder = folder
        self.tail = bytearray()
        self.serial_log = bytearray()
        self.process = subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE)
        self.port = None

    def connect(self):
        assert "QMP" in self.message(time.monotonic() + TIMEOUT)
        self.qmp("qmp_capabilities")
        serial = next(c["filename"] for c in self.qmp("query-chardev") if c["label"] == "serial0")
        assert serial.startswith("pty:"), serial
        self.port = os.open(serial.removeprefix("pty:"), os.O_RDWR | os.O_NOCTTY)
        tty.setraw(self.port)
        self.qmp("cont")

    def message(self, deadline):
        while True:
            while b"\n" not in self.tail:
                self.tail.extend(read_available(self.process.stdout.fileno(), deadline))
            line, _, rest = self.tail.partition(b"\n")
            self.tail = bytearray(rest)
            if not line.startswith(b"char device redirected to "):
                return json.loads(line)

    def qmp(self, name, **arguments):
        message = json.dumps({"execute": name, "arguments": arguments}).encode() + b"\n"
        self.process.stdin.write(message)
        self.process.stdin.flush()
        deadline = time.monotonic() + TIMEOUT
        while True:
            response = self.message(deadline)
            if "return" in response:
                return response["return"]
            if "error" in response:
                raise RuntimeError(f"QMP {name}: {response['error']}")

    def wait_for(self, needle, after=None, timeout=TIMEOUT):
        mark = len(self.serial_log) if after is None else after
        deadline = time.monotonic() + timeout
        try:
            while needle not in ANSI.sub(b"", self.serial_log[mark:]):
                self.serial_log.extend(read_available(self.port, deadline))
                if len(self.serial_log) >= 128 * 1024:
                    raise RuntimeError("console transcript exceeded the test limit")
        except (TimeoutError, EOFError) as error:
            raise RuntimeError(f"waiting for {needle!r}: {error}") from error

    def ps2(self, text):
        for char in text:
            key = {
                " ": "spc", "\n": "ret", "\t": "tab", "-": "minus",
                ".": "dot", "/": "slash", ":": "shift-semicolon",
            }.get(char, char)
            self.key(key)

    def key(self, key, delay=0.045, hold=25):
        message = self.qmp("human-monitor-command", **{"command-line": f"sendkey {key} {hold}"})
        if message:
            raise RuntimeError(message)
        time.sleep(delay)

    def mouse(self, dx, dy):
        """Move the PS/2 mouse by (dx, dy) screen pixels."""
        while dx or dy:
            step_x = max(-MOUSE_STEP, min(MOUSE_STEP, dx))
            step_y = max(-MOUSE_STEP, min(MOUSE_STEP, dy))
            self.qmp("input-send-event", events=[
                {"type": "rel", "data": {"axis": "x", "value": step_x}},
                {"type": "rel", "data": {"axis": "y", "value": step_y}},
            ])
            dx -= step_x
            dy -= step_y
            time.sleep(0.05)
        time.sleep(0.1)

    def button(self, down):
        self.qmp("input-send-event", events=[
            {"type": "btn", "data": {"down": down, "button": "left"}},
        ])
        time.sleep(0.1)

    def click(self):
        self.button(True)
        self.button(False)

    def serial(self, text):
        os.write(self.port, text)

    def grab(self, name):
        """Dump the VGA scanout to `name`.ppm and return it."""
        path = self.folder / f"{name}.ppm"
        self.qmp("screendump", filename=str(path), format="ppm")
        data = path.read_bytes()
        assert data.startswith(b"P6\n") and len(data) > 640 * 480 * 3, path
        return data

    def screen(self, name):
        data = self.grab(name)
        publish(name, data)
        return data

    def wait_change(self, name, previous, area, timeout=TIMEOUT, interval=0.5):
        """Poll the scanout until `area` of it differs from the same area of
        `previous` and has stopped changing, then keep it as `name`. Ring-3
        programs print nothing on COM1, so their window is the only sign of
        what they did; the rest of the screen is left out because the Dock
        clock changes on its own."""
        deadline = time.monotonic() + timeout
        before = crop(previous, area)
        while True:
            data = self.grab(name)
            if crop(data, area) != before:
                break
            if time.monotonic() >= deadline:
                raise RuntimeError(f"waiting for the window to change for {name!r}: timed out after {timeout} s")
            time.sleep(interval)
        # A dump can land in the middle of a redraw: take the first picture
        # that two dumps in a row agree on, or the last one if it never rests.
        for _ in range(6):
            time.sleep(interval)
            again = self.grab(name)
            if crop(again, area) == crop(data, area):
                break
            data = again
        publish(name, data)
        return data

    def close(self):
        if self.port is not None:
            (self.folder / "serial.log").write_bytes(self.serial_log)
            os.close(self.port)
        if self.process.poll() is None:
            self.process.terminate()
            try:
                self.process.wait(timeout=2)
            except subprocess.TimeoutExpired:
                self.process.kill()
                self.process.wait()


def graphical(guest, resolution):
    guest.wait_for(b"SLC VIDEO " + resolution.encode(), 0)
    home = guest.screen("console")
    pixels = home.split(b"\n", 3)[3]
    background_fraction = pixels.count(BACKDROP) * 3 / len(pixels)
    assert background_fraction > 0.93, f"idle framebuffer background is {background_fraction:.3%}"
    time.sleep(0.1)
    assert home == guest.screen("idle-settled"), "idle display was still changing"

    guest.ps2("sy\t")
    start = len(guest.serial_log)
    guest.key("ret", delay=0)
    guest.wait_for(b"SYSTEM OVERVIEW", start)
    system = guest.screen("sysinfo")
    assert home != system
    time.sleep(0.2)
    assert system == guest.screen("sysinfo-stable"), "view changed without input"
    guest.key("esc")

    start = len(guest.serial_log)
    guest.key("ctrl-p")
    guest.wait_for(b"[command reference]", start)
    guest.ps2("mmap")
    time.sleep(0.06)
    assert home != guest.screen("palette")
    start = len(guest.serial_log)
    guest.key("ret")
    guest.wait_for(b"slc> memmap ", start)
    start = len(guest.serial_log)
    guest.key("ret")
    guest.wait_for(b"PHYSICAL MEMORY MAP", start)
    guest.wait_for(b"END (EXCLUSIVE)", start)
    guest.screen("memmap")
    guest.key("esc")

    start = len(guest.serial_log)
    guest.ps2("help memory\n")
    guest.wait_for(b"[command reference: memory]", start)
    guest.wait_for(b"Summarize the firmware memory map", start)
    assert home != guest.screen("help")
    guest.key("esc")

    start = len(guest.serial_log)
    guest.ps2("echo guest-input\n")
    guest.wait_for(b"\r\nguest-input\r\n", start)
    assert home != guest.screen("output")

    start = len(guest.serial_log)
    guest.key("up")
    guest.key("home")
    guest.key("end")
    guest.key("backspace")
    guest.ps2("t\n")
    guest.wait_for(b"\r\nguest-input\r\n", start)

    # Readline word motion and erasure on the PS/2 keyboard.
    start = len(guest.serial_log)
    guest.ps2("echo alpha beta")
    guest.key("ctrl-left")
    guest.key("ctrl-w")
    guest.key("ctrl-e")
    guest.ps2(" gamma delta")
    guest.key("ctrl-a")
    guest.key("ctrl-right")
    guest.key("ctrl-right")
    guest.key("ctrl-right")
    guest.key("ctrl-k")
    guest.key("ret")
    guest.wait_for(b"\r\nbeta gamma\r\n", start)

    start = len(guest.serial_log)
    guest.ps2("metrics\n")
    guest.wait_for(b"First frame:", start)

    start = len(guest.serial_log)
    guest.ps2("theme ember\n")
    guest.wait_for(b"Theme set to ember.", start)
    decorated = guest.screen("ember")
    assert decorated != home

    start = len(guest.serial_log)
    guest.ps2("zoom 2\n")
    guest.wait_for(b"Text scale set to 2.", start)
    guest.screen("zoom")
    start = len(guest.serial_log)
    guest.ps2("clear\n")
    guest.wait_for(b"Activity cleared", start)
    assert decorated != guest.screen("cleared")

    guest.ps2("ca")
    time.sleep(0.06)
    guest.screen("suggestion")
    guest.key("right")
    start = len(guest.serial_log)
    guest.ps2(" 6")
    guest.key("shift-equal")
    guest.ps2("7\n")
    guest.wait_for(b"= 13", start)
    guest.screen("calculator")

    start = len(guest.serial_log)
    guest.key("ctrl-r")
    guest.wait_for(b"[command history]", start)
    guest.ps2("guest-input")
    time.sleep(0.06)
    guest.screen("history")
    start = len(guest.serial_log)
    guest.key("ret")
    guest.wait_for(b"slc> echo guest-input", start)
    start = len(guest.serial_log)
    guest.key("ret")
    guest.wait_for(b"\r\nguest-input\r\n", start)


def recovery(guest):
    guest.wait_for(b"SLC READY serial", 0)
    for command, marker in [
        (b"sysinfo\r", b"SYSTEM OVERVIEW"),
        (b"\x1dhelp cpu\r", b"Read processor information"),
        (b"\x1dfoo\r", b"slc: foo: command not found"),
        (b"echo recovery\r", b"\r\nrecovery\r\n"),
        (b"base 0xff\r", b"bin  0b11111111"),
        (b"\x12recovery\r", b"slc> echo recovery"),
        (b"\r", b"\r\nrecovery\r\n"),
        # Modified arrows are word motions, and no sequence leaks text.
        (b"echo one two\x1b[1;5D\x17\x1b[1;2C\x1b[?25h\x05 three\x1bb\x0b\r", b"\r\ntwo\r\n"),
        (b"echo five six\x01\x1b[1;3C\x1bf\x1b\x7f\r", b"\r\nsix\r\n"),
        # Tab completion ignores case, as command lookup does.
        (b"SYS\t\r", b"SYSTEM OVERVIEW"),
        (b"\x1dclear\r", b"Activity cleared"),
    ]:
        start = len(guest.serial_log)
        guest.serial(command)
        guest.wait_for(marker, start)


def desktop(guest, resolution):
    """Drive the desktop with the real PS/2 keyboard and mouse and COM1.

    Pointer targets follow the 1024x768 layout: the launcher button at
    (4, 4, 116, 26), launcher entries 24 px apart from y 36 starting at
    x 32, and About centred in the area below the Dock at (302, 256).
    """
    # GRUB also loads the 28 MB WAD from the CD, which takes a while in TCG.
    guest.wait_for(b"SLC DESKTOP READY " + resolution.encode() + b" pointer ps2", 0, timeout=90)
    home = guest.screen("desktop")
    pixels = home.split(b"\n", 3)[3]
    console_fraction = pixels.count(BACKDROP) * 3 / len(pixels)
    assert console_fraction < 0.05, f"the console backdrop covers {console_fraction:.3%}"

    # COM1 still drives the Terminal and mirrors its output.
    start = len(guest.serial_log)
    guest.serial(b"echo desk\r")
    guest.wait_for(b"\r\ndesk\r\n", start)

    # PS/2 keys reach the focused window.
    start = len(guest.serial_log)
    guest.ps2("echo typed\n")
    guest.wait_for(b"\r\ntyped\r\n", start)
    assert home != guest.screen("terminal"), "the Terminal window did not redraw"

    programs(guest)

    # Ctrl+Esc opens the launcher and the keyboard picks System Monitor.
    start = len(guest.serial_log)
    guest.key("ctrl-esc")
    guest.wait_for(b"SLC DESKTOP menu open", start)
    guest.screen("launcher")
    guest.key("down")
    start = len(guest.serial_log)
    guest.key("ret")
    # System Monitor is /bin/monitor: a program window opens.
    guest.wait_for(b"SLC DESKTOP open program", start)
    guest.screen("monitor")

    # Alt+Tab brings the Terminal forward again.
    start = len(guest.serial_log)
    guest.key("alt-tab")
    guest.wait_for(b"SLC DESKTOP focus terminal", start)

    # Park the pointer in the top-left corner, then click the launcher
    # and its About entry, the sixth.
    guest.mouse(-1100, -800)
    guest.mouse(20, 14)
    start = len(guest.serial_log)
    guest.click()
    guest.wait_for(b"SLC DESKTOP menu open", start)
    guest.mouse(40, 156)
    start = len(guest.serial_log)
    guest.click()
    # About is /bin/about; its frame keeps the old 420 x 290 size.
    guest.wait_for(b"SLC DESKTOP open program", start)
    about = guest.screen("about")

    # About is the second program window (System Monitor holds the
    # first), so it cascades 28 px from (302, 256) to (330, 284). Drag it
    # by its title bar from (478, 298) to (598, 378), which moves its
    # frame to (450, 364).
    guest.mouse(418, 128)
    guest.button(True)
    guest.mouse(120, 80)
    guest.button(False)
    assert about != guest.screen("dragged"), "dragging did not move the window"

    # About is a program window, and program windows do not resize, so
    # there is no zoom step. Its close box is at (457, 371, 16, 16).
    guest.mouse(-134, 0)
    start = len(guest.serial_log)
    guest.click()
    guest.wait_for(b"SLC DESKTOP close program", start)
    guest.screen("closed")

    # Open the accessories from the launcher and use the Calculator.
    for downs, name in [(2, b"calculator"), (3, b"clock"), (4, b"appearance")]:
        start = len(guest.serial_log)
        guest.key("ctrl-esc")
        guest.wait_for(b"SLC DESKTOP menu open", start)
        for _ in range(downs):
            guest.key("down")
        start = len(guest.serial_log)
        guest.key("ret")
        # Clock and Calculator are /bin/clock and /bin/calc: a program
        # window opens for each.
        guest.wait_for(b"SLC DESKTOP open " + (b"program" if name in (b"clock", b"calculator") else name), start)
        if name == b"calculator":
            guest.ps2("6")
            guest.key("shift-8")
            guest.ps2("7\n")
    time.sleep(0.3)
    guest.screen("showcase")

    start = len(guest.serial_log)
    guest.key("ctrl-esc")
    guest.wait_for(b"SLC DESKTOP menu open", start)
    guest.screen("menu")
    start = len(guest.serial_log)
    guest.key("esc")
    guest.wait_for(b"SLC DESKTOP menu closed", start)

    doom(guest)
    wander(guest)

    start = len(guest.serial_log)
    guest.serial(b"echo after\r")
    guest.wait_for(b"\r\nafter\r\n", start)


def programs(guest):
    """Ring-3 programs from the Terminal (over COM1): output, a crash the
    system survives, a file written by a program and a pipe between two
    programs running at once. Each command waits for the one before it
    to end, or its line would go to that program's input."""
    def run(command, needle, timeout=TIMEOUT):
        start = len(guest.serial_log)
        guest.serial(command + b"\r")
        guest.wait_for(needle, start, timeout=timeout)
        time.sleep(1.0)

    run(b"hello", b"Hello from ring 3.")
    run(b"crash null", b"crash: ")
    run(b"echo alive", b"\r\nalive\r\n")
    run(b"/bin/cp README.TXT ci-copy.txt", b"\r\n")
    run(b"/bin/cat ci-copy.txt | /bin/wc", b"     11      70     462")
    # x87/SSE in ring 3: the same value the host computes.
    run(b"/bin/fpu 20000", b"fpu 20000: ok 11.455648328", timeout=max(TIMEOUT, 60))
    guest.screen("programs")

    # A program with its own window: calc draws it, takes keys, and ends
    # when the window closes (Alt+F4).
    run(b"/bin/calc &", b"SLC DESKTOP open program")
    guest.ps2("12\n")
    time.sleep(1.0)
    guest.screen("calc")
    start = len(guest.serial_log)
    guest.key("alt-f4")
    guest.wait_for(b"SLC DESKTOP close program", start)
    time.sleep(1.0)
    # A program that faults with a window open: the window goes, the
    # desktop stays.
    start = len(guest.serial_log)
    guest.serial(b"crash win\r")
    guest.wait_for(b"SLC DESKTOP open program", start)
    guest.wait_for(b"SLC DESKTOP close program", start)
    time.sleep(1.0)
    run(b"echo alive", b"\r\nalive\r\n")
    # A program starting programs: /bin/sh spawns echo and waits for it.
    guest.serial(b"/bin/sh\r")
    time.sleep(2.0)
    # The child's line follows sh's "$ " prompt (no newline) on one line.
    run(b"echo from sh", b"$ from sh\r\n")
    # sh joins its children with a kernel pipe.
    run(b"echo ci pipe | upper", b"$ CI PIPE\r\n")
    run(b"exit", b"exit\r\n")
    run(b"echo after sh", b"\r\nafter sh\r\n")


def crop(ppm, area):
    """The pixels of the screenshot inside `area`, an (x, y, width, height)
    rectangle."""
    _, size, _, pixels = ppm.split(b"\n", 3)
    width = int(size.split()[0])
    x, y, w, h = area
    return b"".join(pixels[(row * width + x) * 3:(row * width + x + w) * 3] for row in range(y, y + h))


def count(ppm, colour, area):
    """How many pixels inside `area` of the screenshot are exactly `colour`."""
    pixels = crop(ppm, area)
    return sum(1 for i in range(0, len(pixels), 3) if pixels[i:i + 3] == colour)


def launch(guest, downs):
    """Start the launcher entry `downs` rows below the first; the caller
    waits from the returned transcript position."""
    start = len(guest.serial_log)
    guest.key("ctrl-esc")
    guest.wait_for(b"SLC DESKTOP menu open", start)
    for _ in range(downs):
        guest.key("down")
    start = len(guest.serial_log)
    guest.key("ret")
    return start


# Where the two windows' contents are at 1024x768 at this point of the
# walk, measured on the screenshots of CI runs 47700145499 and 47700148574:
# DOOM is 640 x 400 and Wander 760 x 520 (W and H in user/bin/doom.rs and
# user/bin/wander.rs). The pointer rests inside both and is not moved.
DOOM_AREA = (276, 296, 640, 400)
WANDER_AREA = (216, 236, 760, 520)
# Both programs draw their error text in this colour (0xfda4af: ERR in
# user/bin/wander.rs, the "No WAD found" line in user/bin/doom.rs).
ERROR_INK = bytes((0xfd, 0xa4, 0xaf))


def wander(guest):
    """Open Wander from the launcher and load real pages over QEMU's user
    network. Whether a live fetch succeeds depends on the runner's internet,
    so that is printed, not asserted; that it ends, either way, is asserted.

    /bin/wander is a ring-3 program: the desktop reports its window as
    `program` and it writes nothing to COM1, so each step is checked by its
    window changing."""
    before = guest.screen("wander-before")
    start = launch(guest, 7)
    guest.wait_for(b"SLC DESKTOP open program", start)
    page = guest.wait_change("wander-home", before, WANDER_AREA, timeout=30)
    for name, url in [("wander-http", "http://example.com/"), ("wander-https", "https://example.com/")]:
        # `l` puts the caret in the address bar, which still holds the last
        # address: erase it, then type the new one.
        guest.key("l")
        for _ in range(24):
            guest.key("backspace")
        guest.ps2(url)
        time.sleep(0.5)
        typed = guest.screen(name + "-typed")
        assert crop(typed, WANDER_AREA) != crop(page, WANDER_AREA), f"typing {url} did not change Wander's window"
        guest.key("ret")
        # Wander redraws only when the fetch returns, with "Loaded" or
        # "Fetch failed" in its status line.
        page = guest.wait_change(name, typed, WANDER_AREA, timeout=120)
        failed = count(page, ERROR_INK, WANDER_AREA)
        print(f"live {name}: {'fetch failed' if failed else 'loaded'} ({failed} error-coloured pixels)", flush=True)
    start = len(guest.serial_log)
    guest.key("alt-f4")
    guest.wait_for(b"SLC DESKTOP close program", start)
    guest.wait_change("wander-closed", page, WANDER_AREA)


def doom(guest):
    """Open DOOM from the launcher, start E1M1, walk, show the automap.

    /bin/doom is a ring-3 program: the desktop reports its window as
    `program` and it writes nothing to COM1, so each step is checked by its
    window changing."""
    before = guest.screen("doom-before")
    start = launch(guest, 6)
    guest.wait_for(b"SLC DESKTOP open program", start)
    # The window says it is loading the WAD, then shows the title; the WAD
    # is 28 MB, so allow the load some time before looking.
    guest.wait_change("doom-loading", before, DOOM_AREA, timeout=30)
    time.sleep(5.0)
    title = guest.screen("doom-title")
    assert not count(title, ERROR_INK, DOOM_AREA), "DOOM shows an error instead of its title (see doom-title.ppm)"
    guest.key("ret")
    try:
        level = guest.wait_change("doom-e1m1", title, DOOM_AREA, timeout=30)
    except RuntimeError as error:
        raise AssertionError("starting E1M1 did not change the picture") from error
    for _ in range(4):
        guest.key("w", delay=0.2)
    guest.key("a", delay=0.3)
    walked = guest.screen("doom-walk")
    assert crop(walked, DOOM_AREA) != crop(level, DOOM_AREA), "walking did not change the view"
    guest.key("tab", delay=0.5)
    automap = guest.screen("doom-automap")
    assert crop(automap, DOOM_AREA) != crop(walked, DOOM_AREA), "the automap did not change the view"
    guest.key("tab", delay=0.2)
    last = guest.grab("doom-last")
    start = len(guest.serial_log)
    guest.key("alt-f4")
    guest.wait_for(b"SLC DESKTOP close program", start)
    guest.wait_change("doom-closed", last, DOOM_AREA)


# Serial lines each fatal fault must produce, in order.
FAULTS = {
    "null": [b"CPU EXCEPTION #PF page fault (vector 14)", b"null pointer guard"],
    "ud": [b"CPU EXCEPTION #UD invalid opcode (vector 6)"],
    "de": [b"CPU EXCEPTION #DE divide error (vector 0)"],
    "gp": [b"CPU EXCEPTION #GP general protection (vector 13)"],
    "stack": [b"CPU EXCEPTION #DF double fault (vector 8)", b"kernel stack guard (stack overflow)"],
}
CRASH_BACKDROP = bytes((38, 12, 16))


# What /bin/bench prints (user/bin/bench.rs), and the colour of its frame.
BENCH_LINES = (
    rb"getpid \d+ cycles/call, seek \d+ cycles/call",
    rb"bench time: 1000 calls, \d+ cycles, \d+ cycles/call, \d+ ms",
    rb"bench frame: (\d+) rows of (\d+) px, \d+ cycles, \d+ cycles/row, \d+ ms",
)
BENCH_INK = bytes((0x33, 0x66, 0x99))


def bench(guest, resolution):
    """Print what system calls cost from ring 3: 1,000 TIME calls and one
    frame sent a row at a time with FB_BLIT. /bin/bench writes its figures
    in the first Terminal, which COM1 mirrors. The frame draws over the
    desktop, so this is a boot of its own."""
    width, height = (int(n) for n in resolution.split("x")[:2])
    guest.wait_for(b"SLC DESKTOP READY " + resolution.encode() + b" pointer ps2", 0, timeout=90)
    start = len(guest.serial_log)
    guest.serial(b"/bin/bench frame\r")
    guest.wait_for(b"bench frame: ", start, timeout=120)
    guest.wait_for(b"\r\n", guest.serial_log.index(b"bench frame: ", start))
    text = ANSI.sub(b"", guest.serial_log[start:])
    figures = [re.search(rb"^" + line + rb"\r$", text, re.M) for line in BENCH_LINES]
    assert all(figures), f"bench printed {text!r}"
    assert (int(figures[2][1]), int(figures[2][2])) == (height, width), figures[2][0]
    for line in figures:
        print("BENCH: " + line[0].decode().strip(), flush=True)
    # The frame reached the display: the desktop repaints only what changes
    # (at most the Terminal, as the figures arrive), so the rest keeps it.
    pixels = guest.grab("bench-frame").split(b"\n", 3)[3]
    covered = sum(1 for i in range(0, len(pixels), 3) if pixels[i:i + 3] == BENCH_INK) * 3 / len(pixels)
    assert covered > 0.25, f"the frame covers {covered:.3%} of the display"
    # The system is still there after 768 unowned writes to the display.
    start = len(guest.serial_log)
    guest.serial(b"echo after bench\r")
    guest.wait_for(b"\r\nafter bench\r\n", start)
    assert guest.process.poll() is None, "QEMU exited during the benchmark"


def fault(guest, kind, resolution):
    guest.wait_for(b"SYLLASLOPOS: exceptions armed, ", 0)
    if resolution:
        guest.wait_for(b"SLC VIDEO " + resolution.encode(), 0)
    guest.wait_for(b"SLC READY", 0)
    start = len(guest.serial_log)
    send = guest.ps2 if resolution else (lambda text: guest.serial(text.replace("\n", "\r").encode()))
    send("fault int3\n")
    guest.wait_for(b"Breakpoint handled; execution resumed.", start)
    start = len(guest.serial_log)
    send(f"fault {kind}\n")
    for marker in FAULTS[kind] + [b"SYLLASLOPOS: halted"]:
        guest.wait_for(marker, start)
    # A broken handler would triple fault, which ends QEMU under -no-reboot.
    time.sleep(0.3)
    assert guest.process.poll() is None, "QEMU exited: the crash path reset the machine"
    if resolution:
        pixels = guest.screen(f"crash-{kind}").split(b"\n", 3)[3]
        fraction = pixels.count(CRASH_BACKDROP) * 3 / len(pixels)
        assert fraction > 0.8, f"crash screen background is {fraction:.3%}"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", required=True, type=Path)
    parser.add_argument("--iso", required=True, type=Path)
    parser.add_argument("--resolution")
    parser.add_argument("--fault", choices=sorted(FAULTS))
    parser.add_argument("--desktop", action="store_true", help="drive the windowed desktop")
    parser.add_argument("--bench", action="store_true", help="print system call timings from /bin/bench on the desktop image")
    parser.add_argument("--disk", type=Path, help="FAT32 data disk (with /bin), attached read-only to the image")
    parser.add_argument("--qemu", nargs=argparse.REMAINDER, required=True)
    options = parser.parse_args()
    folder = options.output.resolve()
    folder.mkdir(parents=True, exist_ok=True)
    command = options.qemu + [
        "-machine", "pc-i440fx-7.2", "-accel", "tcg", "-cpu", "qemu64", "-m", "128M",
        "-boot", "d", "-cdrom", str(options.iso.resolve()),
        # The desktop check loads live pages in Wander; the others need no card.
        "-nic", "user,model=e1000" if options.desktop else "none", "-no-reboot",
        "-display", "none", "-monitor", "none", "-serial", "pty", "-qmp", "stdio", "-S",
    ]
    if options.disk:
        # snapshot=on: the guest may write (programs make files) without
        # touching the image the build made.
        command += ["-drive", f"file={options.disk.resolve()},format=raw,if=ide,index=0,snapshot=on"]
    print(shlex.join(command), flush=True)
    guest = Guest(command, folder)
    try:
        guest.connect()
        guest.wait_for(b"SYLLASLOPOS: x86_64 kernel entry ok", 0, timeout=90 if options.desktop or options.bench else TIMEOUT)
        if options.fault:
            fault(guest, options.fault, options.resolution)
            print(f"PASS: fault {options.fault} reported" + (f" on VGA {options.resolution}" if options.resolution else " on COM1"))
        elif options.bench:
            resolution = options.resolution or "1024x768x32"
            bench(guest, resolution)
            print(f"PASS: system call timings at {resolution}")
        elif options.desktop:
            resolution = options.resolution or "1024x768x32"
            desktop(guest, resolution)
            print(f"PASS: desktop pointer, windows and dock at {resolution}")
        elif options.resolution:
            graphical(guest, options.resolution)
            print(f"PASS: PS/2 and VGA {options.resolution}")
        else:
            recovery(guest)
            print("PASS: COM1 recovery")
        return 0
    finally:
        guest.close()


if __name__ == "__main__":
    raise SystemExit(main())
