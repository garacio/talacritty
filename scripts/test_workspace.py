#!/usr/bin/env python3
"""Exercise real tabs, PTYs, input routing and splits in an isolated Xvfb session."""

import argparse
import ctypes
import json
import os
from pathlib import Path
import re
import select
import signal
import subprocess
import sys
import termios
import time
import tty


def probe(directory):
    """A deterministic terminal child; no user's shell startup files are executed."""
    pid = os.getpid()
    path = directory / f"session-{pid}.json"
    state = {"pid": pid, "input": "", "sizes": []}
    terminal_commands = {
        "KEY_PROTOCOL_ON": b"\x1b[>1u",
        "KEY_PROTOCOL_OFF": b"\x1b[<u",
        "REPORT_MOUSE_ON": b"\x1b[?1000h\x1b[?1006h",
        "REPORT_MOUSE_OFF": b"\x1b[?1000l\x1b[?1006l",
    }

    def save():
        temporary = path.with_suffix(".tmp")
        temporary.write_text(json.dumps(state))
        temporary.replace(path)

    def resize(_signum=None, _frame=None):
        size = os.get_terminal_size()
        state["sizes"].append([size.columns, size.lines])
        save()

    def query(_signum, _frame):
        os.write(1, f"\x1b]2;hidden-{pid}\x07\x1b[18t".encode())

    def duplicate_title(_signum, _frame):
        os.write(1, b"\x1b]2;Alacritty@CachyOS\x07shared title\r\n")

    def underlines(_signum, _frame):
        # Draw the same three colored patterns on blank cells while preserving the cursor.
        patterns = b"".join(
            f"\x1b[{2 + style};2H\x1b[4:{style}m\x1b[58;2;255;0;255m".encode()
            + b" " * 16 + b"\x1b[0m"
            for style in (3, 4, 5)
        )
        os.write(1, b"\x1b7" + patterns + b"\x1b8")

    original = termios.tcgetattr(0)
    tty.setraw(0)
    signal.signal(signal.SIGWINCH, resize)
    signal.signal(signal.SIGUSR1, query)
    signal.signal(signal.SIGUSR2, duplicate_title)
    signal.signal(signal.SIGURG, underlines)
    resize()
    os.write(1, f"\x1b]2;session-{pid}\x07\x1b[32mSession {pid}\x1b[0m\r\n".encode())
    try:
        while True:
            data = os.read(0, 4096)
            if not data:
                break
            state["input"] += data.decode("utf-8", errors="backslashreplace")
            save()
            os.write(1, data.replace(b"\r", b"\r\n"))
            for marker, sequence in terminal_commands.items():
                if state["input"].endswith(marker):
                    os.write(1, sequence + b"\x1b[5n")
                    break
    finally:
        termios.tcsetattr(0, termios.TCSANOW, original)


def wait_for(description, predicate, timeout=10):
    print(f"WAIT: {description}", flush=True)
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        value = predicate()
        if value:
            return value
        time.sleep(0.05)
    raise AssertionError(f"Timed out after {timeout}s: {description}")


def close_window(display_name, window):
    """Send the same WM_DELETE_WINDOW client message as a window manager."""
    class ClientMessage(ctypes.Structure):
        _fields_ = [("type", ctypes.c_int), ("serial", ctypes.c_ulong),
            ("send_event", ctypes.c_int), ("display", ctypes.c_void_p),
            ("window", ctypes.c_ulong), ("message_type", ctypes.c_ulong),
            ("format", ctypes.c_int), ("data", ctypes.c_long * 5)]

    class XEvent(ctypes.Union):
        _fields_ = [("client", ClientMessage), ("padding", ctypes.c_long * 24)]

    x11 = ctypes.CDLL("libX11.so.6")
    x11.XOpenDisplay.argtypes = [ctypes.c_char_p]
    x11.XOpenDisplay.restype = ctypes.c_void_p
    x11.XInternAtom.argtypes = [ctypes.c_void_p, ctypes.c_char_p, ctypes.c_int]
    x11.XInternAtom.restype = ctypes.c_ulong
    x11.XSendEvent.argtypes = [ctypes.c_void_p, ctypes.c_ulong, ctypes.c_int, ctypes.c_long, ctypes.POINTER(XEvent)]
    x11.XFlush.argtypes = [ctypes.c_void_p]
    x11.XCloseDisplay.argtypes = [ctypes.c_void_p]
    display = x11.XOpenDisplay(display_name.encode())
    assert display, "Could not open test display to send WM_DELETE_WINDOW"
    try:
        event = XEvent()
        event.client.type = 33
        event.client.display = display
        event.client.window = int(window)
        event.client.message_type = x11.XInternAtom(display, b"WM_PROTOCOLS", False)
        event.client.format = 32
        event.client.data[0] = x11.XInternAtom(display, b"WM_DELETE_WINDOW", False)
        assert x11.XSendEvent(display, int(window), False, 0, ctypes.byref(event)) != 0
        x11.XFlush(display)
    finally:
        x11.XCloseDisplay(display)


