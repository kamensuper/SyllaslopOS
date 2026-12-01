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

    def screen(self, name):
        path = self.folder / f"{name}.ppm"
        self.qmp("screendump", filename=str(path), format="ppm")
        data = path.read_bytes()
        assert data.startswith(b"P6\n") and len(data) > 640 * 480 * 3, path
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
    guest.wait_for(b"SLC DESKTOP open monitor", start)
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
    guest.wait_for(b"SLC DESKTOP open about", start)
    about = guest.screen("about")

    # Drag About by its title bar from (450, 270) to (570, 350), which
    # moves its frame from (302, 256) to (422, 336).
    guest.mouse(390, 100)
    guest.button(True)
    guest.mouse(120, 80)
    guest.button(False)
    assert about != guest.screen("dragged"), "dragging did not move the window"

    # The zoom button at the right end of the title bar fills the area
    # below the Dock, and pressed again restores the frame.
    guest.mouse(257, 0)
    start = len(guest.serial_log)
    guest.click()
    guest.wait_for(b"SLC DESKTOP zoom about", start)
    guest.screen("zoomed")
    guest.mouse(182, -301)
    start = len(guest.serial_log)
    guest.click()
    guest.wait_for(b"SLC DESKTOP zoom about", start)

    # Its close box is at (429, 343, 16, 16).
    guest.mouse(-573, 301)
    start = len(guest.serial_log)
    guest.click()
    guest.wait_for(b"SLC DESKTOP close about", start)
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


def wander(guest):
    """Open Wander from the launcher and load real pages over QEMU's user
    network. The live fetches depend on the runner's internet, so their
    results are printed, not asserted."""
    start = len(guest.serial_log)
    guest.key("ctrl-esc")
    guest.wait_for(b"SLC DESKTOP menu open", start)
    for _ in range(7):
        guest.key("down")
    start = len(guest.serial_log)
    guest.key("ret")
    guest.wait_for(b"SLC DESKTOP open browser", start)
    guest.wait_for(b"SLC DESKTOP wander done about:home", start, timeout=30)
    for name, url in [("wander-http", "http://example.com/"), ("wander-https", "https://example.com/")]:
        start = len(guest.serial_log)
        guest.key("tab")
        guest.ps2(url + "\n")
        try:
            guest.wait_for(b"SLC DESKTOP wander ", start, timeout=120)
            time.sleep(0.3)
            text = ANSI.sub(b"", guest.serial_log[start:]).decode("ascii", "replace")
            line = next(l for l in text.splitlines() if "SLC DESKTOP wander " in l)
            print(f"live {name}: {line.split('SLC DESKTOP wander ', 1)[1]}", flush=True)
        except RuntimeError as error:
            print(f"live {name}: no result ({error})", flush=True)
        guest.screen(name)
    start = len(guest.serial_log)
    guest.key("alt-f4")
    guest.wait_for(b"SLC DESKTOP close browser", start)


def doom(guest):
    """Open DOOM from the launcher, start E1M1, walk, show the automap."""
    start = len(guest.serial_log)
    guest.key("ctrl-esc")
    guest.wait_for(b"SLC DESKTOP menu open", start)
    for _ in range(6):
        guest.key("down")
    start = len(guest.serial_log)
    guest.key("ret")
    guest.wait_for(b"SLC DESKTOP open doom", start)
    time.sleep(0.5)
    title = guest.screen("doom-title")
    if b"SYLLASLOPOS: doom ready" in guest.serial_log:
        start = len(guest.serial_log)
        guest.key("ret")
        guest.wait_for(b"SLC DESKTOP doom E1M1", start, timeout=30)
        time.sleep(1.5)
        level = guest.screen("doom-e1m1")
        assert level != title, "starting E1M1 did not change the picture"
        guest.key("up", delay=0.3, hold=700)
        guest.key("left", delay=0.3, hold=300)
        walked = guest.screen("doom-walk")
        assert walked != level, "walking did not change the view"
        guest.key("tab", delay=0.5)
        guest.screen("doom-automap")
        guest.key("tab", delay=0.2)
    else:
        print("note: no WAD in the image; checked DOOM's explanation only")
    start = len(guest.serial_log)
    guest.key("alt-f4")
    guest.wait_for(b"SLC DESKTOP close doom", start)


# Serial lines each fatal fault must produce, in order.
FAULTS = {
    "null": [b"CPU EXCEPTION #PF page fault (vector 14)", b"null pointer guard"],
    "ud": [b"CPU EXCEPTION #UD invalid opcode (vector 6)"],
    "de": [b"CPU EXCEPTION #DE divide error (vector 0)"],
    "gp": [b"CPU EXCEPTION #GP general protection (vector 13)"],
    "stack": [b"CPU EXCEPTION #DF double fault (vector 8)", b"kernel stack guard (stack overflow)"],
}
CRASH_BACKDROP = bytes((38, 12, 16))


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
        guest.wait_for(b"SYLLASLOPOS: x86_64 kernel entry ok", 0, timeout=90 if options.desktop else TIMEOUT)
        if options.fault:
            fault(guest, options.fault, options.resolution)
            print(f"PASS: fault {options.fault} reported" + (f" on VGA {options.resolution}" if options.resolution else " on COM1"))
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
