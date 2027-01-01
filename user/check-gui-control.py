#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0

"""Boot the ISO and check the GUI control client and server over Toren IPC."""

import argparse
from pathlib import Path
import json
import os
import re
import selectors
import socket
import subprocess
import sys
import tempfile
import time


def idle_samples(transcript):
    samples = []
    wakes = 0
    for line in transcript.splitlines():
        wakes += line.count(b"gui-control-server: wake")
        start = line.find(b'{"processes":')
        if start < 0:
            continue
        try:
            snapshot, _ = json.JSONDecoder().raw_decode(line[start:].decode())
        except (UnicodeDecodeError, json.JSONDecodeError):
            continue
        pids = {p["pid"] for p in snapshot["processes"]
                if p["name"] == "gui-control-server"}
        clients = {p["pid"] for p in snapshot["processes"]
                   if p["name"] in {"gui-control-client", "gui-control-client-alt"}}
        threads = [t for t in snapshot["threads"] if t["pid"] in pids | clients]
        if len(pids) != 1 or len(clients) != 2 or len(threads) != 3:
            raise ValueError("expected one compositor and two live clients")
        if any(t["state"] != "blocked" for t in threads):
            raise ValueError("compositor and both idle clients must be blocked")
        server = next(t for t in threads if t["pid"] in pids)
        samples.append((server["id"], server["cpu_ms"], wakes))
    return samples


def check(args, idle=False, input_failure=False):
    with tempfile.TemporaryDirectory(prefix="toren-gui-") as directory:
        return check_guest(args, idle, os.path.join(directory, "monitor"), input_failure)


def qmp(path, command, arguments, shutdown=None):
    with socket.socket(socket.AF_UNIX) as monitor:
        monitor.settimeout(3)
        monitor.connect(path)
        with monitor.makefile("rwb") as stream:
            greeting = json.loads(stream.readline())
            if "QMP" not in greeting:
                raise ValueError(f"expected QMP greeting: {greeting}")

            events = []

            def execute(command, arguments=None):
                request = {"execute": command}
                if arguments is not None:
                    request["arguments"] = arguments
                stream.write(json.dumps(request).encode() + b"\n")
                stream.flush()
                while True:
                    response = json.loads(stream.readline())
                    if "event" in response:
                        events.append(response)
                        continue
                    if "error" in response or "return" not in response:
                        raise ValueError(f"QMP {command} failed: {response}")
                    return response["return"]

            execute("qmp_capabilities")
            result = execute(command, arguments)
            if shutdown is not None:
                monitor.settimeout(15)
                while True:
                    if not events:
                        events.append(json.loads(stream.readline()))
                    event = events.pop(0)
                    if event.get("event") == "SHUTDOWN":
                        reason = event.get("data", {}).get("reason")
                        if reason != shutdown:
                            raise ValueError(f"expected {shutdown}, got {reason}")
                        break
            return result


def inject_key(path, key):
    qmp(path, "send-key", {"keys": [{"type": "qcode", "data": key}]})


# GUI-098: the compositor's 1 px border around every window (Night theme
# surface_raised, like the focused title bar).
WINDOW_BORDER = bytes.fromhex("304258")


def read_framebuffer(monitor):
    filename = Path(monitor).with_name("windows.ppm")
    qmp(monitor, "screendump", {"filename": str(filename), "format": "ppm"})
    magic, size, maximum, pixels = filename.read_bytes().split(b"\n", 3)
    width, height = (int(value) for value in size.split())
    if magic != b"P6" or maximum != b"255" or width < 416 or height < 96:
        raise ValueError(f"unexpected framebuffer dump: {(magic, size, maximum)}")

    return width, pixels


