#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Boot Toren OS in QEMU, start one app and drive it: a harness for app tests.

Nothing here knows a particular app. It needs:

- an ISO built with the app's trace feature, `make iso
  APP_FEATURES=<id>/test-trace` (the app's `Cargo.toml` has
  `test-trace = ["toren-app/test-trace"]`). The app then prints its
  semantic tree on the serial port after every frame that changed it:

      <id>: semantics [Role "name" x,y,width,height flags] ...

  one line per change; the name is a Rust string literal; bounds are
  **logical pixels relative to the window's content** (below the title bar),
  the same numbers as `SemanticNode::bounds` in a headless test; flags are
  any of ` focused`, ` selected`, ` disabled`, ` checked`;
- the compositor's `test-menu-trace` in the same ISO (`make iso
  USER_FEATURES=gui-control-server/test-menu-trace APP_FEATURES=...`): it prints
  where the pointer is after every batch of motion (`gui-pointer: <x> <y>`);
- `qemu-system-x86_64` (KVM not needed) and, for BIOS boot, nothing else.

How it works, so a check can do the same by hand:

1. QEMU: `-M q35 -cpu max -m 1G -smp 2 -nic none -cdrom ISO -display none
   -serial stdio -monitor none -qmp unix:SOCKET,server,nowait -no-reboot`.
   The default boot entry ("Toren OS") boots to the shell on the serial
   port; no boot menu keys are needed.
2. Wait for the prompt `toren:/>`, then send `session --desktop
   gui-control-server <id>` (plus `\\r`): the desktop opens with the app as
   its only window, with the grants of its manifest. `Toren.launch` opens it
   through the Apps menu instead (needs the compositor's `test-menu-trace`, see
   its docstring).
3. The first window's content starts at logical (16, 96): 16 from the
   left, the 40-pixel top row, 16 more, and the 40-pixel title bar
   (`user/gui-control-server/src/placement.rs`). The pointer is a PS/2
   mouse that moves in logical pixels at every `display.scale`, so screen
   point = (16 + x, 96 + y) for a node's (x, y). `Toren.home()` reads where
   the pointer is and moves it to the top left corner. Every move waits for
   the compositor to report the pointer there, so a click never overtakes
   the motion before it (GUI-153): QEMU sends a button at once but a long
   motion in parts, and never push the pointer into a screen edge to
   learn its position, since motion merged across the edge ends elsewhere.
4. Input goes through QMP: `send-key` with QEMU key names (`ret`, `esc`,
   `kp_add`, `a`, `shift`...), `input-send-event` with `rel` axes and `btn`
   events. Each event is followed by a short pause so that press, motion and
   release reach the app as separate events.
5. Never sleep to wait for a result: under QEMU without KVM a large window
   can take a second or more per frame, and the trace only changes after a
   frame. Wait for the tree (`wait`, `wait_for`) with a timeout instead.

A disk that outlives one run (for `toren_app::data`): with no disk the file
service keeps its pool in RAM. `Toren(iso, disk=PATH)` adds `-device
pcie-root-port,id=virtio-port -drive if=none,id=tfs-disk,format=raw,file=PATH
-device virtio-blk-pci,bus=virtio-port,drive=tfs-disk,disable-legacy=on,
disable-modern=off -boot order=d`, after creating PATH as a blank 64 MiB file
if it does not exist. The file service formats a blank virtio disk on the
first boot (`tfs-server: TFS volume 'home' created on disk`) and mounts it on
the next (`tfs-server: mounted TFS volume 'home' from disk`); `toren.pool` is
"created" or "mounted", and anything else raises. Two `with Toren(iso,
disk=PATH)` blocks one after the other run the app twice, as two processes,
on the same data. Use `launch`, not `start`: only a window the launcher
started gets a data folder.

A worked example (calculator; any app works the same way):

    from toren_qemu import Toren
    with Toren("build/toren-x86_64.iso") as toren:
        toren.start("calculator")
        toren.click(toren.find("Button", "7"))
        toren.key("kp_add")
        toren.click(toren.find("Button", "5"))
        # Keypad Enter: plain Enter would press the focused button "5" again
        # (App::key, "Where a key goes").
        toren.key("kp_enter")
        toren.wait_for("Status", "12")
        # Keyboard focus is in the trace too:
        assert toren.focused().name == "5"
        # A drag (for a canvas): press on one node, move in steps, release on another.
        # toren.drag(toren.find("Cell", "Pile 1, 3 cards"), toren.find("Cell", "Pile 2, 0 cards"))

Run on its own it is a smoke test: `apps/toren_qemu.py ISO ID` starts the app
and prints its first semantic tree.
"""

import argparse
import json
import os
import re
import selectors
import socket
import subprocess
import sys
import tempfile
import time
from collections import namedtuple

# A blank disk image made by `Toren(disk=...)`: room for the pool, small to create.
DISK_SIZE = 64 * 1024 * 1024

# Where the first window's content starts, in logical pixels
# (placement.rs: TOP_ROW 40, first window at offset 16, TITLE 40).
CONTENT = (16, 40 + 16 + 40)
# A window from the Apps menu opens one step (24, 24) further in.
LAUNCHED = (16 + 24, 40 + 16 + 24 + 40)
NODE = re.compile(r'\[([A-Za-z]+) "((?:[^"\\]|\\.)*)" (-?[0-9]+),(-?[0-9]+),([0-9]+),([0-9]+)([a-z ]*)\]')
PAUSE = 0.15

Node = namedtuple("Node", "role name x y width height flags")
Node.center = lambda self: (self.x + self.width // 2, self.y + self.height // 2)


def unescape(name):
    """A Rust `{:?}` string's content as text."""
    return re.sub(r"\\u\{([0-9a-f]+)\}|\\(.)",
                  lambda m: chr(int(m.group(1), 16)) if m.group(1)
                  else {"n": "\n", "t": "\t", "r": "\r", "0": "\0"}.get(m.group(2), m.group(2)),
                  name)


def parse(line):
    """The nodes of one `semantics` line, window first."""
    return [Node(role, unescape(name), int(x), int(y), int(w), int(h), set(flags.split()))
            for role, name, x, y, w, h, flags in NODE.findall(line)]


class Toren:
    def __init__(self, iso, qemu="qemu-system-x86_64", scale=100, memory="1G", disk=None,
                 screen=None, devices=()):
        """`disk`: a path to a raw image for the file service (see "A disk
        that outlives one run" in the module docstring), or None for a pool
        in RAM that is gone when QEMU stops."""
        self.iso, self.qemu_binary, self.scale, self.memory = iso, qemu, scale, memory
        self.disk = disk
        # (width, height) of the output, such as (3840, 2160); None: QEMU's
        # default VGA, 1280x800.
        self.screen = screen
        # More QEMU arguments, such as a USB controller with a stick.
        self.devices = devices
        self.pool = None
        self.transcript = bytearray()
        self.app = None
        self.cursor = None
        self.content = CONTENT

    # Lifetime -----------------------------------------------------------

    def __enter__(self):
        self.directory = tempfile.TemporaryDirectory(prefix="toren-qemu-")
        self.monitor = os.path.join(self.directory.name, "qmp")
        devices = list(self.devices)
        if self.disk is not None:
            if not os.path.exists(self.disk):
                # Blank: the file service formats it (a virtio test disk only).
                with open(self.disk, "wb") as image:
                    image.truncate(DISK_SIZE)
            devices += ["-device", "pcie-root-port,id=virtio-port",
                       "-drive", f"if=none,id=tfs-disk,format=raw,file={self.disk}",
                       "-device", "virtio-blk-pci,bus=virtio-port,drive=tfs-disk,"
                       "disable-legacy=on,disable-modern=off",
                       "-boot", "order=d"]
        if self.screen is not None:
            # The firmware picks the EDID preferred mode (as user/check-gui-control.py).
            devices += ["-vga", "none", "-device",
                        f"VGA,xres={self.screen[0]},yres={self.screen[1]},vgamem_mb=256"]
        self.qemu = subprocess.Popen(
            [self.qemu_binary, "-M", "q35", "-cpu", "max", "-m", self.memory, "-smp", "2",
             "-nic", "none", *(["-cdrom", self.iso] if self.iso else []), "-display", "none",
             "-serial", "stdio", "-monitor", "none",
             "-qmp", f"unix:{self.monitor},server,nowait", "-no-reboot", *devices],
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        self.selector = selectors.DefaultSelector()
        self.selector.register(self.qemu.stdout, selectors.EVENT_READ)
        try:
            self.wait_serial(b"toren:/>", timeout=120)
            if self.disk is not None:
                self.pool = self.disk_pool()
            if self.scale != 100:
                self.shell(f"settings set display.scale {self.scale}")
                self.wait_serial(f"display.scale = {self.scale}".encode())
        except BaseException:
            self.__exit__(*sys.exc_info())
            raise
        return self

    def __exit__(self, kind, error, trace):
        if kind is not None:
            sys.stderr.buffer.write(bytes(self.transcript[-4000:]))
        self.qemu.kill()
        self.qemu.wait()
        self.directory.cleanup()
        return False

    # Serial -------------------------------------------------------------

    def pump(self):
        if self.selector.select(timeout=0.1):
            chunk = os.read(self.qemu.stdout.fileno(), 4096)
            if not chunk:
                raise RuntimeError("QEMU exited")
            self.transcript.extend(chunk)

    def wait_serial(self, text, timeout=60, after=0):
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            self.pump()
            if text in self.transcript[after:]:
                return
        raise TimeoutError(f"no {text!r} on the serial port")

    def disk_pool(self, timeout=60):
        """How the file service took the disk: "created" (it was blank) or
        "mounted" (it holds the pool of an earlier run). Raises when the
        files went to RAM instead, with the file service's reason."""
        answers = {b"tfs-server: TFS volume 'home' created on disk": "created",
                   b"tfs-server: mounted TFS volume 'home' from disk": "mounted"}
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            for text, answer in answers.items():
                if text in self.transcript:
                    return answer
            if b"files are kept in RAM" in self.transcript:
                break
            self.pump()
        warnings = [line for line in bytes(self.transcript).decode(errors="replace")
                    .splitlines() if line.startswith("tfs-server: WARNING")]
        raise RuntimeError(f"the pool is not on {self.disk}: {warnings or 'no tfs-server line'}")

    def shell(self, line):
        """A line for the shell on the serial port."""
        self.qemu.stdin.write(line.encode() + b"\r")
        self.qemu.stdin.flush()

    # The app --------------------------------------------------------------

    def start(self, app, timeout=90):
        """Open `app` as the desktop's only window; its first tree."""
        self.app = app
        self.shell(f"session --desktop gui-control-server {app}")
        nodes = self.wait(lambda nodes: True, timeout=timeout)
        self.home()
        self.focus()
        return nodes

    def launch(self, app, timeout=90):
        """Open `app` the way a user does: the full desktop, then the Apps
        menu by keyboard (Super, Home, then Down through Programs until the entry
        whose manifest id is `app`, then Enter). Needs an ISO whose
        compositor has `test-menu-trace` (`USER_FEATURES=gui-control-server/test-menu-trace`,
        as the apps CI job builds it; `test-trace` includes it):
        it prints `gui-menu: <group id> app:<id>` after every menu key, so the
        walk never depends on the language, the category order or pixels.
        Its first tree."""
        self.shell("session --desktop gui-control-server")
        self.wait_serial(b"gui-launcher: ready", timeout=timeout)
        return self.open(app, timeout)

    def open(self, app, timeout=90):
        """`launch` on a desktop that is there already, with or without other windows."""
        self.app = app
        mark = len(self.transcript)
        self.key("meta_l")
        self.wait_menu(after=mark)
        # The menu opens on the terminal; Home goes to the first entry.
        mark = len(self.transcript)
        self.key("home")
        self.wait_menu(after=mark)
        target = f"app:{app}"
        last = None
        for _ in range(200):
            line = self.menu_line(after=mark)
            if line and line.endswith(target):
                break
            if line is not None and line == last:
                raise LookupError(f"{app} is not in the Apps menu ({line})")
            last = line
            mark = len(self.transcript)
            self.key("down")
            self.wait_menu(after=mark)
        # An earlier window of the same app has a tree in the transcript too: keys sent on that one's word
        # would go to the window that still has the focus.
        mark = len(self.transcript)
        self.key("ret")
        nodes = self.wait(lambda nodes: True, timeout=timeout, after=mark)
        self.placed(nodes)
        return nodes

    def placed(self, nodes):
        """Where the desktop puts a new window with this tree."""
        self.cursor = None
        # A tall window opens higher up: it keeps 8 pixels free above the dock's row of 40 (`clamp` in placement.rs).
        screen = (self.screen or (1280, 800))[1] * 100 // self.scale
        # An app's own title bar (gui/src/app/header.rs) is part of its content: its last button is in the corner.
        corner = (0, 40, nodes[0].width)
        own = any(n.role == "Button" and (n.y, n.height, n.x + n.width) == corner for n in nodes)
        top = LAUNCHED[1] - (40 if own else 0)
        self.content = LAUNCHED[0], min(top, screen - 40 - 8 - nodes[0].height)

    def start_installed(self, app):
        """Start the installed Linux app `app` on a desktop that is there already, from the Apps menu. Where it is in the
        transcript: such an app has no tree."""
        def press(key):
            mark = len(self.transcript)
            self.key(key)
            self.wait_menu(after=mark)
            return self.menu_line(after=mark)

        press("meta_l")
        line = press("left")
        for _ in range(20):
            if line.startswith("linux "):
                break
            line = press("down")
        else:
            raise LookupError(f"no installed apps in the Apps menu ({line})")
        line, last = press("right"), None
        while not line.endswith(f"app:{app}"):
            if line == last:
                raise LookupError(f"{app} is not in the Apps menu ({line})")
            line, last = press("down"), line
        mark = len(self.transcript)
        self.key("ret")
        self.cursor = None
        return mark

    def menu_line(self, after=0):
        """The newest whole `gui-menu:` line after transcript offset `after`."""
        complete = self.transcript[after:self.transcript.rfind(b"\n") + 1]
        start = complete.rfind(b"gui-menu: ")
        if start < 0:
            return None
        return complete[start + 10:].split(b"\n", 1)[0].decode().strip()

    def wait_menu(self, after, timeout=10):
        deadline = time.monotonic() + timeout
        while self.menu_line(after) is None:
            if time.monotonic() > deadline:
                raise TimeoutError("no gui-menu line (compositor without test-menu-trace?)")
            self.pump()

    def focus(self):
        """Give the window keyboard focus: a click on its title bar."""
        self.point(8, -18)
        self.button(True)
        self.button(False)
        time.sleep(0.5)  # two title clicks within 500 ms would maximize

    def tree(self, after=0):
        """The app's newest semantic tree (window first) after transcript offset `after`, or None."""
        marker = f"{self.app}: semantics".encode()
        # Only whole lines: the newest one may still be arriving.
        complete = self.transcript[:self.transcript.rfind(b"\n") + 1]
        start = complete.rfind(marker, after)
        if start < 0:
            return None
        line = complete[start:].split(b"\n", 1)[0]
        return parse(line.decode(errors="replace"))

    def wait(self, check, timeout=30, after=0):
        """Wait until `check(nodes)` is true for the newest tree; the tree."""
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            self.pump()
            if f"{self.app}: FAIL".encode() in self.transcript:
                raise RuntimeError(f"{self.app} failed")
            nodes = self.tree(after)
            if nodes and check(nodes):
                return nodes
        raise TimeoutError(f"timed out; last tree: {self.tree()}")

    def wait_for(self, role, name, flag=None, timeout=30):
        """Wait until a node with this role and name (and flag) exists."""
        return self.wait(lambda nodes: any(
            n.role == role and n.name == name and (flag is None or flag in n.flags)
            for n in nodes), timeout)

    def find(self, role, name):
        """The node with this role and exact name in the newest tree."""
        for node in self.tree() or []:
            if node.role == role and node.name == name:
                return node
        raise LookupError(f"no {role} {name!r} in {self.tree()}")

    def focused(self):
        return next((n for n in self.tree() or [] if "focused" in n.flags), None)

    def tab_to(self, there):
        """The keyboard to the widget that `there(node)` is true for."""
        for _ in range(20):
            self.pump()
            if (at := self.focused()) and there(at):
                return
            self.key("tab")
            time.sleep(0.5)
        raise TimeoutError(f"no such widget: {self.tree()}")

    def set_right(self, right, name, on):
        """Allow the app `name` something, or not, in the list of what every app may do. It must be the first of those that
        ask for this, and no app is installed. Needs powerbox/test-trace."""
        app, button = self.app, "Allow" if on else "Don’t allow"
        # The list is the last entry of the Settings group, the third in the menu.
        for key in ("meta_l", "left", "down", "down", "right", "down", "down", "down"):
            mark = len(self.transcript)
            self.key(key)
            self.wait_menu(after=mark)
        self.app = "powerbox"
        mark = len(self.transcript)
        self.key("ret")
        self.wait(lambda nodes: nodes[0].name == "App permissions", after=mark)
        # A new system dialog hears nothing at first (GUI-171).
        time.sleep(1)
        self.tab_to(lambda node: node.name == right)
        self.key("spc")
        self.wait(lambda nodes: any(n.name.startswith(f"{name}, ") and "llowed" in n.name for n in nodes))
        self.tab_to(lambda node: node.role.startswith("List"))
        self.key("home")
        self.wait(lambda nodes: any(n.name == button and "disabled" not in n.flags for n in nodes))
        self.tab_to(lambda node: node.name == button)
        self.key("spc")
        self.wait_for("ListItem", f"{name}, {'Allowed' if on else 'Not allowed'}")
        self.key("esc")
        self.app = app

    # Input ----------------------------------------------------------------

    def qmp(self, command, arguments=None):
        with socket.socket(socket.AF_UNIX) as monitor:
            monitor.settimeout(3)
            monitor.connect(self.monitor)
            with monitor.makefile("rwb") as stream:
                json.loads(stream.readline())
                for name, args in (("qmp_capabilities", None), (command, arguments)):
                    request = {"execute": name}
                    if args is not None:
                        request["arguments"] = args
                    stream.write(json.dumps(request).encode() + b"\n")
                    stream.flush()
                    while True:
                        response = json.loads(stream.readline())
                        if "event" in response:
                            continue
                        if "return" not in response:
                            raise RuntimeError(f"QMP {name}: {response}")
                        break
                return response["return"]

    def picture(self):
        """The screen: how many pixels wide it is, and all of them, three bytes each."""
        path = os.path.join(self.directory.name, "screen.ppm")
        self.qmp("screendump", {"filename": path, "format": "ppm"})
        with open(path, "rb") as image:
            _, size, _, pixels = image.read().split(b"\n", 3)
        return int(size.split()[0]), pixels

    def key(self, *names):
        """One key, or a chord (`key("shift", "f10")`), by QEMU key name."""
        self.qmp("send-key", {"keys": [{"type": "qcode", "data": n} for n in names]})
        time.sleep(PAUSE)

    def pointer(self, after=0):
        """Where the compositor last said the pointer is, after transcript
        offset `after`; None before its first line there."""
        complete = self.transcript[after:self.transcript.rfind(b"\n") + 1]
        found = re.findall(rb"gui-pointer: ([0-9]+) ([0-9]+)", complete)
        return (int(found[-1][0]), int(found[-1][1])) if found else None

    def wait_pointer(self, check, after, timeout=30):
        """Wait until the pointer's newest position after `after` passes."""
        deadline = time.monotonic() + timeout
        nudge = time.monotonic() + 0.5
        while (at := self.pointer(after)) is None or not check(at):
            if time.monotonic() > deadline:
                raise TimeoutError(f"the pointer is at {at} (None: compositor without "
                                   "test-menu-trace?)")
            if time.monotonic() > nudge:
                # QEMU's mouse has room for five packets. Motion that did not
                # fit stays in QEMU, with nothing for the guest to read, until
                # the next mouse event: one without motion sends it.
                self.qmp("input-send-event", {"events": [
                    {"type": "rel", "data": {"axis": "x", "value": 0}}]})
                nudge = time.monotonic() + 0.5
            self.pump()
        return at

    def move(self, dx, dy):
        """Move the pointer by logical pixels (PS/2 steps of at most 100),
        and wait until the compositor has it there."""
        if not dx and not dy:
            return
        after = len(self.transcript)
        self.cursor = target = (self.cursor[0] + dx, self.cursor[1] + dy)
        while dx or dy:
            sx, sy = max(-100, min(100, dx)), max(-100, min(100, dy))
            self.qmp("input-send-event", {"events": [
                {"type": "rel", "data": {"axis": axis, "value": delta}}
                for axis, delta in (("x", sx), ("y", sy)) if delta]})
            dx, dy = dx - sx, dy - sy
            time.sleep(0.04)
        self.wait_pointer(lambda at: at == target, after)

    def home(self):
        """The pointer to the screen's top left corner (0, 0), from wherever
        it is: one step tells."""
        after = len(self.transcript)
        self.qmp("input-send-event", {"events": [
            {"type": "rel", "data": {"axis": "x", "value": -1}}]})
        self.cursor = self.wait_pointer(lambda at: True, after)
        self.move(-self.cursor[0], -self.cursor[1])

    def point(self, x, y):
        """The pointer to (x, y) in the window's content, logical pixels."""
        cx, cy = self.cursor
        self.move(self.content[0] + x - cx, self.content[1] + y - cy)

    def button(self, down, button="left"):
        self.qmp("input-send-event", {"events": [
            {"type": "btn", "data": {"button": button, "down": down}}]})
        time.sleep(PAUSE)

    def click(self, node, button="left"):
        """Click the middle of a node (`right` for a secondary click)."""
        self.point(*node.center())
        self.button(True, button)
        self.button(False, button)

    def drag(self, source, target, steps=4):
        """Press on `source`, move to `target` in steps, release there."""
        (x0, y0), (x1, y1) = source.center(), target.center()
        self.point(x0, y0)
        self.button(True)
        for step in range(1, steps + 1):
            self.point(x0 + (x1 - x0) * step // steps, y0 + (y1 - y0) * step // steps)
        self.button(False)


def main():
    parser = argparse.ArgumentParser(description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("iso")
    parser.add_argument("app", help="the app's ID (its folder under apps/)")
    parser.add_argument("--qemu", default="qemu-system-x86_64")
    parser.add_argument("--scale", type=int, default=100)
    args = parser.parse_args()
    with Toren(args.iso, args.qemu, args.scale) as toren:
        for node in toren.start(args.app):
            print(node)
    print("OK")


if __name__ == "__main__":
    sys.exit(main())