def run(args):
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=False)
    env = os.environ.copy()
    env.pop("WAYLAND_DISPLAY", None)
    env["WINIT_UNIX_BACKEND"] = "x11"
    env["WINIT_X11_SCALE_FACTOR"] = "1"
    env["XMODIFIERS"] = "@im=none"
    env["LIBGL_ALWAYS_SOFTWARE"] = "1"
    config = output / "config.toml"
    config.write_text(
        '[general]\nipc_socket = false\nlive_config_reload = true\n'
        '[window]\ndimensions = { columns = 100, lines = 32 }\n'
        '[terminal.shell]\n'
        f'program = {json.dumps(sys.executable)}\n'
        f'args = {json.dumps([str(Path(__file__).resolve()), "--probe", str(output)])}\n'
        '[font]\nsize = 12.0\n[font.normal]\nfamily = "DejaVu Sans Mono"\n'
        '[keyboard]\nbindings = [\n'
        '  { key = "W", mods = "Alt", chars = "W" },\n'
        '  { key = "Z", mods = "Alt", chars = "Z" },\n'
        '  { key = "Y", mods = "Alt", chars = "Y" },\n'
        '  { key = "E", mods = "Alt", action = "ReceiveChar" },\n'
        '  { key = "Е", mods = "Control|Shift", mode = "Vi", chars = "vi" },\n'
        '  { key = "C", mods = "Super", chars = "physical" },\n'
        '  { key = "С", mods = "Super", chars = "logical" },\n'
        '  { key = "S", mods = "Super", chars = "physical" },\n'
        '  { key = "Ы", mods = "Super", chars = "logical" },\n'
        '  { key = 31, mods = "Super", chars = "scan" },\n'
        ']\n'
    )
    processes = []
    logs = []
    read_fd, write_fd = os.pipe()
    try:
        server_log = (output / "xvfb.log").open("w")
        logs.append(server_log)
        server = subprocess.Popen(
            [str(args.xvfb), "-displayfd", str(write_fd), "-screen", "0", "1280x900x24", "-nolisten", "tcp"],
            pass_fds=(write_fd,), stdout=server_log, stderr=subprocess.STDOUT,
        )
        processes.append(server)
        os.close(write_fd)
        write_fd = None
        if not select.select([read_fd], [], [], 10)[0]:
            raise AssertionError("Xvfb did not allocate a display within 10s")
        display = os.read(read_fd, 64).decode().strip()
        if not display.isdecimal():
            raise AssertionError(f"Invalid Xvfb display number: {display!r}")
        env["DISPLAY"] = f":{display}"
        app_log = (output / "terminal.log").open("w")
        logs.append(app_log)
        app = subprocess.Popen([str(args.binary.resolve()), "--config-file", str(config), "-vv", "--print-events"],
            env=env, cwd=output, stdout=app_log, stderr=subprocess.STDOUT)
        processes.append(app)

        def xdo(*command):
            return subprocess.check_output([str(args.xdotool), *map(str, command)], env=env, text=True).strip()

        def sessions():
            return {int(path.stem.split("-")[1]): json.loads(path.read_text())
                for path in sorted(output.glob("session-*.json"))}

        def count(number):
            def ready():
                if app.poll() is not None:
                    raise AssertionError(f"Terminal exited unexpectedly: {app.returncode}; see {app_log.name}")
                value = sessions()
                return value if len(value) == number else None
            return wait_for(f"{number} PTY children", ready)

        def key(sequence):
            xdo("key", "--clearmodifiers", sequence)

        def layout(name, variant=""):
            subprocess.run(["setxkbmap", "-layout", name, "-variant", variant], env=env, check=True)

        def check_input(pid, expected, *sequences):
            start = len(sessions()[pid]["input"])
            for sequence in sequences:
                key(sequence)
            key("Return")
            wait_for(f"{sequences} sends {expected!r} once",
                     lambda: sessions()[pid]["input"][start:].endswith("\r"))
            received = sessions()[pid]["input"][start:]
            assert received == expected + "\r", (sequences, received)

        def mark(pid, text):
            xdo("type", "--clearmodifiers", "--delay", "1", "--", text)
            wait_for(f"{text!r} delivered to {pid}", lambda: text in sessions()[pid]["input"])
            for other, data in sessions().items():
                if other != pid:
                    assert text not in data["input"], f"Input leaked from {pid} to {other}"

        def terminal_mode(pid, marker):
            status_count = sessions()[pid]["input"].count("\x1b[0n")
            xdo("type", "--clearmodifiers", "--delay", "1", "--", marker)
            wait_for(f"PTY applied {marker}", lambda: sessions()[pid]["input"].count("\x1b[0n") > status_count)

        def ime_count(state):
            return (output / "terminal.log").read_text().count(f"Ime({state})")

        def key_changes_ime(sequence, state):
            before = ime_count(state)
            key(sequence)
            # Give X11 another native event if the queued XIM change hasn't been drained yet.
            xdo("key", "Shift_L")
            wait_for(f"{sequence} produces native Ime({state})", lambda: ime_count(state) > before)

        first = next(iter(count(1)))
        window = xdo("search", "--pid", app.pid).splitlines()[0]
        xdo("windowfocus", "--sync", window)
        # X11 keycodes stay fixed as the layout changes (evdev scancode + 8).
        for name, variant, letter in (("us", "", "w"), ("fr", "", "z"), ("gr", "", "ς"),
                                      ("us", "dvorak", ","), ("ru", "", "ц")):
            layout(name, variant)
            check_input(first, letter + "W", "25", "alt+25")
        check_input(first, "logicalscan", "Super_L+54", "Super_L+39")
        # ReceiveChar (E) and an unbound key (R) must send the original text.
        check_input(first, "\x1bу\x1bк", "alt+26", "alt+27")
        layout("de")
        check_input(first, "zY@", "29", "alt+29", "ISO_Level3_Shift+24")
        layout("us")
        mark(first, "FIRST")
        terminal_mode(first, "KEY_PROTOCOL_ON")
        for sequence, data in (("ctrl+Tab", "\x1b[9;5u"), ("ctrl+Page_Up", "\x1b[5;5~"),
                               ("ctrl+Page_Down", "\x1b[6;5~")):
            key(sequence)
            wait_for(f"{sequence} reaches the single pane", lambda: data in sessions()[first]["input"])
        terminal_mode(first, "KEY_PROTOCOL_OFF")
        layout("ru")
        key("ctrl+shift+28")  # T
        second = next(iter(set(count(2)) - {first}))
        layout("us")
        mark(second, "SECOND")
        key_changes_ime("ctrl+shift+space", "Disabled")
        key_changes_ime("ctrl+Page_Up", "Enabled")
        key_changes_ime("ctrl+Page_Down", "Disabled")
        key_changes_ime("ctrl+shift+space", "Enabled")
        layout("ru")
        key("ctrl+shift+40")  # D
        third = next(iter(set(count(3)) - {first, second}))
        layout("us")
        mark(third, "THIRD")
        key("ctrl+shift+e")
        fourth = next(iter(set(count(4)) - {first, second, third}))
        mark(fourth, "FOURTH")

        def split_sizes():
            data = sessions()
            a, b, c = (data[pid]["sizes"][-1] for pid in (second, third, fourth))
            return a[1] > b[1] and abs(b[1] - c[1]) <= 1 and abs(a[0] - b[0]) <= 1
        wait_for("side-by-side pane and nested vertical split sizes", split_sizes)
        key("ctrl+Page_Up")
        mark(first, "BACK_TO_FIRST")
        os.kill(fourth, signal.SIGUSR1)
        wait_for("hidden PTY receives size-query reply", lambda: "\x1b[8;" in sessions()[fourth]["input"])
        assert "\x1b[8;" not in sessions()[first]["input"]
        assert xdo("getwindowname", window) == f"session-{first}", "Hidden title replaced active title"

        normal_rows = sessions()[first]["sizes"][-1][1]
        layout("ru")
        key("ctrl+shift+41")  # F
        wait_for("search reserves a row in the active pane", lambda: sessions()[first]["sizes"][-1][1] == normal_rows - 1)
        layout("us")
        xdo("type", "--clearmodifiers", "--delay", "1", "--", "FIRST")
        key("ctrl+Page_Down")
        mark(fourth, "BACK_TO_FOURTH")
        assert xdo("getwindowname", window) == f"hidden-{fourth}"
        key("ctrl+Page_Up")
        key("Escape")
        wait_for("search state survives switching and restores the pane height", lambda: sessions()[first]["sizes"][-1][1] == normal_rows)
        assert sessions()[first]["input"].count("FIRST") == 2, "Search text leaked to PTY"
        key("ctrl+Page_Down")
        key("ctrl+Tab")
        mark(second, "NEXT_PANE")

        # Click a different pane and then both tab labels. Mouse coordinates are window-local.
        geometry = dict(line.split("=", 1) for line in xdo("getwindowgeometry", "--shell", window).splitlines())
        width = int(geometry["WIDTH"])
        xdo("mousemove", "--window", window, width * 3 // 4, 70, "click", "1")
        mark(third, "CLICKED_PANE")
        xdo("mousemove", "--window", window, 100, 10, "click", "1")
        mark(first, "CLICKED_TAB")
        xdo("mousemove", "--window", window, width - 10, 10, "click", "1")
        mark(first, "EMPTY_STRIP_KEEPS_FOCUS")
        xdo("mousemove", "--window", window, 300, 10, "click", "1")
        mark(third, "RESTORED_PANE")

        key("ctrl+shift+Tab")
        terminal_mode(second, "REPORT_MOUSE_ON")
        key("ctrl+Tab")
        terminal_mode(third, "REPORT_MOUSE_ON")
        active_input = sessions()[third]["input"]
        xdo("mousemove", "--window", window, width // 4, 120, "click", "4")
        wheel = wait_for("wheel is reported by the pane under the mouse", lambda: re.search(
            r"\x1b\[<64;(\d+);(\d+)M", sessions()[second]["input"]))
        assert min(map(int, wheel.groups())) > 1, "Wheel reported stale coordinates"
        assert sessions()[third]["input"] == active_input, "Wheel reached the focused pane"

        active_offset = len(active_input)
        for x, y in ((100, 13), (100, 36), (width // 2, 120)):
            xdo("mousemove", "--window", window, x, y, "click", "2", "click", "3")
        mark(third, "FOCUS_AFTER_WHEEL_AND_CHROME")
        assert not re.search(r"\x1b\[<[12];\d+;\d+[Mm]", sessions()[third]["input"][active_offset:])

        xdo("mousemove", "--window", window, width * 3 // 4, 120, "mousedown", "3")
        xdo("mousemove", "--window", window, 100, 36, "mouseup", "3")
        wait_for("terminal still gets release if the press started in the pane", lambda: re.search(
            r"\x1b\[<2;\d+;\d+M.*\x1b\[<2;\d+;\d+m", sessions()[third]["input"][active_offset:], re.DOTALL))
        terminal_mode(third, "REPORT_MOUSE_OFF")
        key("ctrl+shift+Tab")
        terminal_mode(second, "REPORT_MOUSE_OFF")
        key("ctrl+Tab")

        previous_sizes = {pid: data["sizes"][-1] for pid, data in sessions().items()}
        config.write_text(config.read_text().replace("size = 12.0", "size = 14.0"))
        wait_for("font config reload resizes every PTY", lambda: all(
            data["sizes"][-1] != previous_sizes[pid] for pid, data in sessions().items()))

        previous_sizes = {pid: data["sizes"][-1] for pid, data in sessions().items()}
        # Resize by more than a cell even after the area is divided between panes.
        xdo("windowsize", "--sync", window, 1121, 647)
        wait_for("all PTYs resized, including hidden tab", lambda: all(
            data["sizes"][-1] != previous_sizes[pid] for pid, data in sessions().items()))

        os.kill(second, signal.SIGURG)
        os.kill(fourth, signal.SIGURG)

        def underline_masks():
            rgb = subprocess.check_output(["import", "-window", window, "-depth", "8", "rgb:-"], env=env)
            assert len(rgb) == 1121 * 647 * 3

            def mask(left, top):
                pixels = set()
                for y in range(30, 250):
                    offset = 3 * ((top + y) * 1121 + left)
                    for x in range(240):
                        r, g, b = rgb[offset + 3 * x:offset + 3 * x + 3]
                        if r > g + 32 and b > g + 32:
                            pixels.add((x, y))
                return pixels

            # The lower right pane is offset along both axes. Both panes are unfocused,
            # so they draw the same colors and can be compared pixel for pixel.
            left, right = mask(0, 48), mask(561, 359)
            rows = {y for _, y in left}
            if len(left) > 50 and sum(y - 1 not in rows for y in rows) == 3 and left == right:
                return left
            return None

        wait_for("curly, dotted and dashed underline patterns match in offset panes", underline_masks)

        def pane_sizes():
            data = sessions()
            return {pid: data[pid]["sizes"][-1] for pid in (second, third, fourth)}

        original = pane_sizes()
        # Grab beside the thin line. The divider must move while the button is still down.
        xdo("mousemove", "--window", window, 563, 140, "mousedown", "1")
        xdo("mousemove", "--window", window, 713, 140)
        wait_for("vertical divider resizes both sides live", lambda: (
            pane_sizes()[second][0] > original[second][0]
            and all(pane_sizes()[pid][0] < original[pid][0] for pid in (third, fourth))))
        xdo("mouseup", "1")
        wider = pane_sizes()
        xdo("mousemove", "--window", window, 900, 336, "mousedown", "1")
        xdo("mousemove", "--window", window, 900, 415, "mouseup", "1")
        wait_for("nested horizontal divider resizes only its own panes", lambda: (
            pane_sizes()[third][1] > wider[third][1] and pane_sizes()[fourth][1] < wider[fourth][1]))
        assert pane_sizes()[second] == wider[second]
        resized = pane_sizes()
        key("ctrl+Page_Up")
        key("ctrl+Page_Down")
        mark(third, "AFTER_DIVIDER_DRAG")
        assert pane_sizes() == resized, "Switching tabs reset the divider positions"

        def pixel(x, y):
            return subprocess.check_output(["import", "-window", window, "-crop", f"1x1+{x}+{y}",
                "-format", "%[pixel:p{0,0}]", "info:"], env=env, text=True)

        for description, x, y in (("tab", 212, 13), ("pane", 698, 36)):
            xdo("mousemove", "--window", window, 900, 120)
            background = pixel(x - 7, y - 5)
            xdo("mousemove", "--window", window, x, y)
            wait_for(f"{description} close button highlights", lambda: pixel(x - 7, y - 5) != background)
            xdo("mousemove", "--window", window, 900, 120)
            wait_for(f"{description} close button clears highlight", lambda: pixel(x - 7, y - 5) == background)

        os.kill(first, signal.SIGUSR2)
        os.kill(third, signal.SIGUSR2)
        wait_for("shared Alacritty title is branded in the window", lambda: xdo("getwindowname", window) == "Talacritty@CachyOS")
        xdo("mousemove", "--window", window, 212, 13)
        time.sleep(0.2)
        subprocess.run(["import", "-window", window, str(output / "tabs-splits.png")], env=env, check=True)
        xdo("mousemove", "--window", window, 900, 415, "mousedown", "1")
        xdo("mousemove", "--window", window, 900, 336, "mouseup", "1")
        xdo("mousemove", "--window", window, 713, 140, "mousedown", "1")
        xdo("mousemove", "--window", window, 563, 140, "mouseup", "1")
        wait_for("returning the dividers restores PTY sizes", lambda: pane_sizes() == original)

        # A failed PTY creation must keep all existing sessions and focus intact.
        working_config = config.read_text()
        invalid_config = working_config.replace(
            f'program = {json.dumps(sys.executable)}', 'program = "/nonexistent/talacritty-test-shell"'
        ).replace("size = 14.0", "size = 15.0")
        old_columns = sessions()[third]["sizes"][-1][0]
        config.write_text(invalid_config)
        wait_for("invalid shell configuration loaded", lambda: sessions()[third]["sizes"][-1][0] != old_columns)
        key("ctrl+shift+t")
        wait_for("PTY creation failure reported", lambda: "operation=create_session" in (output / "terminal.log").read_text())
        assert set(sessions()) == {first, second, third, fourth}, "Failed creation inserted a session"
        mark(third, "SURVIVED_SPAWN_FAILURE")
        config.write_text(working_config)
        wait_for("working shell configuration restored", lambda: sessions()[third]["sizes"][-1][0] == old_columns)
        key("ctrl+l")

        key("ctrl+shift+t")
        fifth = next(iter(set(count(5)) - {first, second, third, fourth}))
        key("ctrl+shift+d")
        sixth = next(iter(set(count(6)) - {first, second, third, fourth, fifth}))
        key("ctrl+Page_Up")
        xdo("mousemove", "--window", window, 660, 13, "click", "1")
        wait_for("background tab close button exits both PTY children", lambda: all(
            not Path(f"/proc/{pid}").exists() for pid in (fifth, sixth)))
        mark(third, "SURVIVED_BACKGROUND_CLOSE_BUTTON")

        xdo("mousemove", "--window", window, 40, 36, "click", "1")
        mark(second, "FOCUSED_BY_PANE_HEADER")
        xdo("mousemove", "--window", window, 548, 36, "click", "1")
        wait_for("pane close button exits only its own child", lambda: not Path(f"/proc/{second}").exists())
        mark(third, "SURVIVED_CLOSE")
        key("ctrl+Page_Up")
        mark(first, "SURVIVED_OTHER_TAB")
        key("ctrl+Page_Down")
        os.kill(first, signal.SIGTERM)
        wait_for("background tab's last child exits", lambda: not Path(f"/proc/{first}").exists())
        mark(third, "SURVIVED_BACKGROUND_EXIT")
        close_window(env["DISPLAY"], window)
        wait_for("closing the window exits the application", lambda: app.poll() is not None)
        assert app.returncode == 0, f"Terminal exit status: {app.returncode}"
        for pid in (first, third, fourth):
            wait_for(f"window close terminates child {pid}", lambda pid=pid: not Path(f"/proc/{pid}").exists())

        hold_log = (output / "hold.log").open("w")
        logs.append(hold_log)
        marker = output / "held-command-exited"
        command = f"from pathlib import Path; Path({str(marker)!r}).write_text('finished'); print('held output')"
        held = subprocess.Popen([str(args.binary.resolve()), "--config-file", str(config),
            "--hold", "-e", sys.executable, "-c", command], env=env, cwd=output,
            stdout=hold_log, stderr=subprocess.STDOUT)
        processes.append(held)
        wait_for("held initial command finishes", marker.exists)
        time.sleep(0.2)
        assert held.poll() is None, "--hold closed the window after its child exited"
        held_window = xdo("search", "--pid", held.pid).splitlines()[0]
        assert xdo("getwindowname", held_window) == "Talacritty"
        xdo("windowfocus", "--sync", held_window)
        layout("fr")
        key("ctrl+shift+25")  # W
        wait_for("explicit close overrides --hold", lambda: held.poll() is not None)
        assert held.returncode == 0
        (output / "results.json").write_text(json.dumps({"status": "passed", "sessions": sessions()}, indent=2))
        print(f"PASS: workspace GUI integration; artifacts: {output}", flush=True)
    finally:
        os.close(read_fd)
        if write_fd is not None:
            os.close(write_fd)
        for process in reversed(processes):
            if process.poll() is None:
                process.terminate()
                deadline = time.monotonic() + 3
                while process.poll() is None and time.monotonic() < deadline:
                    time.sleep(0.05)
                if process.poll() is None:
                    print(f"CLEANUP: killing unresponsive test process {process.pid}", flush=True)
                    process.kill()
                process.wait(timeout=5)
        for log in logs:
            log.close()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--probe", type=Path)
    parser.add_argument("--binary", type=Path)
    parser.add_argument("--xvfb", type=Path)
    parser.add_argument("--xdotool", type=Path)
    parser.add_argument("--output", type=Path)
    options = parser.parse_args()
    if options.probe is not None:
        probe(options.probe)
    else:
        for required in ("binary", "xvfb", "xdotool", "output"):
            if getattr(options, required) is None:
                parser.error(f"--{required} is required")
        run(options)