def check_windows(monitor, expected_frames):
    width, pixels = read_framebuffer(monitor)
    # The normal BIOS/UEFI test modes have room for both windows in row 0.
    # Check every pixel, including scanlines that cross shared page boundaries.
    for window, left in enumerate((16, 224), start=1):
        frame = pixels[(16 * width + left) * 3 + 2]
        expected_frame = expected_frames[window - 1]
        if expected_frame is None:
            for row in range(80):
                start = ((16 + row) * width + left) * 3
                if pixels[start:start + 192 * 3] != bytes(192 * 3):
                    raise ValueError(f"window {window}, scanline {row}: not cleared")
            continue
        if frame != expected_frame:
            raise ValueError(f"window {window}: expected frame {expected_frame}, got {frame}")
        for row in range(80):
            expected = bytearray()
            for column in range(192):
                offset = (row * 192 + column) * 4
                expected.extend((byte + byte // 4096 + frame) & 255
                                for byte in (offset + 2, offset + 1, offset))
            start = ((16 + row) * width + left) * 3
            if pixels[start:start + len(expected)] != expected:
                raise ValueError(f"window {window}, scanline {row}: wrong framebuffer pixels")
    print("Both windows: all 30,720 framebuffer pixels matched")



def check_title_strip(monitor, left, visible):
    width, pixels = read_framebuffer(monitor)
    title = b"".join(pixels[(y * width + left) * 3:(y * width + left + 192) * 3]
                     for y in range(16))
    if visible:
        if THEMES["night"]["raised"] not in title or THEMES["night"]["text"] not in title:
            raise ValueError("compositor-owned title strip is missing")
    elif title != bytes(192 * 16 * 3):
        raise ValueError("closed window retained title pixels")


def check_close_flow(monitor):
    def wait_pixel(expected, left=16):
        deadline = time.monotonic() + 3
        while time.monotonic() < deadline:
            width, pixels = read_framebuffer(monitor)
            start = (16 * width + left) * 3
            if pixels[start:start + 3] == expected:
                return
            time.sleep(0.05)
        raise ValueError(f"close flow did not show pixel {expected.hex()}")

    def key(name):
        inject_key(monitor, name)
        time.sleep(0.2)

    key("c")
    check_windows(monitor, [3, 19])
    key("f10")
    check_windows(monitor, [3, 19])
    key("f10")
    wait_pixel(bytes.fromhex("10141c"))
    width, pixels = read_framebuffer(monitor)
    prompt_rows = [pixels[((16 + row) * width + 16) * 3:
                          ((16 + row) * width + 208) * 3] for row in range(80)]
    if any(SYSTEM_GOLD not in b"".join(prompt_rows[start:start + 16])
           for start in (8, 30, 52)):
        raise ValueError("close prompt labels did not appear")
    # Put a prompt on the right while the left prompt is still visible.
    key("f9")
    key("f10")
    key("f10")
    wait_pixel(bytes.fromhex("10141c"), left=224)
    key("w")
    wait_pixel(bytes((21, 20, 19)), left=224)
    wait_pixel(bytes.fromhex("10141c"))
    key("f10")
    wait_pixel(bytes.fromhex("10141c"), left=224)
    key("c")
    wait_pixel(bytes(3), left=224)
    wait_pixel(bytes.fromhex("10141c"))
    key("f9")
    key("w")
    check_windows(monitor, [3, None])
    check_title_strip(monitor, 16, visible=True)
    check_title_strip(monitor, 224, visible=False)
    print("Close prompts: Wait and confirmed teardown followed the selected window")


def check_resized(monitor):
    width, pixels = read_framebuffer(monitor)
    for y in range(80):
        for x in range(192):
            pos = ((16 + y) * width + 16 + x) * 3
            if x < 160 and y < 64:
                offset = (y * 160 + x) * 4
                expected = bytes((byte + byte // 4096 + 7) & 255
                                 for byte in (offset + 2, offset + 1, offset))
            else:
                expected = bytes(3)
            if pixels[pos:pos + 3] != expected:
                raise ValueError(f"resized frame pixel differs at {x},{y}")
            pos = ((16 + y) * width + 224 + x) * 3
            offset = (y * 192 + x) * 4
            expected = bytes((byte + byte // 4096 + 19) & 255
                             for byte in (offset + 2, offset + 1, offset))
            if pixels[pos:pos + 3] != expected:
                raise ValueError(f"other window changed at {x},{y}")
    print("Resize: resized frame and neighboring pixels matched")


def check_big_wallpaper(monitor, screen):
    """GUI-097: on a 4K or 8K screen the wallpaper must still be drawn, not
    the solid fallback. The desktop may be scaled there, so this samples
    rows across the whole screen instead of the panel's 100% layout."""
    deadline = time.monotonic() + 20
    while True:
        width, pixels = read_framebuffer(monitor)
        height = len(pixels) // (width * 3)
        if (width, height) != screen:
            raise ValueError(f"screen is {width}x{height}, expected {screen[0]}x{screen[1]}")
        rows = [height // 4, height // 2, height * 3 // 4]
        colours = [len({pixels[(y * width + x) * 3:(y * width + x) * 3 + 3]
                        for x in range(0, width, 7)}) for y in rows]
        if min(colours) >= 16:
            break
        if time.monotonic() > deadline:
            raise ValueError(f"no wallpaper at {width}x{height}: {colours} colours per row")
        time.sleep(0.5)
    print(f"Wallpaper drawn at {width}x{height}: {colours} colours in sampled rows")


def check_desktop_panel(monitor, wallpaper=False):
    def sample():
        width, pixels = read_framebuffer(monitor)
        row = width * 3
        top = TOP_ROW * row
        if wallpaper:
            if len({pixels[x:x + 3] for x in range(top, top + row, 3)}) < 16:
                return None
        elif pixels[top:] != bytes.fromhex("10141c") * ((len(pixels) - top) // 3):
            return None
        # Each component is its own panel on the background.
        x, y, w, _ = clock_rect(width)
        if pixels[(y * width + x + 8) * 3:(y * width + x + 8) * 3 + 3] != bytes.fromhex("1c2430"):
            return None
        between = ((y * width + x - 4) * 3)
        if not wallpaper and pixels[between:between + 3] != bytes.fromhex("10141c"):
            return None
        tray_x = tray_rect(width)[0]
        for index in range(4):
            left = tray_x + 8 + index * 24
            icon = b"".join(pixels[(y * width + left) * 3:(y * width + left + 16) * 3]
                            for y in range(12, 28))
            if TRAY_IDLE not in icon:
                return None
        clock = b"".join(pixels[(line * width + x) * 3:(line * width + x + w) * 3]
                         for line in range(12, 28))
        if clock == bytes.fromhex("1c2430") * (w * 16):
            return None
        return clock

    deadline = time.monotonic() + 5
    first = None
    while time.monotonic() < deadline:
        clock = sample()
        if clock is not None:
            if first is not None and clock != first:
                break
            first = clock
        time.sleep(0.1)
    else:
        raise ValueError("the desktop clock did not draw and advance")

    if wallpaper:
        width, pixels = read_framebuffer(monitor)
        panel_y = len(pixels) // (width * 3) - 24
        button = bytes.fromhex("304258")
        x, y, w, _ = APPS_RECT
        left = x + (w - 20) // 2
        icon = b"".join(pixels[(line * width + left) * 3:(line * width + left + 20) * 3]
                        for line in range(y + 2, y + 22))
        source = (Path(__file__).resolve().parents[1] / "assets/logo/panel-logo.alpha").read_bytes()
        ink = THEMES["night"]["text"]
        expected_icon = bytearray()
        for y in range(0, 240, 12):
            for x in range(0, 240, 12):
                total = sum(sum(source[i:i + 12]) for i in range(y * 240 + x, (y + 12) * 240 + x, 240))
                alpha = min(255, (total + 48) // 96)
                expected_icon.extend((fg * alpha + bg * (255 - alpha) + 127) // 255
                                     for fg, bg in zip(ink, button))
        if icon != expected_icon:
            raise ValueError("the start button does not match the logo")

        def left_edge():
            width, pixels = read_framebuffer(monitor)
            return b"".join(pixels[row:row + 8 * 3] for row in
                            range(width * TOP_ROW * 3, width * (panel_y - 1) * 3, width * 3))

        before = left_edge()
        for axis, delta in (("y", 80), ("x", 80)):
            qmp(monitor, "input-send-event", {"events": [
                {"type": "rel", "data": {"axis": axis, "value": delta}},
            ]})
            time.sleep(0.1)
        # The cursor starts at the top-left, above this strip.
        if left_edge() != before:
            raise ValueError("moving the pointer left stale pixels at the wallpaper edge")

    qmp(monitor, "send-key", {
        "keys": [{"type": "qcode", "data": key} for key in ("meta_l", "esc")],
    })
    deadline = time.monotonic() + 5
    while time.monotonic() < deadline:
        _, pixels = read_framebuffer(monitor)
        if pixels[:3] == SYSTEM_GOLD:
            check_secure_attention(monitor, power=wallpaper)
            # A subsequent panel clock deadline must not repaint the trusted view.
            time.sleep(1.2)
            check_secure_attention(monitor, power=wallpaper)
            return
        time.sleep(0.1)
    raise ValueError("secure attention did not take over the desktop")


def secure_panel(width, height):
    """The panel behind Ctrl+Alt+Del when nobody asks anything, at 100 %: its rectangle and its
    buttons, as in user/gui-control-server/src/secure_places.rs."""
    header, field, below = 32, 120, 112
    left = (width - 472) // 2
    row = 8 + (height - 8 - header - field - below) // 2 + header + field
    panel = (left, row - 12 - header, 472, header + 12 + below)
    buttons = {name: (left + 12 + column * 228, row + down, 220, 28) for name, column, down in (
        ("back", 0, 0), ("power off", 0, 40), ("restart", 1, 40), ("reset", 0, 73))}
    return panel, buttons


def between(one, other):
    """Every colour that a smooth edge between two colours can have."""
    return {bytes((a * (255 - alpha) + b * alpha + 127) // 255 for a, b in zip(one, other))
            for alpha in range(256)}


def check_secure_attention(monitor, power=False):
    filename = Path(monitor).with_name("secure-attention.ppm")
    qmp(monitor, "screendump", {"filename": str(filename), "format": "ppm"})
    magic, size, maximum, pixels = filename.read_bytes().split(b"\n", 3)
    width, height = (int(value) for value in size.split())
    if magic != b"P6" or maximum != b"255" or width < 480 or height < 320:
        raise ValueError("unexpected secure attention framebuffer geometry")
    ground, raised, ink = (THEMES["night"][name] for name in ("background", "raised", "bright"))
    marker = SYSTEM_GOLD * width * 8
    background = ground * width * (height - 8)
    expected = bytearray(marker + background)
    if power:
        (px, py, pw, ph), buttons = secure_panel(width, height)

        def put(x, y, w, h, colour):
            for row in range(y, y + h):
                expected[(row * width + x) * 3:(row * width + x + w) * 3] = colour * w

        # First everything with square corners and without text.
        put(px, py, pw, ph, SYSTEM_GOLD)
        put(px + 2, py + 2, pw - 4, ph - 4, ground)
        put(px + 2, py + 2, pw - 4, 30, raised)
        put(px + 12, buttons["back"][1] + 33, 448, 1, raised)
        for button in buttons.values():
            put(*button, raised)

        def smooth(x, y, w, h, colours, what=None):
            """Here the picture may have these colours; `what` must have ink there."""
            found = False
            for row in range(y, y + h):
                for offset in range((row * width + x) * 3, (row * width + x + w) * 3, 3):
                    pixel = pixels[offset:offset + 3]
                    found |= pixel == ink
                    if pixel in colours:
                        expected[offset:offset + 3] = pixel
            if what and not found:
                raise ValueError(f"the trusted view has no text for {what}")

        def corners(x, y, w, h, radius, colours):
            for left in (x, x + w - radius):
                for top in (y, y + h - radius):
                    smooth(left, top, radius, radius, colours)

        frame = between(ground, SYSTEM_GOLD) | between(SYSTEM_GOLD, raised)
        corners(px, py, pw, ph, 12, frame)
        smooth(px + 12, py + 7, 20, 20, between(raised, SYSTEM_GOLD))
        smooth(px + 40, py + 2, pw - 52, 30, between(raised, ink), "System")
        for name, (x, y, w, h) in buttons.items():
            corners(x, y, w, h, 8, between(ground, raised))
            smooth(x + 8, y, w - 16, h, between(raised, ink), name)
    if pixels != expected:
        raise ValueError("secure attention did not replace the entire framebuffer")
    print("Secure attention: entire framebuffer contains only trusted pixels")

MANAGED_TITLE_HEIGHT = 40
# The middle of the round buttons (placement.rs), from the window's right and the bar's top.
CLOSE, MAXIMIZE, MINIMIZE, BUTTON_ROW = 23, 57, 91, 20
# The terminal window runs the shell (ABI 0.32): its greeting takes three
# rows, then the prompt `toren:/> ` (nine cells) on the fourth.
PROMPT_ROW = 3
PROMPT_COL = 9
# The terminal's margin around its text.
MARGIN = 8
# ADR-0031 desktop components, each a separate floating piece. Default spots:
# the Apps (start) button top left, usage, tray and clock top right, the dock
# centred at the bottom. Windows stay between the top and bottom rows (40 px
# each) and open 16 px below the top one.
TOP_ROW = 40
WINDOW_TOP = TOP_ROW + 16
APPS_RECT = (8, 8, 40, 24)
CLOCK_WIDTH = 4 + 12 * 7 + 8
TRAY_WIDTH = 8 + 4 * 16 + 3 * 8 + 8
USAGE_WIDTH = 2 * (8 + 8 * 8 + 2)
DOCK_ENTRY = 44
TRAY_IDLE = bytes.fromhex("6b7280")  # theme role text_dim (Toren Night)


def clock_rect(width):
    return (width - 8 - CLOCK_WIDTH, 8, CLOCK_WIDTH, 24)


def tray_rect(width):
    return (clock_rect(width)[0] - 8 - TRAY_WIDTH, 8, TRAY_WIDTH, 24)


def dock_x(width):
    # The dock holds one entry (the pinned terminal, or nothing).
    return (width - DOCK_ENTRY) // 2


def check_terminal(monitor, swedish=False, missing_fs=False):
    def cells(column, row, count):
        width, pixels = read_framebuffer(monitor)
        x, y = 16 + MARGIN + column * 8, WINDOW_TOP + MANAGED_TITLE_HEIGHT + MARGIN + row * 16
        return b"".join(pixels[(line * width + x) * 3:(line * width + x + count * 8) * 3]
                        for line in range(y, y + 16))

    def type_keys(keys):
        for key in keys:
            chord = (key,) if isinstance(key, str) else key
            qmp(monitor, "send-key", {
                "keys": [{"type": "qcode", "data": part} for part in chord], "hold-time": 30,
            })
            time.sleep(0.10)

    def await_pixels(sample, wanted):
        deadline = time.monotonic() + 5
        while time.monotonic() < deadline:
            if sample() == wanted:
                return
            time.sleep(0.08)
        raise ValueError("terminal did not render the expected text")

    # The empty prompt leaves the cursor after `toren:/> `. Echo is only
    # complete once the cursor has moved past every typed glyph: before that,
    # the sampled cells can still hold the cursor instead of the last glyph.
    cursor_cell = cells(PROMPT_COL, PROMPT_ROW, 1)
    if cursor_cell == bytes.fromhex("10141c") * (8 * 16):
        raise ValueError("the terminal prompt has no cursor")

    def echoed(column, count):
        # One framebuffer read, so the glyphs and the cursor come from the
        # same frame.
        line = cells(column, PROMPT_ROW, count + 1)
        stride = (count + 1) * 24
        rows_of = range(0, len(line), stride)
        if b"".join(line[row + count * 24:row + stride] for row in rows_of) != cursor_cell:
            return None
        return b"".join(line[row:row + count * 24] for row in rows_of)

    if missing_fs:
        # The shell reports the missing file service in its error colour.
        type_keys(["l", "s", "ret"])
        red = bytes.fromhex("ff6b6b")
        deadline = time.monotonic() + 5
        while True:
            line = cells(0, PROMPT_ROW + 1, 20)
            if any(line[i:i + 3] == red for i in range(0, len(line), 3)):
                break
            if time.monotonic() >= deadline:
                raise ValueError("the terminal did not report the missing file service")
            time.sleep(0.08)
        print("GUI terminal reported that the file service is missing")
        return

    blank_cell = bytes.fromhex("10141c") * (8 * 16)
    # Capture independent reference pixels for both glyphs from keyboard echo.
    qmp(monitor, "send-key", {
        "keys": [{"type": "qcode", "data": key} for key in ("alt", "x")],
        "hold-time": 30,
    })
    time.sleep(0.10)
    first_glyph = ("alt_r", "2") if swedish else "h"
    slash = ("shift", "7") if swedish else "slash"
    type_keys([("meta_l", "l"), first_glyph, "i"])
    deadline = time.monotonic() + 5
    while True:
        expected = echoed(PROMPT_COL, 2)
        if expected is not None:
            left = b"".join(expected[row:row+24] for row in range(0, len(expected), 48))
            right = b"".join(expected[row+24:row+48] for row in range(0, len(expected), 48))
            if left != blank_cell and right != blank_cell and left != right:
                break
        if time.monotonic() >= deadline:
            raise ValueError("the two reference glyphs did not render")
        time.sleep(0.08)
    type_keys(["backspace", "backspace"])
    write = [*"write", "spc", slash, "a", "dot", *"txt", "spc", first_glyph, "x", "backspace", "i"]
    type_keys(write)
    typed = PROMPT_COL + len("write /a.txt ")
    await_pixels(lambda: cells(typed, PROMPT_ROW, 2), expected)
    type_keys(["ret"])
    # The command line stays where it was typed; the next prompt follows.
    await_pixels(lambda: cells(typed, PROMPT_ROW, 2), expected)
    type_keys([*"cat", "spc", slash, "a", "dot", *"txt", "ret"])
    await_pixels(lambda: cells(0, PROMPT_ROW + 2, 2), expected)
    print("GUI terminal rendered the contents of /a.txt")

def launch_extent(width, height):
    """A launched terminal opens at the ADR-0033 default of 600 x 400,
    clamped to the work area minus the resize grips, in whole cells."""
    w = max(192, min(600, width - 16))
    h = max(80, min(400, height - 40 - 40 - MANAGED_TITLE_HEIGHT - 16))
    return 192 + (w - 192) // 8 * 8, 80 + (h - 80) // 16 * 16


def check_window_management(monitor, launch=False, check_files=False, swedish=False, missing_fs=False, resize=False):
    background = bytes.fromhex("10141c")
    inactive_title = bytes.fromhex("10141c")
    focused_title = bytes.fromhex("1c2430")
    raised = bytes.fromhex("304258")

    def pixels_are(expected):
        deadline = time.monotonic() + 5
        while time.monotonic() < deadline:
            width, pixels = read_framebuffer(monitor)
            height = len(pixels) // (width * 3)
            def pixel(x, y):
                index = (y * width + x) * 3
                return pixels[index:index + 3]
            if all(pixel(x, height + y if y < 0 else y) == rgb for x, y, rgb in expected):
                return height
            time.sleep(0.05)
        actual = [pixel(x, height + y if y < 0 else y).hex() for x, y, _ in expected]
        raise ValueError(f"window manager did not draw expected pixels at {expected}; found {actual}")

    def move(dx, dy):
        # PS/2 reports signed byte deltas. Keep each injected movement within
        # that range, including the journey to and from the bottom panel.
        while dx or dy:
            sx, sy = max(-100, min(100, dx)), max(-100, min(100, dy))
            qmp(monitor, "input-send-event", {"events": [
                {"type": "rel", "data": {"axis": axis, "value": delta}}
                for axis, delta in (("x", sx), ("y", sy)) if delta
            ]})
            dx, dy = dx - sx, dy - sy
            time.sleep(0.04)

    def button(down):
        qmp(monitor, "input-send-event", {"events": [
            {"type": "btn", "data": {"button": "left", "down": down}},
        ]})
        time.sleep(0.12)

    def click():
        button(True)
        button(False)

    top = WINDOW_TOP + 1
    panel = bytes.fromhex("1c2430")
    screen_width, _ = read_framebuffer(monitor)
    dock = dock_x(screen_width) + 10
    apps = APPS_RECT[0] + 1
    if launch:
        pixels_are([(30, top, background), (225, top, background), (apps + 3, 20, raised),
                    (dock, -31, panel)])
        inject_key(monitor, "meta_l")
        # The menu opens below the docked start button, after a 4 px gap.
        pixels_are([(apps + 23, 37, raised), (apps, 33, background),
                    (apps + 3, 20, raised), (320, top, background)])
        inject_key(monitor, "ret")

    initial_title = focused_title if launch else inactive_title
    # The dock entry is highlighted only for the focused window.
    height = pixels_are([(30, top, initial_title), (dock, -31, raised if launch else panel)])
    window_width, window_height = launch_extent(screen_width, height) if launch else (192, 80)
    # A bar without the focus has the desktop's colour: its frame shows that it is there.
    pixels_are([(16 + window_width, top + 12, WINDOW_BORDER)])
    if launch:
        right = 16 + window_width
        # The cursor after the shell's prompt proves the shell runs in the
        # window; the background on the last row that the terminal painted
        # the full negotiated height, independently of the title width.
        body = WINDOW_TOP + MANAGED_TITLE_HEIGHT
        pixels_are([(right - 13, top, initial_title), (right, top + 12, WINDOW_BORDER), (right + 12, top, background),
                    (16 + MARGIN + PROMPT_COL * 8, body + MARGIN + PROMPT_ROW * 16 + 15, bytes.fromhex("ffffff")),
                    (32, body + window_height - 1, background)])
    if resize:
        check_terminal_resize(monitor, pixels_are, move, button, window_width, window_height)
        return
    if check_files or missing_fs:
        # Keyboard launch must focus the terminal before any pointer click.
        check_terminal(monitor, swedish, missing_fs)
    move(24, WINDOW_TOP + 6)
    button(True)
    move(48, 30)
    button(False)
    moved = WINDOW_TOP + 31
    pixels_are([(30, top, background), (78, moved, focused_title), (dock, -31, raised)])
    dragged = WINDOW_TOP + 6 + 30
    dock_point = (dock + 4, height - 20)

    # A launched (resizable) window has three buttons: minimize, maximize, close.
    minimize_x = 64 + window_width - (MINIMIZE if launch else MAXIMIZE)
    close_x = 64 + window_width - 6
    move(minimize_x - 72, 0)
    button(True)
    pixels_are([(78, moved, focused_title)])
    move(-40, 0)
    button(False)
    pixels_are([(78, moved, focused_title)])
    move(40, 0)
    click()
    pixels_are([(78, moved, background), (dock, -31, panel)])
    # A dock click restores the minimized window.
    move(dock_point[0] - minimize_x, dock_point[1] - dragged)
    click()
    pixels_are([(78, moved, focused_title)])

    if launch:
        # A second dock click on the focused window minimizes it; Alt+Tab
        # restores it.
        click()
        pixels_are([(78, moved, background)])
        qmp(monitor, "send-key", {"keys": [
            {"type": "qcode", "data": key} for key in ("alt", "tab")
        ]})
        pixels_are([(78, moved, focused_title)])
    move(close_x - dock_point[0], dragged - dock_point[1])
    button(True)
    pixels_are([(78, moved, focused_title)])
    button(False)
    pixels_are([(78, moved, background), (dock, -31, panel)])
    if launch:
        # A second launch from the start menu reuses the closed client's
        # slot: Terminal is in the Programs group, in the right pane of
        # the tree (ADR-0031 section 2).
        rows = program_rows()
        move(apps + 8 - close_x, 16 - dragged)
        click()
        pixels_are([(apps + 23, 37, raised)])
        terminal_entry = (apps + MENU_GROUPS_WIDTH + 8, 36 + rows.index("terminal") * 24 + 12)
        move(terminal_entry[0] - (apps + 8), terminal_entry[1] - 16)
        click()
        # The app the user started has the focus, also from the pointer.
        pixels_are([(30, top, focused_title), (dock, -31, raised)])
        # A dock click minimizes the focused terminal, a second one brings it back.
        move(dock_point[0] - terminal_entry[0], dock_point[1] - terminal_entry[1])
        click()
        pixels_are([(30, top, background), (dock, -31, panel)])
        click()
        pixels_are([(30, top, focused_title), (dock, -31, raised)])
        # Calculator starts over the terminal in the next free slot, 24 px
        # down and right of slot 0 (ADR-0033 section 8: several apps at
        # once), and takes the focus from it. Neither the kernel nor the
        # compositor names it: its row and launch request come from
        # apps/calculator/app.conf.
        calculator_entry = (apps + MENU_GROUPS_WIDTH + 8, 36 + rows.index("calculator") * 24 + 12)
        move(apps + 8 - dock_point[0], 16 - dock_point[1])
        click()
        pixels_are([(apps + 23, 37, raised)])
        move(calculator_entry[0] - (apps + 8), calculator_entry[1] - 16)
        click()
        pixels_are([(54, top + 24, focused_title), (30, top, inactive_title), (dock, -31, panel),
                    (16 + window_width, top + 12, WINDOW_BORDER)])
        print("Managed desktop: started the calculator, known only from its manifest, from the Apps menu beside the terminal")
    qmp(monitor, "send-key", {"keys": [
        {"type": "qcode", "data": key} for key in ("meta_l", "esc")
    ]})
    pixels_are([(0, 0, SYSTEM_GOLD)])
    check_secure_attention(monitor, power=launch)
    print("Managed desktop: dragged, minimized, restored and closed the terminal, then activated SAK")


def check_launch_focus(monitor, delayed):
    """The app the user started takes the focus with its first frame, but
    not once the user has typed on in the window that had it. Needs the
    `test-trace` compositor, whose launches take 1.5 s; `delayed(n)` waits
    until launch number n has begun."""
    focused, inactive = bytes.fromhex("1c2430"), bytes.fromhex("10141c")
    screen_width, pixels = read_framebuffer(monitor)
    width, _ = launch_extent(screen_width, len(pixels) // (screen_width * 3))
    top = WINDOW_TOP + 1
    # Spots of the title bars that no other window covers; the second
    # window opens behind the first.
    first, third = (30, top), (78, top + 48)
    behind = (16 + width + 10, top + 24)
    # Without the focus its bar has the desktop's colour, so the frame shows that it is there.
    frame = ((40 + width, top + 36), WINDOW_BORDER)

    def titles(expected, what):
        deadline = time.monotonic() + 15
        while time.monotonic() < deadline:
            pitch, pixels = read_framebuffer(monitor)
            found = [pixels[(y * pitch + x) * 3:(y * pitch + x) * 3 + 3] for (x, y), _ in expected]
            if found == [rgb for _, rgb in expected]:
                return
            time.sleep(0.05)
        raise ValueError(f"{what}: found {[rgb.hex() for rgb in found]}")

    def launch(number):
        # The menu opens on the terminal.
        inject_key(monitor, "meta_l")
        time.sleep(0.3)
        inject_key(monitor, "ret")
        delayed(number)

    launch(1)
    titles([(first, focused)], "the first terminal has no focus")
    launch(2)
    inject_key(monitor, "a")
    titles([(first, focused), (behind, inactive), frame], "a started app took the focus from the typing user")
    launch(3)
    titles([(first, inactive), (behind, inactive), frame, (third, focused)], "the third terminal did not take the focus")
    print("Launch focus: a started app takes the focus, but not from a user who types on")


def check_terminal_resize(monitor, pixels_are, move, button, width, height):
    focused = bytes.fromhex("1c2430")
    background = bytes.fromhex("10141c")
    white = bytes.fromhex("ffffff")
    cursor = (0, 0)
    frame = (16, WINDOW_TOP, width, height)

    def move_to(x, y):
        nonlocal cursor
        move(x - cursor[0], y - cursor[1])
        cursor = x, y

    def expect(frame, prompt=True):
        x, y, w, h = frame
        # Before any command the cursor waits after the first prompt.
        cursor = [(x + MARGIN + PROMPT_COL * 8, y + MANAGED_TITLE_HEIGHT + MARGIN + PROMPT_ROW * 16 + 15, white)]
        pixels_are([(x + 1, y + 6, focused), (x + w - 2, y + 6, focused),
                    (x + w, y + 12, WINDOW_BORDER), (x + w + 12, y + 6, background)] + (cursor if prompt else []))

    def drag(horizontal, vertical, dx, dy, expected, prompt=True):
        nonlocal frame
        x, y, w, h = frame
        grip_x = x - 6 if horizontal < 0 else x + w + 5 if horizontal > 0 else x + w // 2
        grip_y = y - 6 if vertical < 0 else y + MANAGED_TITLE_HEIGHT + h + 5 if vertical > 0 else y + MANAGED_TITLE_HEIGHT + h // 2
        move_to(grip_x, grip_y)
        button(True)
        move_to(grip_x + dx, grip_y + dy)
        expect(frame, prompt)
        button(False)
        expect(expected, prompt)
        frame = expected

    move_to(24, WINDOW_TOP + MANAGED_TITLE_HEIGHT + 8)
    button(True)
    button(False)
    expect(frame)

    for hx, vy in ((-1, 0), (1, 0), (0, -1), (0, 1),
                   (-1, -1), (1, -1), (-1, 1), (1, 1)):
        shrunk = (16 + (32 if hx < 0 else 0), WINDOW_TOP + (32 if vy < 0 else 0),
                  width - (32 if hx else 0), height - (32 if vy else 0))
        drag(hx, vy, -hx * 32, -vy * 32, shrunk)
        # Release after the full drag to restore the initial geometry.
        drag(hx, vy, hx * 32, vy * 32, (16, WINDOW_TOP, width, height))

    def type_keys(keys):
        for key in keys:
            qmp(monitor, "send-key", {
                "keys": [{"type": "qcode", "data": key}], "hold-time": 30,
            })
            time.sleep(0.08)

    def cell_pixels(row, count, column=0):
        x, y, _, _ = frame
        x += MARGIN + column * 8
        pitch, pixels = read_framebuffer(monitor)
        top = y + MANAGED_TITLE_HEIGHT + MARGIN + row * 16
        return [pixels[(line * pitch + x) * 3:(line * pitch + x + count * 8) * 3]
                for line in range(top, top + 16)]

    def await_sample(predicate):
        deadline = time.monotonic() + 5
        while time.monotonic() < deadline:
            value = predicate()
            if value:
                return value
            time.sleep(0.05)
        raise ValueError("the terminal did not repaint its text after resize")

    text = "abcdefghijklmnopqrstuvwxyzabcdefghij"
    move_to(0, 0)
    type_keys(text)

    def input_sample():
        # Echo is complete once the cursor is in the cell after the text.
        rows = cell_pixels(PROMPT_ROW, len(text) + 1, column=PROMPT_COL)
        if rows[-1][-24:] != white * 8:
            return None
        return [row[:-24] for row in rows]

    text_pixels = await_sample(input_sample)
    type_keys(["backspace"] * len(text))
    type_keys([*"write", "spc", "slash", "a", "dot", *"txt", "spc", *text, "ret"])
    type_keys([*"cat", "spc", "slash", "a", "dot", *"txt", "ret"])
    output_row = PROMPT_ROW + 2
    await_sample(lambda: cell_pixels(output_row, len(text)) == text_pixels)
    drag(1, 1, -width + 96, -height + 48, (16, WINDOW_TOP, 192, 80), prompt=False)
    # Keep the pointer off the sampled text.
    move_to(0, 0)
    # At 22 x 4 cells the prompt stays on the last row; the rows above it
    # moved into the scrollback, and the output is cut at the right edge.
    await_sample(lambda: cell_pixels(2, 22) == [row[:22 * 8 * 3] for row in text_pixels])
    print("Terminal resize: all eight grips, minimum size and the shell's lines passed")
    check_terminal_states(monitor, pixels_are, type_keys, move_to, frame)
    check_autohide(monitor, pixels_are, type_keys, move_to, frame)


def check_terminal_states(monitor, pixels_are, type_keys, move_to, frame):
    """F11 puts the terminal in full screen over the whole output, and
    Super+Left/Right tile it on a half of the work area (ADR-0033 section
    8); the terminal's buffer follows the window."""
    focused = bytes.fromhex("1c2430")
    background = bytes.fromhex("10141c")
    white = bytes.fromhex("ffffff")
    width, _ = read_framebuffer(monitor)
    x, y, w, _ = frame
    apps = APPS_RECT[0] + 1

    def chord(*keys):
        qmp(monitor, "send-key", {
            "keys": [{"type": "qcode", "data": key} for key in keys], "hold-time": 30,
        })
        time.sleep(0.1)

    dock = dock_x(width) + 10
    chord("f11")
    # The title bar's right end and the dock are covered.
    pixels_are([(x + w - 1, y + 6, background), (dock, -31, background)])
    # After `clear` the prompt is on the output's top row and the start
    # button is gone: the content starts at (0, 0).
    # The compositor can publish the background before the resized terminal
    # has painted its cursor. Wait for the full underline, then for each echo.
    def await_cursor(column):
        deadline = time.monotonic() + 5
        while True:
            pitch, pixels = read_framebuffer(monitor)
            for row in range(MARGIN + 15, len(pixels) // (3 * pitch), 16):
                offset = (row * pitch + MARGIN + column * 8) * 3
                if pixels[offset:offset + 24] == white * 8:
                    return
            if time.monotonic() >= deadline:
                raise ValueError(f"no fullscreen cursor at column {column}")
            time.sleep(0.05)

    await_cursor(PROMPT_COL)
    for index, key in enumerate("clear", 1):
        type_keys([key])
        await_cursor(PROMPT_COL + index)
    type_keys(["ret"])
    pixels_are([(MARGIN + PROMPT_COL * 8, MARGIN + 15, white), (apps + 3, 28, background)])
    # ADR-0024: the indicator goes after a while, and comes back while the
    # pointer rests at the top edge. Its box is wider than its text.
    raised = THEMES["night"]["raised"]
    move_to(width // 2, 200)
    pixels_are([(width // 2, 10, background)])
    move_to(width // 2, 0)
    pixels_are([(width // 2, 30, raised)])
    time.sleep(3.5)
    pixels_are([(width // 2, 30, raised)])
    move_to(width // 2, 200)
    pixels_are([(width // 2, 30, background)])
    print("Terminal: the top edge brings the full-screen indicator back")
    chord("f11")
    pixels_are([(x + 1, y + 6, focused), (x + w - 2, y + 6, focused), (x + w, y + 12, WINDOW_BORDER), (x + w + 12, y + 6, background),
                (apps + 3, 20, raised)])
    print("Terminal: F11 filled the output and restored the window")

    half = width // 2
    title = TOP_ROW + 6
    chord("meta_l", "left")
    # The compositor shows a new state only with the app's frame in the
    # new size, so the title bar proves the terminal followed.
    pixels_are([(1, title, focused), (half - 1, title, focused), (half, title, WINDOW_BORDER),
                (half + 1, title, background)])
    # The other side restores the normal window; again tiles it there.
    chord("meta_l", "right")
    pixels_are([(x + 1, y + 6, focused), (x + w, y + 12, WINDOW_BORDER), (x + w + 12, y + 6, background), (1, title, background)])
    chord("meta_l", "right")
    right = width - half
    pixels_are([(right - 2, title, background), (right - 1, title, WINDOW_BORDER), (right + 1, title, focused),
                (width - 2, title, focused)])
    chord("meta_l", "down")
    pixels_are([(x + 1, y + 6, focused), (right + 1, title, background)])
    print("Terminal: Super+Left/Right tiled both halves and restored the window")


def check_autohide(monitor, pixels_are, type_keys, move_to, frame):
    """desktop.autohide = maximized (issue #491): turned on from the Apps
    menu, a maximized terminal covers the former component rows; resting
    the pointer on the top or bottom row brings that edge's components
    back over the window, and they hide when the pointer leaves."""
    focused = bytes.fromhex("1c2430")
    raised = bytes.fromhex("304258")
    background = bytes.fromhex("10141c")
    panel = bytes.fromhex("1c2430")
    # The dock's entry for the focused terminal is drawn raised.
    width, pixels = read_framebuffer(monitor)
    height = len(pixels) // (width * 3)
    x, y, w, _ = frame
    apps = APPS_RECT[0] + 1
    # Where the clock is when it shows, and the maximized window's minimize button when not.
    clock = width - MINIMIZE
    dock = dock_x(width) + 10
    middle = (width // 2, height // 2)

    def toggle():
        # Apps menu: Settings comes after Places, the toggle is its third entry
        # (App permissions follows it).
        type_keys(["meta_l", "left"] + ["down"] * (PROGRAM_GROUPS + 1) + ["right", "down", "down", "ret", "esc"])

    move_to(*middle)
    toggle()
    # Nothing is maximized yet: the components stay.
    pixels_are([(apps + 3, 20, raised), (dock, -31, raised), (x + 1, y + 6, focused)])
    qmp(monitor, "send-key", {"keys": [{"type": "qcode", "data": key} for key in ("meta_l", "up")],
                              "hold-time": 30})
    # The title bar is on the output's top row and the content reaches the
    # bottom row; the Apps button, clock and dock are hidden.
    pixels_are([(1, 6, focused), (clock, 6, focused), (clock, 30, raised), (dock, -31, background)])
    print("Auto-hide: a maximized window covers the component rows")
    move_to(width // 2, 0)
    pixels_are([(clock, 30, panel), (dock, -31, background)])
    move_to(*middle)
    pixels_are([(clock, 30, raised)])
    move_to(width // 2, height - 1)
    pixels_are([(dock, -31, raised), (clock, 30, raised)])
    move_to(*middle)
    pixels_are([(dock, -31, background)])
    print("Auto-hide: resting on the top and bottom edges revealed and hid the components")
    # Super still opens the menu, with its button shown.
    # (The top edge's Apps button sits over the terminal's text: the clock
    # on the same edge is sampled instead.)
    type_keys(["meta_l"])
    pixels_are([(clock, 30, panel)])
    type_keys(["esc"])
    pixels_are([(clock, 30, raised)])
    # Off again: the maximized window goes back between the rows.
    toggle()
    pixels_are([(1, TOP_ROW + 6, focused), (apps + 3, 20, raised), (dock, -31, raised)])
    qmp(monitor, "send-key", {"keys": [{"type": "qcode", "data": key} for key in ("meta_l", "down")],
                              "hold-time": 30})
    pixels_are([(x + 1, y + 6, focused), (1, TOP_ROW + 6, background)])
    print("Auto-hide: Super opened the menu while hidden; turning it off refitted the window")


def check_power_controls(monitor, scenario, theme="night"):
    colours = THEMES[theme]

    def keys(*codes):
        return {"keys": [{"type": "qcode", "data": code} for code in codes], "hold-time": 30}

    def wait_for_sample(sample):
        deadline = time.monotonic() + 5
        while time.monotonic() < deadline:
            width, pixels = read_framebuffer(monitor)
            if sample(width, pixels):
                return
            time.sleep(0.05)
        raise ValueError(f"power UI did not reach {scenario} state")

    def menu_sample(width, pixels):
        # One pixel into the first menu row, below the start button and
        # right of the longest label.
        return (36 + 1) * width * 3 + 112 * 3

    if scenario == "apps-restart":
        qmp(monitor, "send-key", keys("meta_l"))
        wait_for_sample(lambda width, pixels: pixels[menu_sample(width, pixels):][:3] == colours["raised"])
        width, pixels = read_framebuffer(monitor)
        offset = menu_sample(width, pixels)
        first_row = pixels[offset:offset + 3 * width * 16]
        qmp(monitor, "send-key", keys("r"))
        wait_for_sample(lambda _, pixels: pixels[offset:offset + len(first_row)] != first_row)
        qmp(monitor, "send-key", keys("esc"))
        wait_for_sample(lambda _, pixels: pixels[offset:offset + 3] == colours["background"])
        qmp(monitor, "send-key", keys("meta_l"))
        wait_for_sample(lambda _, pixels: pixels[offset:offset + len(first_row)] == first_row)
        qmp(monitor, "send-key", keys("r"))
        wait_for_sample(lambda _, pixels: pixels[offset:offset + len(first_row)] != first_row)
        qmp(monitor, "send-key", keys("ret"), shutdown="guest-reset")
    else:
        qmp(monitor, "send-key", keys("meta_l", "esc"))
        wait_for_sample(lambda _, pixels: pixels[:3] == SYSTEM_GOLD)
        check_secure_attention(monitor, power=True)
        # The pointer starts at (0, 8). PS/2 reports signed byte deltas.
        width, pixels = read_framebuffer(monitor)
        x, y, w, h = secure_panel(width, len(pixels) // (3 * width))[1]["power off"]
        dx, dy = x + w // 2, y + h // 2 - 8
        while dx or dy:
            sx, sy = min(dx, 80), min(dy, 80)
            qmp(monitor, "input-send-event", {"events": [
                {"type": "rel", "data": {"axis": "x", "value": sx}},
                {"type": "rel", "data": {"axis": "y", "value": sy}},
            ]})
            dx, dy = dx - sx, dy - sy
            time.sleep(0.05)
        qmp(monitor, "input-send-event", {"events": [
            {"type": "btn", "data": {"button": "left", "down": True}},
        ]})
        qmp(monitor, "input-send-event", {"events": [
            {"type": "btn", "data": {"button": "left", "down": False}},
        ]}, shutdown="guest-shutdown")
    print(f"Desktop power action {scenario} reached the guest power transition")


def check_clock_layout(monitor, move_clock):
    width, pixels = read_framebuffer(monitor)
    height = len(pixels) // (width * 3)
    panel = bytes.fromhex("1c2430")
    background = bytes.fromhex("10141c")

    def move(dx, dy):
        while dx or dy:
            sx, sy = max(-80, min(dx, 80)), max(-80, min(dy, 80))
            qmp(monitor, "input-send-event", {"events": [
                {"type": "rel", "data": {"axis": axis, "value": delta}}
                for axis, delta in (("x", sx), ("y", sy)) if delta
            ]})
            dx, dy = dx - sx, dy - sy
            time.sleep(0.06)

    def button(down):
        qmp(monitor, "input-send-event", {"events": [
            {"type": "btn", "data": {"button": "left", "down": down}},
        ]})
        time.sleep(0.1)

    # Grab the docked clock and drop it near the bottom right, clear of the
    # terminal window and the dock.
    left, top = width - 250, height - 112
    if move_clock:
        x, y = clock_rect(width)[0] + 50, 20
        move(x, y)
        button(True)
        move(left + 50 - x, top + 12 - y)
        button(False)

    deadline = time.monotonic() + 5
    while time.monotonic() < deadline:
        pitch, frame = read_framebuffer(monitor)
        def pixel(x, y):
            start = (y * pitch + x) * 3
            return frame[start:start + 3]
        right, bottom = left + CLOCK_WIDTH - 1, top + 23
        if (pixel(left + 8, top) == panel and pixel(right - 8, bottom) == panel
                and all(pixel(x, y) == background for x, y in (
                    (left - 1, top), (right + 1, top), (left, top - 1), (right, bottom + 1)))
                and pixel(clock_rect(width)[0] + 8, 9) == background):
            print(f"Floating clock: dropped at ({left}, {top}); its default spot is empty")
            return
        time.sleep(0.05)
    raise ValueError("the clock did not draw at the expected position")


APPS_BUTTON = bytes.fromhex("304258")
# The start menu tree: width of the groups pane (launcher::GROUPS_WIDTH).
MENU_GROUPS_WIDTH = 128


# Its rows where the output has room for them (launcher::ROWS).
MENU_ROWS = 12
# The groups before Places, all of which Toren has programs for: Programs, Games and Tools.
PROGRAM_GROUPS = 3


def program_rows():
    """The Programs group of the Apps menu in English (user/gui-control-server/src/programs.rs): Toren's own programs by name,
    from apps/*/app.conf (ADR-0036), without those whose category puts them in Games or Tools."""
    rows = [("terminal", "terminal")]
    for conf in (Path(__file__).resolve().parent.parent / "apps").glob("*/app.conf"):
        keys = dict(
            (k.strip(), v.strip())
            for k, _, v in (l.partition("=") for l in conf.read_text().splitlines())
            if k.strip() and not k.strip().startswith("#")
        )
        # The window that installs Toren is in the menu of the boot that installs only.
        if keys["id"] == "install-toren" or keys.get("category") in ("Game", "Development", "Settings", "System"):
            continue
        texts = (conf.parent / "i18n/en.ftl").read_text().splitlines()
        name = next(v.strip() for k, _, v in (l.partition("=") for l in texts) if k.strip() == keys["label"])
        rows.append((name.lower(), keys["id"]))
    return [app for _, app in sorted(rows)]


DESKTOP_PANEL = bytes.fromhex("1c2430")
DESKTOP_BACKGROUND = bytes.fromhex("10141c")


def pointer_move(monitor, dx, dy):
    while dx or dy:
        sx, sy = max(-80, min(dx, 80)), max(-80, min(dy, 80))
        qmp(monitor, "input-send-event", {"events": [
            {"type": "rel", "data": {"axis": axis, "value": delta}}
            for axis, delta in (("x", sx), ("y", sy)) if delta
        ]})
        dx, dy = dx - sx, dy - sy
        time.sleep(0.06)


def pointer_button(monitor, down):
    qmp(monitor, "input-send-event", {"events": [
        {"type": "btn", "data": {"button": "left", "down": down}},
    ]})
    time.sleep(0.1)


def save_failure(monitor):
    # The log does not hold what a terminal window shows, so a lost key looks like a frame that was never drawn (GUI-176).
    folder = Path(__file__).resolve().parent.parent / "build" / "gui-failures"
    try:
        folder.mkdir(parents=True, exist_ok=True)
        path = folder / f"{int(time.time())}.png"
        qmp(monitor, "screendump", {"filename": str(path), "format": "png"})
        print(f"The screen when the check failed: {path}")
    except Exception as error:  # The check's own error is the one to report.
        print(f"No picture of the screen when the check failed: {error}")


def wait_for_frame(monitor, description, sample, timeout=5):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        pitch, frame = read_framebuffer(monitor)

        def pixel(x, y):
            start = (y * pitch + x) * 3
            return frame[start:start + 3]

        if sample(pitch, len(frame) // (pitch * 3), pixel):
            return
        time.sleep(0.05)
    raise ValueError(f"{description} was not drawn")


def apps_button_at(left, top, docked_empty=True):
    # Interior of the rounded 40x24 button, the background beside it and, once it
    # floats, the empty background at its default spot.
    def sample(width, height, pixel):
        x, y = left(width), top(height)
        inside = all(pixel(px, py) == APPS_BUTTON for px, py in (
            (x + 4, y + 8), (x + 35, y + 8), (x + 4, y + 15), (x + 35, y + 15)))
        outside = all(pixel(px, py) == DESKTOP_BACKGROUND for px, py in (
            (x - 1, y), (x, y - 1), (x + 39, y - 1)))
        dock = pixel(12, 20) == DESKTOP_BACKGROUND
        return inside and outside and (dock or not docked_empty)
    return sample


def check_apps_button_layout(monitor, scenario):
    # The floating button is centred on the pointer's drop point, so its
    # stored centre is (0.5, 0.5) and it moves with the output size.
    centred = (lambda width: width // 2 - 20, lambda height: height // 2 - 12)
    if scenario == "apps-save":
        wait_for_frame(monitor, "docked Apps button",
                       lambda w, h, pixel: pixel(43, 20) == APPS_BUTTON)
        width, pixels = read_framebuffer(monitor)
        height = len(pixels) // (width * 3)
        grab = (28, 20)
        pointer_move(monitor, *grab)
        pointer_button(monitor, True)
        pointer_move(monitor, width // 2 - grab[0], height // 2 - grab[1])
        pointer_button(monitor, False)
        wait_for_frame(monitor, "floating Apps button", apps_button_at(*centred))
        print("Floating Apps button: dropped at the centre of the output")
    elif scenario == "apps-persisted":
        wait_for_frame(monitor, "restored Apps button", apps_button_at(*centred))
        print("Floating Apps button: restored at the centre after reboot")
    else:
        # Both were stored at the output's far corners; they must be drawn
        # fully on screen, the clock below the trusted margin.
        wait_for_frame(monitor, "clamped Apps button", apps_button_at(
            lambda width: width - 40, lambda height: height - 24))

        # The seeded look is transparent: clock text straight on the
        # background inside its rect at the top right, nothing drawn around it.
        def clock(width, height, pixel):
            x, top = width - CLOCK_WIDTH, 8
            inside = {pixel(px, py) for px in range(x, width) for py in range(top, top + 24)}
            border = {pixel(px, py) for px in range(x - 1, width) for py in (top - 1, top + 24)}
            border |= {pixel(x - 1, py) for py in range(top, top + 24)}
            return (inside == {DESKTOP_BACKGROUND, bytes.fromhex("c8ccd4")}
                    and border == {DESKTOP_BACKGROUND})
        wait_for_frame(monitor, "clamped transparent clock", clock)
        # The dock was stored centred on the left edge: clamped to x = 0.
        wait_for_frame(monitor, "dock moved to the left edge", lambda width, height, pixel:
                       pixel(0, height // 2) == DESKTOP_PANEL
                       and pixel(DOCK_ENTRY - 1, height // 2) == DESKTOP_PANEL
                       and pixel(DOCK_ENTRY, height // 2) == DESKTOP_BACKGROUND
                       and pixel(dock_x(width) + DOCK_ENTRY // 2, height - 31) == DESKTOP_BACKGROUND)
        print("Off-screen layout: Apps button, transparent clock and dock clamped fully on screen")


def floating_menu_rows(top, height):
    """Where the menu opens for a button at `top`, as launcher::Menu::menu_rect decides: above it, or below it when
    its rows have no room there. (whether it is below, its first line, its height)"""
    rows = 24 * MENU_ROWS
    above, below = top - 4, top + 24 + 4
    room = height - below
    if rows + 8 > above and (room >= rows or room > above):
        return True, below, min(rows, room) // 24 * 24
    shown = min(rows, above) // 24 * 24
    return False, above - shown, shown


def restart_from_floating_menu(monitor):
    # Open the menu with Super; it must follow the floating button.
    keys = lambda *codes: {"keys": [{"type": "qcode", "data": code} for code in codes], "hold-time": 30}
    qmp(monitor, "send-key", keys("meta_l"))
    side = []

    def opened(w, h, pixel):
        below, top, shown = floating_menu_rows(h // 2 - 12, h)
        side[:] = ["below" if below else "above"]
        # The third row from the end, where the groups' pane is empty, and the gap to the button.
        gap = h // 2 + 13 if below else h // 2 - 12 - 4
        return (pixel(w // 2 + 4, top + shown - 72 + 1) == APPS_BUTTON
                and pixel(w // 2 - 20, gap) == DESKTOP_BACKGROUND)
    wait_for_frame(monitor, "Apps menu beside the floating button", opened)
    qmp(monitor, "send-key", keys("r"))
    time.sleep(0.5)
    qmp(monitor, "send-key", keys("ret"), shutdown="guest-reset")
    print(f"Floating Apps button: menu opened {side[0]} it and restarted the guest")


# Bundled theme colours (user/toren-settings/src/lib.rs), as framebuffer RGB.
# System dialogs and views (ADR-0070), never a theme.
SYSTEM_GOLD = bytes.fromhex("d99a45")
THEMES = {
    "night": {
        "background": bytes.fromhex("10141c"),
        "surface": bytes.fromhex("1c2430"),
        "raised": bytes.fromhex("304258"),
        "bright": bytes.fromhex("ffffff"),
        "text": bytes.fromhex("c8ccd4"),
        "terminal": bytes.fromhex("10141c"),
    },
    "day": {
        "background": bytes.fromhex("f4f5f7"),
        "surface": bytes.fromhex("ffffff"),
        "raised": bytes.fromhex("dbeafe"),
        "bright": bytes.fromhex("111827"),
        "text": bytes.fromhex("1f2937"),
        # A light theme leaves the terminal the console's colours.
        "terminal": bytes.fromhex("10141c"),
    },
    "high-contrast": {
        "background": bytes.fromhex("000000"),
        "surface": bytes.fromhex("000000"),
        "raised": bytes.fromhex("00205c"),
        "bright": bytes.fromhex("ffffff"),
        "text": bytes.fromhex("ffffff"),
        "terminal": bytes.fromhex("000000"),
    },
}


def check_settings(monitor, scenario, screenshots=None):
    """The selected theme reaches the compositor and the terminal, applies
    live, persists across a reboot and falls back to Toren Night when the
    user settings file is corrupt (ADR-0028 section 7, item 6)."""
    def type_keys(keys):
        for key in keys:
            qmp(monitor, "send-key", {
                "keys": [{"type": "qcode", "data": key}], "hold-time": 30,
            })
            time.sleep(0.08)

    def terminal_cell(width, pixels):
        height = len(pixels) // (3 * width)
        rows = (launch_extent(width, height)[1] - 2 * MARGIN) // 16
        y = WINDOW_TOP + MANAGED_TITLE_HEIGHT + MARGIN + (rows - 1) * 16
        # The last row stays empty: the shell writes from the top.
        x = 16 + MARGIN + 4 * 8
        return {pixels[(line * width + x + dx) * 3:(line * width + x + dx) * 3 + 3]
                for line in range(y, y + 16) for dx in range(0, 64, 4)}

    def title_ink(width, pixels, colour):
        return any(pixels[i:i + 3] == colour
                   for y in range(WINDOW_TOP + 12, WINDOW_TOP + 30)
                   for i in range((y * width + 200) * 3, (y * width + 460) * 3, 3))

    def capture(name):
        if not screenshots:
            return
        folder = Path(screenshots).resolve()
        folder.mkdir(parents=True, exist_ok=True)
        for state in ("desktop", "menu"):
            if state == "menu":
                inject_key(monitor, "meta_l")
            time.sleep(0.35)
            qmp(monitor, "screendump", {"filename": str(folder / f"{name}-{state}.png"),
                                        "format": "png"})
        inject_key(monitor, "esc")
        time.sleep(0.25)

    def check_pointer(name):
        # The title bar contrasts with the outline, unlike the desktop.
        x, y = 160, WINDOW_TOP + 10
        pointer_move(monitor, x, y)
        ink = bytes.fromhex("111827" if name == "day" else "ffffff")
        edge = THEMES[name]["background"]
        deadline = time.monotonic() + 4
        while True:
            width, pixels = read_framebuffer(monitor)
            def sample(dx, dy):
                i = ((y + dy) * width + x + dx) * 3
                return pixels[i:i + 3]
            # Whole pixels of the arrow's core and of the outline left of it.
            # The core's tip is at the hot spot.
            if (all(sample(1, dy) == ink for dy in range(3, 11))
                    and all(sample(-1, dy) == edge for dy in range(12))
                    and sample(0, 1) != edge):
                break
            if time.monotonic() >= deadline:
                raise ValueError(f"{name} pointer core or outline missing")
            time.sleep(0.05)
        if screenshots:
            path = Path(screenshots).resolve() / f"{name}-pointer.png"
            qmp(monitor, "screendump", {"filename": str(path), "format": "png"})
        # Over the terminal's text it is a beam: a core one pixel wide, with the outline on both sides.
        down = 220
        pointer_move(monitor, 0, down)
        deadline = time.monotonic() + 4
        while True:
            width, pixels = read_framebuffer(monitor)
            line = lambda dx: {pixels[((y + down + dy) * width + x + dx) * 3:][:3] for dy in range(-5, 6)}
            if (line(-1), line(0), line(1)) == ({edge}, {ink}, {edge}):
                break
            if time.monotonic() >= deadline:
                raise ValueError(f"{name}: no beam over the terminal: {line(-1)} {line(0)} {line(1)}")
            time.sleep(0.05)
        pointer_move(monitor, -x, -y - down)

    def check_frame(pixel, width, height, name, shadow=True):
        colours = THEMES[name]
        bg, rim = colours["background"], colours["raised"]
        w, h = launch_extent(width, height)
        right, bottom = 16 + w, WINDOW_TOP + MANAGED_TITLE_HEIGHT + h
        def shade(alpha):
            return bytes((c * (255 - alpha) + 127) // 255 for c in bg) if shadow else bg
        # A 1 px stroke around the window, whose own corners the 12 px arc cuts.
        for x, dx in ((15, 1), (right, -1)):
            for y, dy in ((WINDOW_TOP - 1, 1), (bottom, -1)):
                for u, v, expected in ((0, 0, shade(23)), (1, 1, shade(46)), (12, 0, rim),
                                       (5, 2, rim), (2, 5, rim), (0, 12, rim)):
                    at = x + dx * u, y + dy * v
                    if pixel(*at) != expected:
                        raise ValueError(f"{name} frame {at}: {pixel(*at).hex()} != {expected.hex()}")
                if pixel(x + 3 * dx, y + 3 * dy) in (bg, rim):
                    raise ValueError(f"{name} missing antialiasing at {x},{y}")
        for offset, alpha in ((1, 72), (5, 23), (9, 0)):
            expected = shade(alpha)
            if pixel(right + offset, WINDOW_TOP + 10) != expected:
                raise ValueError(f"{name} shadow at offset {offset}")

    def check_square():
        # Switch both settings live. Old shadow and corner damage must disappear.
        for key, value in (("window_shadow", "false"), ("corner_radius", "0")):
            first, second = key.split("_")
            type_keys([*"settings", "spc", *"set", "spc", *"theme", "dot", *first])
            qmp(monitor, "send-key", {
                "keys": [{"type": "qcode", "data": code} for code in ("shift", "minus")],
                "hold-time": 30,
            })
            time.sleep(0.1)
            type_keys([*second, "spc", *value, "ret"])
            if key == "window_shadow":
                deadline = time.monotonic() + 5
                while True:
                    width, pixels = read_framebuffer(monitor)
                    def sample(x, y):
                        i = (width * y + x) * 3
                        return pixels[i:i + 3]
                    # Scanout can catch a partial publication. Require every
                    # corner and every strip to agree in the same capture.
                    try:
                        check_frame(sample, width, len(pixels) // (3 * width), "day", shadow=False)
                    except ValueError:
                        if time.monotonic() >= deadline:
                            raise
                        time.sleep(0.1)
                        continue
                    break
        deadline = time.monotonic() + 5
        while True:
            width, pixels = read_framebuffer(monitor)
            def pixel(x, y):
                i = (width * y + x) * 3
                return pixels[i:i + 3]
            if (pixel(15, WINDOW_TOP - 1) == THEMES["day"]["raised"]
                    and all(pixel(x, WINDOW_TOP + 10) == THEMES["day"]["background"]
                            for x in range(4, 15))):
                if screenshots:
                    path = Path(screenshots).resolve() / "day-square.png"
                    qmp(monitor, "screendump", {"filename": str(path), "format": "png"})
                return
            if time.monotonic() >= deadline:
                raise ValueError("radius zero or shadow off left stale pixels")
            time.sleep(0.1)

    def await_theme(name, terminal="terminal"):
        colours = THEMES[name]
        deadline = time.monotonic() + 8
        mismatch = None
        while time.monotonic() < deadline:
            # Sample one frame so a transition cannot mix two themes.
            width, pixels = read_framebuffer(monitor)
            height = len(pixels) // (3 * width)

            def pixel(x, y):
                offset = (y * width + x) * 3
                return pixels[offset:offset + 3]

            title = pixel(30, WINDOW_TOP + 1)
            cell = terminal_cell(width, pixels)
            if (title == colours["surface"] and title_ink(width, pixels, colours["bright"])
                    and cell == {colours[terminal]}):
                # Scanout can catch a partial publication (#830): the title in the new colours and
                # the frame below it in the old. All of it must be right in the same capture.
                try:
                    if scenario == "save":  # A fresh disk with default component positions.
                        for x, y, role in (
                            (12, 20, "raised"),
                            (tray_rect(width)[0] - 8 - USAGE_WIDTH + 8, 9, "surface"),
                            (tray_rect(width)[0] + 8, 9, "surface"),
                            (clock_rect(width)[0] + 8, 9, "surface"),
                            (dock_x(width) + 10, height - 31, "raised"),
                        ):
                            if pixel(x, y) != colours[role]:
                                raise ValueError(f"{name} {role} at {x},{y}: {pixel(x, y).hex()}")
                    check_frame(pixel, width, height, name)
                except ValueError as error:
                    mismatch = error
                    time.sleep(0.1)
                    continue
                capture(name)
                if scenario == "save":
                    check_pointer(name)
                return
            time.sleep(0.1)
        if mismatch:
            raise mismatch
        raise ValueError(f"desktop and terminal did not show theme {name} ({scenario}): title bar "
                         f"{title.hex()}, terminal {sorted(c.hex() for c in cell)}")

    def cursor_shown(background):
        # The terminal's own first frame: its input cell mixes background
        # and cursor, unlike the desktop or the window placeholder.
        width, pixels = read_framebuffer(monitor)
        y = WINDOW_TOP + MANAGED_TITLE_HEIGHT + MARGIN + PROMPT_ROW * 16
        x = 16 + MARGIN + PROMPT_COL * 8
        cell = {pixels[(line * width + x + dx) * 3:(line * width + x + dx) * 3 + 3]
                for line in range(y, y + 16) for dx in range(8)}
        return background in cell and len(cell) > 1

    def check_accent(expected, label):
        # The first category has a three-pixel selection bar on the open menu.
        inject_key(monitor, "meta_l")
        deadline = time.monotonic() + 5
        while True:
            width, pixels = read_framebuffer(monitor)
            offset = (40 * width + 12) * 3
            if pixels[offset:offset + 3] == bytes.fromhex(expected):
                break
            if time.monotonic() >= deadline:
                raise ValueError(f"{label} accent expected {expected}, found {pixels[offset:offset+3].hex()}")
            time.sleep(0.1)
        if screenshots:
            path = Path(screenshots).resolve() / f"{label}.png"
            qmp(monitor, "screendump", {"filename": str(path), "format": "png"})
        inject_key(monitor, "esc")
        time.sleep(0.25)

    def check_saved_pin(accent):
        # Calculator is pinned first, the running terminal follows it.
        wait_for_frame(monitor, "saved dock order", lambda w, h, pixel:
                       pixel(w // 2 + 18, h - 9) == bytes.fromhex(accent)
                       and pixel(w // 2 - 18, h - 9) != bytes.fromhex(accent))

    initial = "day" if scenario == "persisted" else "night"
    inject_key(monitor, "meta_l")
    time.sleep(0.25)
    inject_key(monitor, "ret")
    deadline = time.monotonic() + 8
    while not cursor_shown(THEMES[initial]["terminal"]):
        if time.monotonic() > deadline:
            raise ValueError(f"terminal did not draw its first frame in theme {initial}")
        time.sleep(0.1)
    await_theme(initial)
    if scenario == "save":
        type_keys([*"theme", "spc", *"set", "spc", *"high", "minus", *"contrast", "ret"])
        await_theme("high-contrast")
    if scenario in ("save", "corrupt"):
        # Live apply: one command, no restart of either process.
        type_keys([*"theme", "spc", *"set", "spc", *"day", "ret"])
        await_theme("day")
    print(f"Settings {scenario}: theme {initial} at start"
          + (", day applied live" if scenario != "persisted" else ""))
    if scenario == "save":
        # A pixel inside the arrow, whose tip is in the screen's corner.
        width, pixels = read_framebuffer(monitor)
        core = pixels[(5 * width + 1) * 3:][:3]
        if core != bytes.fromhex("111827"):
            raise ValueError(f"Day pointer did not use text_bright: {core.hex()}")
        check_accent("155e75", "day-default")
        type_keys([*"settings", "spc", *"set", "spc", *"accent", "equal"])
        qmp(monitor, "send-key", {
            "keys": [{"type": "qcode", "data": key} for key in ("shift", "3")],
            "hold-time": 30,
        })
        time.sleep(0.1)
        type_keys([*"123456", "spc", *"theme", "dot", *"glass", "dot", *"opacity", "equal", *"75", "ret"])
        time.sleep(0.5)
        check_accent("123456", "day-override")
        type_keys([*"settings", "spc", *"set", "spc", *"desktop", "dot", *"dock", "dot", *"pins",
                   "spc", *"calculator", "ret"])
        check_saved_pin("123456")
        check_power_controls(monitor, "apps-restart", "day")
    elif scenario == "persisted":
        check_accent("123456", "day-reboot")
        check_saved_pin("123456")
        type_keys([*"theme", "spc", *"reset", "ret"])
        await_theme("night")
        check_accent("56c8e8", "night-reset")
        check_saved_pin("56c8e8")
        type_keys([*"theme", "spc", *"set", "spc", *"day", "ret"])
        await_theme("day")
        check_accent("155e75", "day-restored")

        def leave_secure_attention(key):
            # Enter the view, then leave it with a key. The view has Night's
            # colours, so wait until its marker is gone.
            qmp(monitor, "send-key", {"keys": [
                {"type": "qcode", "data": key} for key in ("meta_l", "esc")
            ]})
            wait_for_frame(monitor, "secure attention", lambda w, h, pixel:
                           pixel(0, 0) == SYSTEM_GOLD)
            check_secure_attention(monitor, power=True)
            type_keys([key])
            wait_for_frame(monitor, "leaving secure attention", lambda w, h, pixel:
                           pixel(0, 0) != SYSTEM_GOLD)

        # Esc gives the same desktop back; T brings the built-in look too
        # (ADR-0043). The terminal must still take input after both.
        leave_secure_attention("esc")
        await_theme("day")
        # The terminal can follow a light theme; the reset below undoes it.
        type_keys([*"settings", "spc", *"set", "spc", *"theme", "dot", *"terminal", "dot",
                   *"colors", "spc", *"theme", "ret"])
        await_theme("day", terminal="background")
        print("Terminal: dark in Day, light when it follows the theme")
        leave_secure_attention("t")
        await_theme("night")
        print("Secure attention: left with Esc, and with Reset appearance back to Night")
        check_theme_trial(monitor, type_keys, await_theme)
        check_square()
        # Launch Calculator from the restored pin. Its live marker must
        # stay at the same centre alongside the terminal, without a duplicate.
        width, frame = read_framebuffer(monitor)
        height = len(frame) // (3 * width)
        pointer_move(monitor, width // 2 - 18, height - 20)
        pointer_button(monitor, True)
        pointer_button(monitor, False)
        pointer_move(monitor, 18 - width // 2, 20 - height)
        wait_for_frame(monitor, "launch from restored pin", lambda w, h, pixel:
                       all(pixel(w // 2 + dx, h - 9) == bytes.fromhex("155e75") for dx in (-18, 18)))
        print("Dock: launched Calculator from restored pin")
        # The fixed trusted view must still fill every pixel under Day.
        check_power_controls(monitor, "sak-off", "day")



# "Keep this look?" (user/gui-control-server/src/trial_view.rs).
TRIAL_TOP, TRIAL_WIDTH, TRIAL_HEIGHT = 84, 416, 72


def check_theme_trial(monitor, type_keys, await_theme):
    """A look on trial goes away by itself, on a click and on Reset appearance;
    only Super+K keeps it (ADR-0043). Starts in Night and ends in saved Day."""
    marker, buttons = SYSTEM_GOLD, THEMES["night"]["raised"]

    def asks(width, height, pixel):
        left = (width - TRIAL_WIDTH) // 2
        right, bottom = left + TRIAL_WIDTH - 1, TRIAL_TOP + TRIAL_HEIGHT - 1
        return (all(pixel(x, y) == marker for x in (left, right) for y in (TRIAL_TOP, bottom))
                and all(pixel(x, TRIAL_TOP + 41) == buttons for x in (left + 9, right - 9)))

    def quiet(width, height, pixel):
        return not asks(width, height, pixel)

    def start():
        type_keys([*"theme", "spc", *"try", "spc", *"day", "ret"])
        began = time.monotonic()
        wait_for_frame(monitor, "the question about the look on trial", asks)
        await_theme("day")
        return began

    began = start()
    wait_for_frame(monitor, "the end of the trial", quiet, timeout=25)
    waited = time.monotonic() - began
    if not 13 < waited < 20:
        raise ValueError(f"the trial took {waited:.1f} s, not 15")
    await_theme("night")
    print(f"Theme trial: no answer, back to Night after {waited:.0f} s")

    start()
    width, _ = read_framebuffer(monitor)
    # From the top left corner to the middle of "Go back", and home again.
    dx, dy = (width + TRIAL_WIDTH) // 2 - 104, TRIAL_TOP + 52
    pointer_move(monitor, -width, -2000)
    pointer_move(monitor, dx, dy)
    time.sleep(0.6)  # Presses in the first half second do not count.
    pointer_button(monitor, True)
    pointer_button(monitor, False)
    wait_for_frame(monitor, "the answer to go back", quiet, timeout=3)
    pointer_move(monitor, -width, -2000)
    await_theme("night")
    print("Theme trial: Go back returned to Night at once")

    start()
    time.sleep(0.6)
    qmp(monitor, "send-key", {"keys": [{"type": "qcode", "data": key} for key in ("meta_l", "k")]})
    wait_for_frame(monitor, "the answer to keep", quiet, timeout=3)
    time.sleep(16)
    await_theme("day")
    print("Theme trial: Super+K kept Day past the 15 seconds")


def check_glass_pixels(width, name, on, off, opened, plain):
    def pixel(frame, x, y):
        i = (width * y + x) * 3
        return frame[i:i + 3]

    def luminance(rgb):
        def linear(c):
            v = c / 255
            return v / 12.92 if v <= .04045 else ((v + .055) / 1.055) ** 2.4
        return sum(k * linear(c) for k, c in zip((.2126, .7152, .0722), rgb)) + .05

    theme = THEMES[name]
    height = len(on) // (3 * width)
    expected = name != "high-contrast"
    for frame, solid, x, y, role in (
        (on, off, 12, 20, "raised"),
        (on, off, width - 16, 9, "surface"),
        (on, off, tray_rect(width)[0] + 8, 9, "surface"),
        (on, off, tray_rect(width)[0] - 12, 9, "surface"),
        (on, off, dock_x(width) + 10, height - 30, "raised"),
        (opened, plain, 32, 37, "raised"),
    ):
        actual, opaque = pixel(frame, x, y), pixel(solid, x, y)
        if opaque != theme[role] or (actual != opaque) != expected:
            raise ValueError(f"{name} surface {x},{y}: glass {actual.hex()}, off {opaque.hex()}")
        fg, bg = luminance(theme["text"]), luminance(actual)
        if max(fg, bg) / min(fg, bg) < (4.5 if expected else 7):
            raise ValueError(f"{name} insufficient text contrast at {x},{y} on {actual.hex()}")
    def graphical(ink, background, label):
        a, b = luminance(ink), luminance(background)
        if max(a, b) / min(a, b) < 3:
            raise ValueError(f"{name} {label} below 3:1")

    graphical(pixel(opened, 8, 20), pixel(opened, 10, 20), "start outline")
    if expected:
        x = dock_x(width) + 18
        marker = pixel(on, x, height - 34)
        if marker != pixel(opened, 8, 20) or marker != pixel(on, x, height - 33):
            raise ValueError(f"{name} missing two-row dock focus marker")
        graphical(marker, pixel(on, x, height - 32), "dock focus")
    left, top, _, h = tray_rect(width)
    dim = bytes.fromhex({"night": "6b7280", "day": "4b5563", "high-contrast": "e0e0e0"}[name])
    for frame in (on, off):
        if any(pixel(frame, left - 8 - USAGE_WIDTH // 2, y) != dim for y in range(top + 7, top + 17)):
            raise ValueError(f"{name} missing CPU/RAM divider")
        for slot in range(4):
            x = left + 8 + slot * 24
            inks = {pixel(frame, i, j) for i in range(x, x + 16) for j in range(top + 4, top + h - 4)}
            visible = inks.intersection((dim, theme["text"]))
            if pixel(frame, x + 19, top + 21) not in visible:
                raise ValueError(f"{name} tray slot {slot} missing external question mark")
            if not visible:
                raise ValueError(f"{name} tray icon {slot} missing")
            for ink in visible:
                graphical(ink, pixel(frame, x, top + 1), "tray icon")
        if pixel(frame, 30, WINDOW_TOP + 1) != theme["surface"]:
            raise ValueError(f"{name} unexpected glass on default title")
    if width == 1280 and height == 800:
        golden = {"night": "1b242f1f283519202a192029", "day": "babdbfbec2c7cfcfcfcfcfcf",
                  "high-contrast": "00205c00000000205c00205c"}
        region = pixel(on, 12, 20) + pixel(on, width - 16, 9) + pixel(opened, 32, 37) + pixel(opened, 50, 37)
        if region.hex() != golden[name]:
            raise ValueError(f"{name} glass golden {region.hex()}")
    print(f"Glass: {name} mode, title, surface samples and contrast passed")


def check_glass(monitor, folder):
    """Sample the same desktop coordinates across live mode and theme changes."""
    def capture(name):
        time.sleep(0.55)
        if folder:
            path = Path(folder).resolve()
            path.mkdir(parents=True, exist_ok=True)
            qmp(monitor, "screendump", {"filename": str(path / (name + ".png")), "format": "png"})
        return read_framebuffer(monitor)

    def command(line):
        for char in line:
            code = {" ": "spc", ".": "dot", "-": "minus", "[": "bracket_left",
                    "]": "bracket_right", ",": "comma"}.get(char, char)
            keys = ("shift", "apostrophe") if char == '"' else (code,)
            qmp(monitor, "send-key", {
                "keys": [{"type": "qcode", "data": key} for key in keys], "hold-time": 30,
            })
            time.sleep(0.09)
        inject_key(monitor, "ret")
        time.sleep(0.65)

    def menu(name):
        inject_key(monitor, "meta_l")
        result = capture(name)
        inject_key(monitor, "esc")
        time.sleep(0.35)
        return result

    capture("desktop")
    menu("start")
    inject_key(monitor, "meta_l")
    time.sleep(0.5)
    inject_key(monitor, "ret")
    time.sleep(2)
    for name in ("night", "day", "high-contrast"):
        if name != "night":
            command("theme set " + name)
        accent = bytes.fromhex({"night": "56c8e8", "day": "155e75", "high-contrast": "00ffff"}[name])

        # A screen dump can straddle the top-to-bottom theme repaint.
        # Wait for the focused dock marker near the bottom before sampling.
        wait_for_frame(monitor, name + " theme applied", lambda w, h, pixel:
                       pixel(w // 2, h - 9) == accent)
        width, on = capture(name)
        # Sample inside the round buttons, left of their signs and of the
        # pointer, and verify that leaving clears the old highlight.
        right = 16 + launch_extent(width, len(on) // (3 * width))[0]
        error = bytes.fromhex({"night": "ff6b6b", "day": "b91c1c", "high-contrast": "ff9999"}[name])
        row = WINDOW_TOP + BUTTON_ROW
        close, maximize, minimize = (right - centre - 9 for centre in (CLOSE, MAXIMIZE, MINIMIZE))
        raised, bar = THEMES[name]["raised"], THEMES[name]["surface"]
        pointer_move(monitor, right - CLOSE, row)
        wait_for_frame(monitor, "close hover", lambda w, h, pixel:
                       pixel(close, row) == error and pixel(maximize, row) == raised
                       and pixel(24, row) == bar)
        if folder:
            capture(name + "-close")
        pointer_move(monitor, CLOSE - MAXIMIZE, 0)
        wait_for_frame(monitor, "maximize hover", lambda w, h, pixel:
                       pixel(maximize, row) == accent and pixel(close, row) == raised)
        pointer_move(monitor, MAXIMIZE - MINIMIZE, 0)
        wait_for_frame(monitor, "minimize hover", lambda w, h, pixel:
                       pixel(minimize, row) == accent and pixel(maximize, row) == raised)
        if folder:
            capture(name + "-minimize")
        pointer_move(monitor, MINIMIZE + 32, 0)
        wait_for_frame(monitor, "title hover cleared", lambda w, h, pixel:
                       pixel(minimize, row) == raised)
        if name == "night":
            pointer_button(monitor, True)
            pointer_button(monitor, False)
            wait_for_frame(monitor, "inactive title", lambda w, h, pixel:
                           pixel(24, row) == THEMES[name]["background"]
                           and pixel(minimize, row) == THEMES[name]["background"])
            if folder:
                capture("inactive")
            pointer_move(monitor, 40 - right - 32, 0)
            pointer_button(monitor, True)
            pointer_button(monitor, False)
            pointer_move(monitor, -40, -row)
        else:
            pointer_move(monitor, -right - 32, -row)

        def check_edge(frame, thickness):
            offset = (20 * width + 8) * 3
            for i in range(4):
                pos = offset + 3 * i
                if (frame[pos:pos + 3] == accent) != (i < thickness):
                    raise ValueError(f"{name} start outline expected {thickness}px at {i}")

        ink = THEMES[name]["text"]
        if not any(on[(y * width + x) * 3:(y * width + x) * 3 + 3] == ink
                   for y in range(10, 30) for x in range(18, 38)):
            raise ValueError(f"{name} missing start logo foreground")
        check_edge(on, 0)
        pointer_move(monitor, 30, 18)
        check_edge(capture(name + "-hover")[1], 1)
        pointer_button(monitor, True)
        check_edge(capture(name + "-pressed")[1], 3)
        pointer_button(monitor, False)
        pointer_move(monitor, -30, -18)
        check_edge(capture(name + "-click")[1], 2)
        # Hover Places, then cross Settings diagonally towards Pictures.
        # Nothing should launch. The active group stays on Places.
        places = 36 + PROGRAM_GROUPS * 24 + 12
        pointer_move(monitor, 32, places)
        wait_for_frame(monitor, "hover Places", lambda w, h, pixel: pixel(12, places) == accent)
        pointer_move(monitor, 80, 24)
        pointer_move(monitor, 60, 0)
        wait_for_frame(monitor, "diagonal entry focus", lambda w, h, pixel:
                       pixel(12, places) == accent and pixel(12 + MENU_GROUPS_WIDTH, places + 24) == accent)
        capture(name + "-places")
        pointer_move(monitor, -172, -places - 24)
        inject_key(monitor, "esc")
        wait_for_frame(monitor, "start outline cleared", lambda w, h, pixel: pixel(8, 20) != accent)
        _, opened = menu(name + "-menu")
        check_edge(opened, 2)
        command("settings set theme.glass.mode off")
        _, off = capture(name + "-off")
        _, plain = menu(name + "-plain")
        command("settings set theme.glass.mode wallpaper")
        check_glass_pixels(width, name, on, off, opened, plain)
    # Change the order while Terminal is running. It must move to the
    # second pin and must not also appear at the end as another window.
    command('settings set desktop.dock.pins calculator,terminal,echo-grid,halo-deal,ion-weave')
    height = len(on) // (3 * width)
    terminal = width // 2 - 36
    for theme_name, colour in (("high-contrast", "00ffff"), ("day", "155e75"), ("night", "56c8e8")):
        if theme_name != "high-contrast":
            command("theme set " + theme_name)
        accent = bytes.fromhex(colour)
        wait_for_frame(monitor, "focused terminal pin", lambda w, h, pixel:
                       pixel(terminal, h - 9) == accent and pixel(terminal - 36, h - 9) != accent)
        capture(theme_name + "-pins")
    # Right of the pin's middle: the arrow must not cover the marker.
    pointer_move(monitor, terminal + 8, height - 20)
    pointer_button(monitor, True)
    capture("dock-press")
    pointer_button(monitor, False)
    wait_for_frame(monitor, "split minimized marker", lambda w, h, pixel:
                   pixel(terminal - 4, h - 9) == accent and pixel(terminal, h - 9) != accent
                   and pixel(terminal + 4, h - 9) == accent)
    pointer_move(monitor, -36, 0)
    capture("dock-minimized")
    pointer_move(monitor, 36, 0)
    pointer_button(monitor, True)
    pointer_button(monitor, False)
    wait_for_frame(monitor, "restored pin", lambda w, h, pixel: pixel(terminal, h - 9) == accent)
    pointer_move(monitor, -terminal - 8, 20 - height)
    command("settings reset desktop.dock.pins")
    wait_for_frame(monitor, "default pin restored", lambda w, h, pixel: pixel(w // 2, h - 9) == accent)
    print("Dock: pin order, focus, minimize, restore and reset passed")
    command('settings set theme.glass.surfaces ["titlebars"]')
    width, title = capture("titlebars-only")
    i = ((WINDOW_TOP + 1) * width + 30) * 3
    j = (20 * width + 12) * 3
    if title[i:i + 3] == THEMES["night"]["surface"] or title[j:j + 3] != THEMES["night"]["raised"]:
        raise ValueError("titlebar opt-in or surface mask failed")
    for row in (MANAGED_TITLE_HEIGHT - 2, MANAGED_TITLE_HEIGHT - 1):
        pos = ((WINDOW_TOP + row) * width + 20) * 3
        if title[pos:pos + 3] in (THEMES["night"]["surface"], bytes.fromhex("56c8e8")):
            raise ValueError("the glass does not reach the title bar's end")
    command("settings set theme.glass.strength strong")
    _, strong = capture("titlebars-strong")
    span = slice(i, i + 180 * 3)
    if title[span] == strong[span]:
        raise ValueError("strength change did not refresh the blurred copy")
    print("Glass: titlebar opt-in and strength refresh passed")


def check_scale(monitor, percent, screenshot=None):
    """display.scale (ADR-0033 section 8): the desktop and the windows are
    laid out in logical pixels and drawn larger. Opens the terminal from
    the Apps menu and checks that its title bar scaled."""
    scaled = lambda length: length * percent // 100
    deadline = time.monotonic() + 30
    bar, background = THEMES["night"]["surface"], THEMES["night"]["background"]
    # Match Placement::clamp. At 175% on 1280x800 the terminal moves
    # up to leave room for the bottom panel and the 8px resize grip.
    width, pixels = read_framebuffer(monitor)
    logical_width = width * 100 // percent
    logical_height = (len(pixels) // (3 * width)) * 100 // percent
    window_width, window_height = launch_extent(logical_width, logical_height)
    left = max(8, min(16, logical_width - window_width - 8))
    bottom_limit = logical_height - 40 - window_height - MANAGED_TITLE_HEIGHT - 8
    origin = max(TOP_ROW + 8, min(WINDOW_TOP, bottom_limit))
    # Scale both edges independently, as the compositor rounds each down.
    x = scaled(left + 14)  # Between the round corner and the title.
    top = scaled(origin) + 1
    end = scaled(origin + MANAGED_TITLE_HEIGHT)
    # The terminal's own background begins right below the bar.
    rows = (*range(top, end), end, end + 1)
    expected = (bar,) * (end - top) + (background,) * 2
    while True:
        pixel = lambda x, y: pixels[(y * width + x) * 3:(y * width + x) * 3 + 3]
        actual = tuple(pixel(x, y) for y in rows)
        if actual == expected:
            break
        if time.monotonic() > deadline:
            samples = ", ".join(f"y={y} {rgb.hex()} expected {want.hex()}"
                                for y, rgb, want in zip(rows, actual, expected) if rgb != want)
            raise ValueError(f"no scaled title bar at {percent}%: {samples}")
        time.sleep(0.2)
        width, pixels = read_framebuffer(monitor)
    if screenshot:
        qmp(monitor, "screendump", {"filename": str(Path(screenshot).resolve()),
                                    "format": "png"})
    print(f"Scale {percent}%: title bar and terminal drawn at scale")


def check_live_scale(monitor, percent, opened):
    """The terminal that opened at `opened` percent keeps its left edge on the
    screen, and its title bar has the height of the scale in use."""
    x = 16 * opened // 100 + 13 * percent // 100  # Between the round corner and the title.
    bar, rim = THEMES["night"]["surface"], THEMES["night"]["raised"]
    title = MANAGED_TITLE_HEIGHT * percent // 100
    deadline = time.monotonic() + 30
    while True:
        width, pixels = read_framebuffer(monitor)
        column = [pixels[i:i + 3] for i in range(x * 3, len(pixels), width * 3)]
        # From the frame's rim to the terminal's background, and nothing else between them.
        start = next((y for y in range(1, len(column))
                      if column[y] == bar and column[y - 1] == rim), 0)
        end = next((y for y in range(start, len(column)) if column[y] != bar), start)
        if (title <= end - start <= title + 1
                and column[end] == THEMES["night"]["background"]):
            break
        if time.monotonic() > deadline:
            raise ValueError(f"no title bar {title} rows high at {percent}%")
        time.sleep(0.2)
    print(f"Scale {percent}%: the open terminal follows")


def check_guest(args, idle, monitor, input_failure):
    usb_devices = [
        "-device", "pcie-root-port,id=pci-test-port",
        "-device", "nec-usb-xhci,bus=pci-test-port,id=xhci,msi=on",
        "-device", "usb-kbd,bus=xhci.0,port=1",
        "-device", "usb-mouse,bus=xhci.0,port=2",
    ] if args.test_boot_usb else []
    settings_disk = [
        "-boot", "order=d",
        "-device", "pcie-root-port,id=settings-port",
        "-drive", f"if=none,id=settings-disk,format=raw,file={args.settings_disk}",
        "-device", "virtio-blk-pci,bus=settings-port,drive=settings-disk,disable-legacy=on,disable-modern=off",
    ] if args.settings_disk else []
    # A big screen (GUI-097): the firmware picks the EDID preferred mode.
    screen = [
        "-vga", "none", "-device",
        f"VGA,xres={args.screen[0]},yres={args.screen[1]},vgamem_mb=256",
    ] if args.screen else []
    # Virtual devices go past the IOMMU unless told not to.
    unit = {"intel": "intel-iommu", "amd": "amd-iommu,dma-remap=on"}.get(args.iommu)
    iommu = ["-device", unit, "-global", "virtio-device.iommu_platform=on"] if unit else []
    with subprocess.Popen(
        [
            args.qemu, *(["-bios", args.uefi] if args.uefi else []),
            "-M", "q35,i8042=off" if args.test_boot_usb else "q35", "-cpu", "max", "-m", "512M", "-smp", "2",
            "-nic", "none", "-cdrom", args.iso, "-display", "none",
            *usb_devices, *settings_disk, *screen, *iommu, "-serial", "stdio", "-monitor", "none", "-qmp", f"unix:{monitor},server,nowait", "-no-reboot",
        ],
        stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
    ) as qemu, selectors.DefaultSelector() as selector:
        selector.register(qemu.stdout, selectors.EVENT_READ)
        transcript = bytearray()
        # Exercise the general settings endpoint through the real shell.
        theme_steps = {
            "save": [
                (b"theme set pink", b"Unknown theme"),
                (b"settings set theme.corner_radius 11", b"theme.corner_radius = 11"),
                (b"theme export custom", b"Theme exported"),
                (b"theme export day review", b"Theme exported"),
                (b"theme export review", b"Theme file already exists"),
                (b"theme check review", b"Theme valid"),
                (b"theme set review", b"Theme applied"),
                (b"settings get theme.selected", b"day"),
                (b"settings get theme.corner_radius", b"12"),
                (b"theme set custom", b"Theme applied"),
                (b"settings get theme.corner_radius", b"11"),
                (b"theme list", b"  review"),
                (b"theme replace review", b"Theme replaced"),
                (b"theme set day", b"theme.selected = day"),
                (b"theme set review", b"Theme applied"),
                (b"settings get theme.selected", b"night"),
                (b"theme delete custom", b"Theme deleted"),
                (b"settings get theme.corner_radius", b"11"),
                (b"theme replace custom", b"Theme file not found"),
                (b"theme delete day", b"Unknown theme"),
                (b"theme export custom", b"Theme exported"),
                # Fill two listing pages, then reuse a slot at the limit.
                *[(f"theme export q{i}".encode(), b"Theme exported") for i in range(6)],
                (b"theme export extra", b"Saved theme limit reached"),
                (b"theme list", b"  review"),
                (b"theme replace review", b"Theme replaced"),
                (b"theme delete q5", b"Theme deleted"),
                (b"theme export extra", b"Theme exported"),
                (b"theme reset", b"theme.selected = night"),
            ],
            "persisted": [
                (b"theme list", b"  review"),
                (b"theme check review", b"Theme valid"),
            ],
        }.get(args.test_settings, [])
        theme_start = None
        settings_checked = False
        settings_restart_sent = False
        sent = False
        exit_probe_sent = False
        idle_since = None
        keep_open_at = None
        resize_started = False
        old_frame_checked = False
        deferred_checked = False
        first_sample_sent = False
        first_sample_at = None
        second_sample_sent = False
        input_after = None
        recovery_after = None
        retry_failed = False
        replacement_sak_after = None
        recovery_key_sent = False
        sak_requested = False
        overflow_requested = False
        boot_frame = None
        mouse_at = 0.0
        mouse_pressed = False
        mouse_release_at = None
        scale_session = False
        scale_launched = False
        def send(command):
            qemu.stdin.write(command + b"\r")
            qemu.stdin.flush()
        deadline = time.monotonic() + 60
        try:
            while time.monotonic() < deadline:
                if selector.select(timeout=0.1):
                    chunk = os.read(qemu.stdout.fileno(), 4096)
                    if not chunk:
                        break
                    transcript.extend(chunk)
                if args.gui_boot or args.gui_boot_no_tfs:
                    if b"gui-terminal: ready" in transcript and b"gui-launcher: ready" not in transcript:
                        raise ValueError("the boot entry opened a terminal before the launcher")
                    if b"gui-terminal: FAIL" in transcript or b"gui-control-server: FAIL" in transcript:
                        return False
                    if b"gui-launcher: ready" in transcript:
                        if args.gui_boot_no_tfs and b"Boot: no file service" not in transcript:
                            raise ValueError("the missing file service was not reported")
                        check_window_management(monitor, launch=True, check_files=args.gui_boot,
                                                swedish=args.swedish_keymap, missing_fs=args.gui_boot_no_tfs)
                        return True
                    continue
                if args.test_boot_entry or args.test_boot_fallback:
                    if b"gui-control: FAIL" in transcript or b"gui-control-server: FAIL" in transcript:
                        return False
                    if args.test_boot_entry:
                        if b"toren:/>" in transcript and not re.search(
                                rb"Started process [0-9]+ \(gui-control-server\)", transcript):
                            return False
                        if transcript.count(b"gui-control: idle") == 2:
                            check_windows(monitor, [3, 19])
                            check_title_strip(monitor, 16, visible=True)
                            check_title_strip(monitor, 224, visible=True)
                            return True
                    elif (not sent and b"Unknown program: gui-control-server" in transcript
                          and b"toren:/>" in transcript):
                        send(b"display elftest")
                        sent = True
                    elif sent and not recovery_key_sent and re.search(
                            rb"Started process [0-9]+ \(elftest\)", transcript):
                        inject_key(monitor, "a")
                        recovery_key_sent = True
                    elif recovery_key_sent and b"elftest: display OK" in transcript:
                        return True
                    continue
                if args.test_settings:
                    if args.test_settings == "reader":
                        if b"toren:/>" in transcript or b"panic" in transcript:
                            return b"theme-reader: isolation checks passed" in transcript
                        continue
                    if theme_steps:
                        command, expected = theme_steps[0]
                        if theme_start is None:
                            if b"toren:/>" in transcript:
                                theme_start = len(transcript)
                                send(command)
                        elif b"toren:/>" in transcript[theme_start:]:
                            if expected not in transcript[theme_start:]:
                                raise ValueError(f"{command!r} did not return {expected!r}")
                            theme_steps.pop(0)
                            theme_start = None
                        continue
                    if not sent and b"toren:/>" in transcript:
                        send(b"session --desktop gui-control-server")
                        sent = True
                    if args.test_settings in ("clock-save", "clock-persisted"):
                        if not settings_checked and b"gui-launcher: ready" in transcript:
                            check_clock_layout(monitor, args.test_settings == "clock-save")
                            settings_checked = True
                            if args.test_settings == "clock-persisted":
                                return True
                        if settings_checked and b"gui-desktop: clock position saved" in transcript:
                            check_power_controls(monitor, "apps-restart")
                            return True
                        continue
                    if args.test_settings in ("apps-save", "apps-persisted", "layout-seed", "layout-clamped"):
                        if not settings_checked and b"gui-launcher: ready" in transcript:
                            settings_checked = True
                            if args.test_settings != "layout-seed":
                                check_apps_button_layout(monitor, args.test_settings)
                            if args.test_settings in ("apps-persisted", "layout-clamped"):
                                return True
                        saved = (b"gui-desktop: apps button position saved" in transcript
                                 and (args.test_settings != "layout-seed"
                                      or (b"gui-desktop: clock position saved" in transcript
                                          and b"gui-desktop: clock look saved" in transcript)))
                        if settings_checked and saved:
                            if args.test_settings == "apps-save":
                                restart_from_floating_menu(monitor)
                            else:
                                check_power_controls(monitor, "apps-restart")
                            return True
                        continue
                    if settings_checked and b"settings-server: corrupt backup verified" in transcript:
                        if b"settings-server: read retry verified" not in transcript:
                            raise ValueError("settings service did not recover from the simulated read failure")
                        if b"settings-server: late read verified" not in transcript:
                            continue
                        grants_checked = transcript.count(b"gui-settings: endpoint isolation verified")
                        if not settings_restart_sent and grants_checked == 1:
                            inject_key(monitor, "f12")
                            settings_restart_sent = True
                        if settings_restart_sent and grants_checked == 2:
                            if b"gui-control-server: input failure (exit 2)" not in transcript:
                                raise ValueError("settings grant was verified twice without an input-failure restart")
                            return True
                    if not settings_checked and b"settings-server: ready" in transcript and b"gui-launcher: ready" in transcript:
                        if args.test_settings == "corrupt" and b"invalid user settings; using defaults" not in transcript:
                            raise ValueError("corrupt settings were not reported")
                        check_settings(monitor, args.test_settings, args.theme_screenshots)
                        if args.test_settings != "corrupt":
                            return True
                        settings_checked = True
                    continue
                if args.test_glass:
                    if not sent and b"toren:/>" in transcript:
                        send(b"session --desktop gui-control-server")
                        sent = True
                    if b"gui-launcher: ready" in transcript:
                        check_glass(monitor, args.theme_screenshots)
                        return True
                    continue
                if args.test_power_action:
                    if not sent and b"toren:/>" in transcript:
                        send(b"session --desktop gui-control-server")
                        sent = True
                    if b"gui-launcher: ready" in transcript:
                        check_power_controls(monitor, args.test_power_action)
                        return True
                    continue
                if args.test_launcher_start_failure:
                    if b"gui-control-server: FAIL" in transcript or b"gui-launcher: ready" in transcript:
                        return False
                    if not sent and b"toren:/>" in transcript:
                        send(b"session --desktop gui-control-server")
                        sent = True
                    if not sak_requested and b"gui-launcher: disabled" in transcript:
                        width, pixels = read_framebuffer(monitor)
                        height = len(pixels) // (3 * width)
                        location = (20 * width + 12) * 3
                        if pixels[location:location + 3] != bytes.fromhex("10141c"):
                            raise ValueError("the disabled launcher left an Apps button")
                        qmp(monitor, "send-key", {"keys": [
                            {"type": "qcode", "data": key} for key in ("meta_l", "esc")
                        ]})
                        sak_requested = True
                    if b"gui-control-server: secure attention shown" in transcript:
                        check_secure_attention(monitor, power=True)
                        return True
                    continue
                if args.test_launcher_focus:
                    if not sent and b"toren:/>" in transcript:
                        send(b"session --desktop gui-control-server")
                        sent = True
                    if b"gui-launcher: ready" in transcript:
                        def delayed(number):
                            limit = time.monotonic() + 15
                            while transcript.count(b"gui-launcher: worker delayed") < number:
                                if time.monotonic() > limit:
                                    raise ValueError(f"launch {number} did not begin")
                                if selector.select(timeout=0.1):
                                    transcript.extend(os.read(qemu.stdout.fileno(), 4096))
                        # Files starts first by itself, as the desktop (ADR-0081).
                        delayed(1)
                        check_launch_focus(monitor, lambda number: delayed(number + 1))
                        return True
                    continue
                if args.test_launcher_sak:
                    if not sent and b"toren:/>" in transcript:
                        send(b"session --desktop gui-control-server")
                        sent = True
                    if not recovery_key_sent and b"gui-launcher: ready" in transcript:
                        inject_key(monitor, "meta_l")
                        time.sleep(0.3)
                        inject_key(monitor, "ret")
                        recovery_key_sent = True
                    if not sak_requested and b"gui-launcher: worker delayed" in transcript:
                        qmp(monitor, "send-key", {"keys": [
                            {"type": "qcode", "data": key} for key in ("meta_l", "esc")
                        ]})
                        sak_requested = True
                    if b"gui-launcher: completion discarded in SAK" in transcript:
                        shown = transcript.find(b"gui-control-server: secure attention shown")
                        done = transcript.find(b"gui-launcher: worker finished")
                        if not 0 <= shown < done:
                            raise ValueError("the launcher worker delayed Secure Attention")
                        check_secure_attention(monitor, power=True)
                        return True
                    continue
                if args.test_scale:
                    if b"gui-control-server: FAIL" in transcript or b"gui-terminal: FAIL" in transcript:
                        return False
                    if not sent and b"toren:/>" in transcript:
                        send(b"settings set display.scale %d" % args.test_scale)
                        sent = True
                    saved = b"display.scale = %d" % args.test_scale
                    if sent and not scale_session and saved in transcript:
                        send(b"session --desktop gui-control-server")
                        scale_session = True
                    if not scale_launched and b"gui-launcher: ready" in transcript:
                        if b"gui-control-server: scale %d%% (set" % args.test_scale not in transcript:
                            raise ValueError("the compositor did not take the saved scale")
                        inject_key(monitor, "meta_l")
                        time.sleep(0.25)
                        inject_key(monitor, "ret")
                        scale_launched = True
                    if scale_launched and b"gui-terminal: ready" in transcript:
                        check_scale(monitor, args.test_scale, args.screenshot)
                        # A new scale shows at once, and the old one gives the window its old frame.
                        for percent in (100, 200):
                            send(b"settings set display.scale %d" % percent)
                            check_live_scale(monitor, percent, args.test_scale)
                        send(b"settings set display.scale %d" % args.test_scale)
                        check_scale(monitor, args.test_scale)
                        print("Scale: three changes without a restart of the desktop")
                        return True
                    continue
                if args.test_window_management or args.test_launcher or args.test_terminal_resize:
                    if b"gui-control-server: FAIL" in transcript or b"gui-terminal: FAIL" in transcript:
                        return False
                    if not sent and b"toren:/>" in transcript:
                        command = b"session --desktop gui-control-server"
                        send(command if args.test_launcher or args.test_terminal_resize else command + b" terminal")
                        sent = True
                    launch = args.test_launcher or args.test_terminal_resize
                    ready = b"gui-launcher: ready" if launch else b"gui-terminal: ready"
                    if ready in transcript:
                        try:
                            check_window_management(monitor, launch=launch, resize=args.test_terminal_resize)
                        except ValueError:
                            os.set_blocking(qemu.stdout.fileno(), False)
                            sys.stderr.buffer.write(qemu.stdout.read() or b"")
                            raise
                        return True
                    continue
                if args.test_desktop_panel or args.test_wallpaper or args.test_wallpaper_timeout:
                    if b"gui-control-server: FAIL" in transcript:
                        return False
                    # Keep the original opaque logo alpha and clock fixtures.
                    # Glass has its own live toggle and golden pixel suite.
                    if args.test_wallpaper and not args.screen:
                        if not scale_session and b"toren:/>" in transcript:
                            send(b"settings set theme.glass.mode off")
                            scale_session = True
                        if b"theme.glass.mode = off" not in transcript:
                            continue
                    if not sent and b"toren:/>" in transcript:
                        command = (b"session --desktop gui-control-server" if args.test_wallpaper
                                   else b"display gui-control-server --desktop")
                        send(command)
                        sent = True
                    ready = b"gui-launcher: ready" if args.test_wallpaper else b"gui-desktop: ready"
                    if ready in transcript:
                        if args.test_wallpaper_timeout and b"Wallpaper decoder timed out" not in transcript:
                            raise ValueError("the wallpaper decoder deadline did not fire")
                        if args.screen:
                            check_big_wallpaper(monitor, args.screen)
                        else:
                            check_desktop_panel(monitor, wallpaper=args.test_wallpaper)
                        return True
                    continue
                if input_failure and not exit_probe_sent and b"toren:/>" in transcript:
                    send(b"run --json gui-control-server")
                    exit_probe_sent = True
                probe = re.search(rb'\{"ok":true,"pid":[0-9]+,"program":"gui-control-server",'
                                  rb'"status":"exited","code":([0-9]+),', transcript)
                if input_failure and probe is not None and probe[1] != b"2":
                    raise ValueError(f"input failure exit status: {probe[1]!r}")
                if args.test_boot_usb and b"toren:/>" in transcript and not sent:
                    if not re.search(rb"Started process [0-9]+ \(gui-control-server\)", transcript):
                        raise ValueError("the boot entry did not start the compositor")
                    sent = True
                if (not sent and b"toren:/>" in transcript
                        and (not input_failure or probe is not None)):
                    if idle:
                        send(b"session gui-control-server gui-control-client gui-control-client-alt")
                    else:
                        send(b"pair gui-control gui-control-server gui-control-client")
                    sent = True
                if re.search(rb"gui-control(?:-server)?: FAIL[^\r\n]*[\r\n]", transcript):
                    break
                if idle:
                    if idle_since is None and transcript.count(b"gui-control: idle") == 2:
                        if args.test_budget:
                            if (transcript.count(b"gui-control-server: test buffer budget=3") != 1
                                    or transcript.count(b"gui-control-server: out-of-range window rejected") != 1
                                    or transcript.count(b"gui-control: second buffer accepted") != 1
                                    or transcript.count(b"gui-control: second buffer hit shared limit") != 1):
                                raise ValueError("two clients did not jointly fill the three-buffer limit")
                            print("Shared buffer budget: three registrations accepted, fourth rejected")
                        check_windows(monitor, [1, 17] if args.test_budget else [3, 19])
                        if not args.test_budget:
                            check_title_strip(monitor, 16, visible=True)
                            check_title_strip(monitor, 224, visible=True)
                        if args.test_close:
                            check_close_flow(monitor)
                            return True
                        if args.test_resize:
                            inject_key(monitor, "f8")
                            resize_started = True
                        if args.test_close_resize:
                            inject_key(monitor, "f9")
                            inject_key(monitor, "f10")
                        if args.test_boot_usb:
                            boot_frame = read_framebuffer(monitor)
                        idle_since = time.monotonic()
                    if args.test_close_resize:
                        if keep_open_at is None and b"gui-control: keep-open answered" in transcript:
                            check_windows(monitor, [3, 19])
                            keep_open_at = time.monotonic()
                            inject_key(monitor, "f9")
                            inject_key(monitor, "f8")
                        if keep_open_at is not None and not old_frame_checked and b"gui-control: resize pending" in transcript:
                            check_windows(monitor, [3, 19])
                            old_frame_checked = True
                        # Verify both windows after the old client's 12-second exit.
                        if (keep_open_at is not None and time.monotonic() - keep_open_at >= 14
                                and b"gui-control: resized" in transcript):
                            if not old_frame_checked or b"gui-control: resize deferred" in transcript:
                                raise ValueError("two-window flow did not preserve the old frame before resize")
                            check_resized(monitor)
                            check_title_strip(monitor, 224, visible=True)
                            return True
                        continue
                    if resize_started:
                        if not old_frame_checked and b"gui-control: resize pending" in transcript:
                            check_windows(monitor, [3, 19])
                            old_frame_checked = True
                            inject_key(monitor, "f10")
                            time.sleep(0.2)
                            inject_key(monitor, "f10")
                        if not deferred_checked and b"gui-control: resize deferred" in transcript:
                            width, pixels = read_framebuffer(monitor)
                            start = (16 * width + 16) * 3
                            if pixels[start:start + 3] != bytes.fromhex("10141c"):
                                raise ValueError("deferred resize replaced the trusted close prompt")
                            deferred_checked = True
                            inject_key(monitor, "w")
                        if b"gui-control: resized" in transcript:
                            if not old_frame_checked or not deferred_checked:
                                raise ValueError("resize committed without verifying the old frame and deferral")
                            check_resized(monitor)
                            return True
                        continue
                    if (idle_since is not None and not first_sample_sent
                            and time.monotonic() - idle_since >= 0.1
                            and (not args.test_boot_usb or (
                                b"xhci-driver: keyboard input active" in transcript
                                and transcript.count(b"report ring armed") >= 2))):
                        send(b"ps --json")
                        first_sample_sent = True
                    if first_sample_sent and input_after is None:
                        samples = idle_samples(transcript)
                        if len(samples) == 1 and first_sample_at is None:
                            first_sample_at = time.monotonic()
                        if (len(samples) == 1 and not second_sample_sent
                                and time.monotonic() - first_sample_at >= (6.0 if input_failure else 1.0)):
                            send(b"ps --json")
                            second_sample_sent = True
                        if len(samples) == 2:
                            if args.test_trace and samples[0][2] == 0:
                                raise ValueError("test build did not trace startup wakeups")
                            if samples[0][2] != samples[1][2]:
                                raise ValueError(f"idle compositor woke: {samples}")
                            if samples[0][:2] != samples[1][:2]:
                                raise ValueError(f"idle compositor CPU advanced: {samples}")
                            if boot_frame is not None and read_framebuffer(monitor) != boot_frame:
                                raise ValueError("serial output changed the compositor framebuffer")
                            input_after = len(transcript)
                            metric = "0 wakes and 0 ms CPU delta" if args.test_trace else "0 ms CPU delta"
                            seconds = 6 if input_failure else 1
                            print(f"Idle compositor: {metric} over at least {seconds} second(s) "
                                  "with two blocked clients")
                            if args.test_trace and not args.test_boot_usb:
                                inject_key(monitor, "f12" if input_failure else "a")
                            elif not args.test_budget and not args.test_boot_usb:
                                if b"test buffer budget=" in transcript or b"gui-control-server: wake" in transcript or b"gui-control-server: input key" in transcript:
                                    raise ValueError("unexpected test configuration in the standard build")
                                # A regular session stays alive waiting for a future restart.
                                return True
                if args.test_trace and not input_failure and input_after is not None:
                    after_input = transcript[input_after:]
                    if args.test_boot_usb and not sak_requested:
                        # ABI: axis X and left button each have code 0.
                        if not mouse_pressed:
                            if b"gui-control-server: pointer motion code=0 value=7\r\n" in after_input:
                                qmp(monitor, "input-send-event", {"events": [
                                    {"type": "btn", "data": {"button": "left", "down": True}},
                                ]})
                                mouse_pressed = True
                            elif time.monotonic() - mouse_at >= 0.2:
                                qmp(monitor, "input-send-event", {"events": [
                                    {"type": "rel", "data": {"axis": "x", "value": 7}},
                                ]})
                                mouse_at = time.monotonic()
                        elif (mouse_release_at is None
                              and b"gui-control-server: pointer button code=0 value=1\r\n" in after_input):
                            mouse_release_at = len(transcript)
                            qmp(monitor, "input-send-event", {"events": [
                                {"type": "btn", "data": {"button": "left", "down": False}},
                            ]})
                    if args.test_boot_usb:
                        release = b"gui-control-server: pointer button code=0 value=0\r\n"
                        input_seen = mouse_release_at is not None and release in transcript[mouse_release_at:]
                    else:
                        input_seen = b"gui-control-server: input key" in after_input
                    if not sak_requested and input_seen:
                        sak_requested = True
                        qmp(monitor, "send-key", {"keys": [
                            {"type": "qcode", "data": key} for key in ("meta_l", "esc")
                        ]})
                    if (sak_requested and not overflow_requested
                            and b"gui-control-server: secure attention shown" in after_input):
                        check_secure_attention(monitor)
                        overflow_requested = True
                        inject_key(monitor, "f11")
                if args.test_trace and input_after is not None:
                    after_input = transcript[input_after:]
                    if b"gui-control-server: input unbind failed" in after_input:
                        raise ValueError("the live input source could not be unbound")
                    if (replacement_sak_after is None and b"Session restarted compositor " in after_input
                            and after_input.count(b"gui-control: reconnected") == 2):
                        check_windows(monitor, [3, 19])
                        replacement_sak_after = len(transcript)
                        qmp(monitor, "send-key", {"keys": [
                            {"type": "qcode", "data": key} for key in ("meta_l", "esc")
                        ]})
                    if (replacement_sak_after is not None and not retry_failed
                            and b"gui-control-server: secure attention shown" in transcript[replacement_sak_after:]):
                        check_secure_attention(monitor)
                        print("Replacement compositor handled secure attention")
                        retry_failed = True
                        inject_key(monitor, "f12")
                    if (recovery_after is None and retry_failed
                            and after_input.count(b"gui-control-server: input failure (exit 2)") == 2
                            and after_input.count(b"Session restarted compositor ") == 1
                            and (input_failure or (overflow_requested
                                and b"gui-control-server: input overflow; keys released" in after_input))
                            and transcript.count(b"gui-control: OK") == 2):
                        recovery_after = len(transcript)
                        send(b"display elftest")
                    if recovery_after is not None:
                        recovery = transcript[recovery_after:]
                        if not recovery_key_sent and re.search(
                                rb"Started process [0-9]+ \(elftest\)", recovery):
                            recovery_key_sent = True
                            inject_key(monitor, "a")
                        if recovery_key_sent and b"elftest: display OK" in recovery:
                            print("Both clients reconnected; the console recovered display and input")
                            return True
                if (sent and transcript.count(b"gui-control: OK") == (2 if idle else 1)
                        and b"gui-control-server: peer closed" in transcript):
                    if not args.test_budget and b"test buffer budget=" in transcript:
                        raise ValueError("test buffer budget in the standard build")
                    if not args.test_trace and (b"gui-control-server: wake" in transcript
                                                or b"gui-control-server: input key" in transcript):
                        raise ValueError("unexpected test tracing in the standard build")
                    if not idle:
                        return True
                    return input_after is not None and not args.test_trace
            return False
        except ValueError:
            save_failure(monitor)
            raise
        finally:
            sys.stdout.write(transcript.decode("utf-8", errors="replace"))
            if qemu.poll() is None:
                qemu.terminate()
                try:
                    qemu.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    qemu.kill()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("iso")
    parser.add_argument("--qemu", default="qemu-system-x86_64")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--test-window-management", action="store_true")
    mode.add_argument("--test-glass", action="store_true")
    mode.add_argument("--test-launcher", action="store_true")
    mode.add_argument("--test-scale", type=int, choices=(125, 150, 175, 200))
    parser.add_argument("--theme-screenshots", help="with --test-settings save or --test-glass: capture comparison PNGs")
    parser.add_argument("--screenshot", help="with --test-scale: save a PNG here")
    mode.add_argument("--test-settings", choices=(
        "reader", "save", "persisted", "corrupt", "clock-save", "clock-persisted",
        "apps-save", "apps-persisted", "layout-seed", "layout-clamped"))
    parser.add_argument("--settings-disk")
    mode.add_argument("--test-power-action", choices=("apps-restart", "sak-off"))
    mode.add_argument("--test-terminal-resize", action="store_true")
    mode.add_argument("--test-launcher-sak", action="store_true")
    mode.add_argument("--test-launcher-focus", action="store_true")
    mode.add_argument("--test-launcher-start-failure", action="store_true")
    mode.add_argument("--test-desktop-panel", action="store_true")
    mode.add_argument("--test-wallpaper", action="store_true")
    mode.add_argument("--test-wallpaper-timeout", action="store_true")
    mode.add_argument("--test-trace", action="store_true")
    mode.add_argument("--test-budget", action="store_true")
    mode.add_argument("--test-close", action="store_true")
    mode.add_argument("--test-resize", action="store_true")
    mode.add_argument("--test-close-resize", action="store_true")
    mode.add_argument("--gui-boot", action="store_true")
    mode.add_argument("--gui-boot-no-tfs", action="store_true")
    mode.add_argument("--test-boot-entry", action="store_true")
    mode.add_argument("--test-boot-fallback", action="store_true")
    parser.add_argument("--test-boot-usb", action="store_true")
    parser.add_argument("--swedish-keymap", action="store_true")
    parser.add_argument("--iommu", nargs="?", const="intel", choices=("intel", "amd"),
        help="with an IOMMU in front of every device, Intel's unless said; amd takes QEMU 10.2")
    parser.add_argument("--screen", type=lambda text: tuple(int(n) for n in text.split("x")),
                        help="with --test-wallpaper: screen size, e.g. 3840x2160")
    parser.add_argument("--uefi", help="boot with this UEFI firmware (e.g. OVMF.fd)")
    args = parser.parse_args()
    if args.swedish_keymap and not args.gui_boot:
        parser.error("--swedish-keymap requires --gui-boot")
    if bool(args.test_settings) != bool(args.settings_disk):
        parser.error("--test-settings and --settings-disk must be used together")
    if args.test_settings:
        sys.exit(0 if check(args) else "settings service test failed")
    if args.test_glass or args.test_power_action or args.test_scale or args.test_window_management or args.test_desktop_panel or args.test_wallpaper or args.test_wallpaper_timeout or args.test_launcher or args.test_launcher_sak or args.test_launcher_focus or args.test_launcher_start_failure or args.test_terminal_resize:
        sys.exit(0 if check(args) else "managed desktop test failed")
    if args.test_boot_usb:
        args.test_trace = True
        sys.exit(0 if check(args, idle=True) else "GUI USB boot test failed")
    if args.gui_boot or args.gui_boot_no_tfs or args.test_boot_entry or args.test_boot_fallback:
        sys.exit(0 if check(args) else "GUI boot entry test failed")
    if ((not args.test_budget and not check(args)) or not check(args, idle=True)
            or (args.test_trace and not check(args, idle=True, input_failure=True))):
        sys.exit("GUI control IPC smoke test failed")
