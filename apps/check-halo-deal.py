"""Exercise Halo Deal in Toren through the manifest-driven apps CI job.

Built with `make iso TEXT_FIRST=1 USER_FEATURES=gui-control-server/test-menu-trace
APP_FEATURES=halo-deal/test-trace` (the CI ISO). Every step waits for the
app's semantic tree instead of sleeping (GUI-124): under QEMU without KVM a
frame can take a second or more, so fixed pauses made the drag flaky.
"""
import sys

from toren_qemu import Toren


def has(*names):
    """A check for `Toren.wait`: every name is the start of some node's name."""
    return lambda nodes: all(any(n.name.startswith(name) for n in nodes) for name in names)


def play(iso):
    """The deal, a drag between columns and a keyboard move."""
    with Toren(iso) as toren:
        # The window at the known content origin, so pointer positions
        # come from the tree (the Apps menu launch is checked below).
        toren.start("halo-deal")
        toren.wait(has("9 of spades, face up", "Tableau 6 (6)", "Tableau 7 (7)", "Moves 0"))
        # Drag the 9 of spades from column six onto the 10 of diamonds.
        toren.drag(toren.find("Cell", "9 of spades, face up"),
                   toren.find("Cell", "10 of diamonds, face up"))
        toren.wait(has("Tableau 6 (5)", "Tableau 7 (8)", "Moves 1"), timeout=60)
        print("Halo Deal: drag between columns passed")
        # Move the first column onto the newly exposed card in column six.
        for key in ["1", "ret", "6", "ret"]:
            toren.key(key)
        toren.wait(has("Tableau 1 (0)", "Tableau 6 (6)", "Moves 2"), timeout=60)
        print("Halo Deal: keyboard move passed")


def big_screen(iso, screen=(1920, 1080)):
    """GUI-122: on a 1920x1080 screen, F11 (and maximize) made the window's
    frame plus the canvas buffer outgrow the app's 16 MiB heap and the game
    stopped. The heap grows now: the full-screen frame must arrive. Opened
    through the Apps menu, as a user does.

    GUI-123: at 3840x2160 the compositor refused maximize and F11 without a
    word (every window buffer was capped at 16 MiB). With an ISO whose boot
    entry asks Limine for 4K (`resolution: 3840x2160x32`), both must fill
    the screen, and the game must survive the switch back and forth."""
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
        print(f"Halo Deal: Apps menu, then F11 at {width}x{height}: {window.width}x{window.height} -> "
              f"{full.width}x{full.height}")


if __name__ == "__main__":
    # `--4k ISO`: only the 4K check, on an ISO built for a 3840x2160 screen.
    if sys.argv[1] == "--4k":
        big_screen(sys.argv[2], (3840, 2160))
        sys.exit()
    play(sys.argv[1])
    big_screen(sys.argv[1])
