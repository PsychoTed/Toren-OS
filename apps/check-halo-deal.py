"""Boot the default BIOS GUI at 1280x800 after make iso APP_FEATURES=halo-deal/test-trace."""
import os
from pathlib import Path
import socket
import subprocess
import sys
import tempfile
import time


def check(iso, root):
    trace = root / "serial"
    monitor = root / "monitor"
    args = ["qemu-system-x86_64", "-machine", "q35", "-cpu", "max", "-m", "1024",
            "-nic", "none", "-cdrom", iso, "-display", "none", "-no-reboot",
            "-serial", f"file:{trace}", "-monitor", f"unix:{monitor},server,nowait"]
    if os.getenv("QEMU_DATA_DIR"):
        args.extend(["-L", os.environ["QEMU_DATA_DIR"]])
    with subprocess.Popen(args) as vm, socket.socket(socket.AF_UNIX) as sock:
        try:
            def command(text):
                sock.sendall((text + "\n").encode())
                time.sleep(0.45)

            def wait_for(*parts):
                end = time.monotonic() + 45
                while time.monotonic() < end and vm.poll() is None:
                    lines = trace.read_text(errors="replace").splitlines()
                    if any(all(part in line for part in parts) for line in lines):
                        return
                    time.sleep(0.1)
                raise RuntimeError(f"Missing {parts} in serial output")

            time.sleep(1)
            sock.connect(str(monitor))
            # Third Limine entry is Toren OS (GUI).
            for key in ["down", "down", "ret"]:
                command("sendkey " + key)
            wait_for("gui-launcher: ready")
            time.sleep(2)
            # Super opens Programs with Terminal selected.
            for key in ["meta_l", "up", "up", "up", "ret"]:
                command("sendkey " + key)
            wait_for("halo-deal: semantics", 'Cell "9 of spades, face up"',
                     "Tableau 6 (6)", "Tableau 7 (7)", "Moves 0")
            time.sleep(1)
            # Clamp to the screen origin. Keep PS/2 deltas within one packet.
            for _ in range(13):
                command("mouse_move -110 -100")
            for _ in range(6):
                command("mouse_move 100 60")
            command("mouse_move 44 48")
            # Leave time for the compositor to forward the last motion, then
            # keep press, motion and release in separate rendered frames.
            time.sleep(1)
            command("mouse_button 1")
            time.sleep(1)
            command("mouse_move 107 12")
            time.sleep(1)
            command("mouse_button 0")
            wait_for("Tableau 6 (5)", "Tableau 7 (8)", "Moves 1")
            # Move the first column onto the newly exposed card in column six.
            for key in ["1", "ret", "6", "ret"]:
                command("sendkey " + key)
            wait_for("Tableau 1 (0)", "Tableau 6 (6)", "Moves 2")
            print("Halo Deal: GUI menu, regions, drag and keyboard move passed")
        finally:
            vm.terminate()


def big_screen(iso, screen=(1920, 1080)):
    """GUI-122: on a 1920x1080 screen, F11 (and maximize) made the window's
    frame plus the canvas buffer outgrow the app's 16 MiB heap and the game
    stopped. The heap grows now: the full-screen frame must arrive.

    GUI-123: at 3840x2160 the compositor refused maximize and F11 without a
    word (every window buffer was capped at 16 MiB). With an ISO whose boot
    entry asks Limine for 4K (`resolution: 3840x2160x32`), both must fill
    the screen, and the game must survive the switch back and forth."""
    sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
    from toren_qemu import Toren
    width, height = screen
    with Toren(iso, screen=screen) as toren:
        window = toren.launch("halo-deal")[0]
        toren.key("f11")
        try:
            full = toren.wait(lambda nodes: (nodes[0].width, nodes[0].height) == screen,
                              timeout=180)[0]
            if screen != (1920, 1080):
                # Back to the normal window, then maximize: the whole width
                # of the screen.
                toren.key("f11")
                toren.wait(lambda nodes: (nodes[0].width, nodes[0].height)
                           == (window.width, window.height), timeout=180)
                toren.key("meta_l", "up")
                toren.wait(lambda nodes: nodes[0].width == width
                           and nodes[0].height > window.height, timeout=180)
        finally:
            if b"app stopped unexpectedly" in toren.transcript:
                raise RuntimeError(f"Halo Deal stopped when it went full screen at {width}x{height}")
            if b"no memory for a window frame" in toren.transcript:
                raise RuntimeError(f"The compositor had no memory for a {width}x{height} frame")
        print(f"Halo Deal: F11 at {width}x{height}: {window.width}x{window.height} -> "
              f"{full.width}x{full.height}")


if __name__ == "__main__":
    # `--4k ISO`: only the 4K check, on an ISO built for a 3840x2160 screen.
    if sys.argv[1] == "--4k":
        big_screen(sys.argv[2], (3840, 2160))
        sys.exit()
    with tempfile.TemporaryDirectory() as directory:
        check(sys.argv[1], Path(directory))
    big_screen(sys.argv[1])
