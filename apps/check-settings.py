#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Export the look from the Settings app, import it again and try it, as a
user does.

Needs an ISO built with `make iso TEXT_FIRST=1 APP_FEATURES=settings/test-trace
USER_FEATURES=gui-control-server/test-menu-trace` (tools/app-ci.py runs it).

1. The shell sets a corner radius, and `launch` opens Settings through the
   Apps menu: only then has the app an identity that may ask for files.
2. Export opens the system's save dialog. Esc closes it, and Export keeps the focus.
3. Export again; Enter saves under the suggested name. The page says so.
4. The shell shows the file: the look in use, with the radius set in step 1.
5. The shell sets Day. Import opens the system's open dialog; Enter picks the
   exported file. The theme is listed, and the look is still Day.
6. Importing it again changes nothing, and a file that is no theme is refused.
7. Pressing the theme shows Night for 15 seconds, then Day is back. Pressed
   again and answered with Super+K, it stays.

Then the page Logs, in a computer with a USB mouse, keyboard and stick, and a disk:

8. Enter on the button that saves the logs, let go while the USB keyboard is away: the file is on
   the stick, it is saved once, and mouse and keyboard are back.
9. A click turns the hardware log off. After a restart it is off, and the page says so. Without a
   stick the page says why nothing is saved.

And the page Date and time, on the same computer after its restart:

10. Typing "stock" and Enter makes Stockholm the time zone for all of Toren.

And the page Language and keyboard, on a disk:

11. The Apps menu opens the page itself. A press on Swedish changes the layout in this window and in the
    shell, and one on Svenska the language. Both are there after a restart, also in the text console. The page
    Network then says that its choice needs an installed disk, and so does the page Security.
    (tests/install_by_hand.py has one, and allows less protection behind Ctrl+Alt+Del.)
    On the page Updates a press turns on the daily look for a newer version.

And the page Display:

12. A press on 150 % shows it at once, in the desktop and in this window. Without an answer it goes away
    after 15 seconds. Pressed again and answered with Super+K, it stays and is saved.
13. Half the resolution: each pixel is drawn four times, and the screen's mode is the same.
"""
import os
import pathlib
import subprocess
import sys
import tempfile
import time

from toren_qemu import Toren

REPOSITORY = pathlib.Path(__file__).resolve().parent.parent

NAME = "my-theme.toml"
DIALOG = b'powerbox: semantics [Window "Save file: '
OPEN_DIALOG = b'powerbox: semantics [Window "Open file: '
# The trusted dialog ignores keys for half a second after it opens (GUI-171).
DIALOG_DELAY = 1


def open_dialog(toren, dialog=DIALOG):
    """Press the focused button and wait until its dialog takes keys."""
    mark = len(toren.transcript)
    toren.key("ret")
    wait_text(toren, mark, dialog)
    time.sleep(DIALOG_DELAY)


def wait_text(toren, mark, text, timeout=60):
    deadline = time.monotonic() + timeout
    while text not in toren.transcript[mark:]:
        if time.monotonic() > deadline:
            raise TimeoutError(f"no {text!r} in {bytes(toren.transcript[mark:])!r}")
        toren.pump()


def command(toren, line):
    """Type `line` for the shell and wait until it is done: the serial port keeps only 64 typed
    bytes for a shell that is busy."""
    mark = len(toren.transcript)
    toren.shell(line)
    wait_text(toren, mark, b"toren:/>")


def focused_name(nodes):
    return next((n.name for n in nodes if "focused" in n.flags), None)


def focus(toren, name):
    """Tab to the button `name`. The next Tab waits until the app has shown where the last one
    led: a Tab too many would move on from the button after it was found (GUI-175)."""
    for _ in range(20):
        node = toren.focused()
        if node and node.name == name:
            return
        toren.key("tab")
        toren.wait(lambda nodes: focused_name(nodes) not in (None, node and node.name))
    raise AssertionError(f"Tab never reached {name!r}: {toren.tree()}")


def go(toren, page, sidebar="Pages"):
    """Open a page with the keys: Tab to the sidebar, then the arrows."""
    toren.wait_for("ListItem", page)
    names = [n.name for n in toren.tree() if n.role == "ListItem" and n.x == 0]
    focus(toren, sidebar)
    at = next(names.index(n.name) for n in toren.tree() if n.role == "ListItem" and "selected" in n.flags)
    wanted = names.index(page)
    while at != wanted:
        toren.key("down" if wanted > at else "up")
        at += 1 if wanted > at else -1
        toren.wait_for("ListItem", names[at], "selected")


def selected(toren, theme):
    """The shell reads the theme in use, which is the one on trial if any."""
    mark = len(toren.transcript)
    toren.shell("settings get theme.selected")
    wait_text(toren, mark, f"\n{theme}\r".encode())


def import_file(toren, status, down=1):
    focus(toren, "Import a theme...")
    open_dialog(toren, OPEN_DIALOG)
    # The folders `Desktop` and `settings` come first in the list.
    for _ in range(down + 1):
        toren.key("down")
    toren.key("ret")
    toren.wait_for("Status", status)


def key(toren, name, down):
    toren.qmp("input-send-event", {"events": [
        {"type": "key", "data": {"down": down, "key": {"type": "qcode", "data": name}}}]})


def status(toren):
    return next(n.name for n in toren.tree() if n.role == "Status")


def hardware_log(toren):
    """Whether the kernel says that the hardware log is on."""
    mark = len(toren.transcript)
    command(toren, "log hw 1 --json")
    return b'"on":true' in toren.transcript[mark:]


def open_logs(toren):
    toren.launch("settings")
    go(toren, "Logs")
    toren.wait_for("Button", "Save the logs")


def check_time(toren):
    go(toren, "Date and time")
    toren.wait_for("Label", "UTC (+00:00)")
    for letter in "stock":
        toren.key(letter)
    toren.wait_for("Label", "Type to search for a city or country: stock|")
    toren.key("ret")
    toren.wait_for("Status", "Toren now shows the time in Stockholm.")
    toren.wait(lambda nodes: any(n.name.startswith("Stockholm, Sweden (+0") for n in nodes))
    mark = len(toren.transcript)
    command(toren, "settings get locale.timezone")
    wait_text(toren, mark, b"\nEurope/Stockholm\r")
    print("Settings: typing a city and Enter chooses the time zone")


def shown(toren, text):
    """Wait until a text of the page is `text`."""
    toren.wait(lambda nodes: any(n.name == text for n in nodes))


def check_language(iso, folder):
    disk = os.path.join(folder, "language-disk")
    with Toren(iso, disk=disk) as toren:
        toren.shell("session --desktop gui-control-server")
        toren.wait_serial(b"gui-launcher: ready", timeout=90)
        toren.app = "settings"
        mark = len(toren.transcript)
        toren.open_group("settings")
        toren.key("ret")
        time.sleep(0.5)
        shown(toren, "Type here to try the keyboard: |")
        toren.key("bracket_left")
        shown(toren, "Type here to try the keyboard: [|")
        focus(toren, "Swedish")
        toren.key("ret")
        toren.wait(lambda nodes: any(n.name == "Swedish" and "selected" in n.flags for n in nodes))
        toren.key("bracket_left")
        shown(toren, "Type here to try the keyboard: [\u00e5|")
        print("Settings: the menu opens the page, and a new layout applies in the open window")
        focus(toren, "Svenska")
        toren.key("ret")
        shown(toren, "Skriv h\u00e4r f\u00f6r att pr\u00f6va tangentbordet: [\u00e5|")
        mark = len(toren.transcript)
        command(toren, "locale --json")
        wait_text(toren, mark, b'"lang":"sv","keymap":"se"')
        print("Settings: the shell follows the language and the layout")
    with Toren(iso, disk=disk) as toren:
        command(toren, "locale --json")
        wait_text(toren, 0, b'"lang":"sv","keymap":"se"')
        toren.launch("settings")
        toren.wait_for("ListItem", "Spr\u00e5k och tangentbord")
        print("Settings: both are there after a restart")
        # This disk has files only: Toren is not installed on it.
        go(toren, "N\u00e4tverk", "Sidor")
        toren.wait(lambda nodes: any(n.name.startswith("Toren startades inte fr\u00e5n en disk") for n in nodes))
        toren.wait(lambda nodes: any("disabled" in n.flags and n.name.startswith("Anv\u00e4nd n\u00e4tverkskort") for n in nodes))
        print("Settings: without an installed disk the network choice cannot be made, and the page says why")
        go(toren, "S\u00e4kerhet", "Sidor")
        toren.wait(lambda nodes: any(n.name.startswith("Toren startades inte fr\u00e5n en disk") for n in nodes))
        toren.wait(lambda nodes: any("disabled" in n.flags and n.name == "L\u00e5st" for n in nodes))
        print("Settings: nor can a level of protection")
        go(toren, "Uppdateringar", "Sidor")
        look = "Leta efter uppdateringar av sig sj\u00e4lv"
        focus(toren, look)
        toren.key("spc")
        toren.wait(lambda nodes: any(n.name == look and "checked" in n.flags for n in nodes))
        if pictures := os.environ.get("UPDATE_PICTURES"):  # for a human
            toren.qmp("screendump", {"filename": f"{pictures}/settings.png", "format": "png"})
        mark = len(toren.transcript)
        command(toren, "settings get updates.check")
        wait_text(toren, mark, b"\ntrue\r")
        print("Settings: a press turns on the daily look for updates")


def wait_usb_input(toren, mark=0):
    """Until the USB driver that starts after `mark` has both the keyboard and the mouse."""
    wait_text(toren, mark, b"USB: keyboard driver")
    mark = bytes(toren.transcript).rfind(b"USB: keyboard driver")
    for _ in range(2):
        wait_text(toren, mark, b"report ring armed")
        mark = toren.transcript.index(b"report ring armed", mark) + 1
    time.sleep(1)


def saved_files(stick):
    """The names of the files on the stick's partition TOREN-LOGS, and what they hold."""
    # Where tests/gpt_disk.py puts it.
    image = f"{stick}@@{4096 * 512}"
    listed = subprocess.run(["mdir", "-b", "-i", image, "::"], check=True, capture_output=True, text=True)
    names = [line.removeprefix("::/") for line in listed.stdout.split()]
    text = lambda name: subprocess.run(["mtype", "-i", image, f"::{name}"], check=True, capture_output=True, text=True)
    return {name: text(name).stdout for name in names}


def check_logs(iso, folder):
    fat, stick, disk = (os.path.join(folder, name) for name in ("fat", "stick", "disk"))
    with open(fat, "wb") as image:
        image.truncate(64 * 1024 * 1024)
    subprocess.run(["mformat", "-i", fat, "-T", "131072", "-h", "64", "-s", "32", "-F", "::"], check=True)
    subprocess.run([sys.executable, "-I", REPOSITORY / "tests/gpt_disk.py", "stick", stick, fat], check=True)
    usb = ["-device", "qemu-xhci,id=xhci", "-device", "usb-kbd,bus=xhci.0", "-device", "usb-mouse,bus=xhci.0"]
    storage = ["-drive", f"if=none,id=stick,format=raw,file={stick}", "-device", "usb-storage,bus=xhci.0,drive=stick"]
    with Toren(iso, disk=disk, devices=usb + storage) as toren:
        wait_usb_input(toren)
        open_logs(toren)
        toren.wait_for("CheckBox", "Log what the hardware does", "checked")
        focus(toren, "Save the logs")
        mark = len(toren.transcript)
        key(toren, "ret", True)
        toren.wait_for("Status", "Saving the logs. Leave the USB stick in...")
        wait_text(toren, mark, b"USB storage ")
        key(toren, "ret", False)
        toren.wait(lambda _: status(toren).startswith("Saved on the USB stick as "), timeout=120)
        saved = status(toren).removeprefix("Saved on the USB stick as ")
        wait_usb_input(toren, mark)
        # A key that stays down is pressed again after half a second.
        time.sleep(2)
        if status(toren) != f"Saved on the USB stick as {saved}":
            raise AssertionError(f"Enter is still down: {status(toren)}")
        print("Settings: Enter saves the logs on the USB stick, once")

        toren.home()
        toren.click(toren.find("CheckBox", "Log what the hardware does"))
        toren.wait(lambda nodes: not any("checked" in n.flags for n in nodes))
        if hardware_log(toren):
            raise AssertionError("the hardware log is still on")
        print("Settings: a click with the USB mouse turns the hardware log off")
    files = saved_files(stick)
    if list(files) != [saved]:
        raise AssertionError(f"not only {saved!r} on the stick: {list(files)}")
    for text in ("Toren OS", "== log ==", "== log system ==", "== log hw ==", "xhci-driver"):
        if text not in files[saved]:
            raise AssertionError(f"{text!r} is not in the saved file")

    with Toren(iso, disk=disk, devices=usb) as toren:
        if hardware_log(toren):
            raise AssertionError("the hardware log is on after a restart")
        wait_usb_input(toren)
        open_logs(toren)
        time.sleep(1)
        toren.wait(lambda nodes: not any("checked" in n.flags for n in nodes))
        focus(toren, "Save the logs")
        mark = len(toren.transcript)
        toren.key("ret")
        toren.wait_for("Status", "No USB stick has a partition named TOREN-LOGS. Nothing was saved.")
        print("Settings: the log is off after a restart, and without a stick the page says so")
        wait_usb_input(toren, mark)
        check_time(toren)


def check_scale(iso):
    with Toren(iso) as toren:
        def drawn_at(percent):
            wait_text(toren, 0, f"gui-control-server: scale {percent}%".encode())
            toren.wait(lambda nodes: any(n.name == f"{percent} %" and "selected" in n.flags for n in nodes))

        toren.shell("mkdir /user")
        toren.launch("settings")
        go(toren, "Display")
        toren.wait_for("Button", "Automatic")
        began = time.monotonic()
        focus(toren, "150 %")
        toren.key("ret")
        drawn_at(150)
        time.sleep(16)
        toren.wait(lambda nodes: not any(n.name == "150 %" and "selected" in n.flags for n in nodes))
        print(f"Settings: a size on trial goes away by itself ({time.monotonic() - began:.0f} s in all)")
        toren.key("ret")
        drawn_at(150)
        time.sleep(1)
        toren.key("meta_l", "k")
        time.sleep(16)
        drawn_at(150)
        mark = len(toren.transcript)
        command(toren, "settings get display.scale")
        wait_text(toren, mark, b"\n150\r")
        print("Settings: Super+K keeps the size, in the open window")

        # QEMU's screen has 1280 x 800 pixels, and half of them have room for a desktop at 100 %.
        command(toren, "settings set display.scale auto")
        toren.wait(lambda nodes: any(n.name == "Automatic" and "selected" in n.flags for n in nodes))
        mark = len(toren.transcript)
        focus(toren, "640 \u00d7 400")
        toren.key("ret")
        wait_text(toren, mark, b"gui-control-server: 640x400 px enlarged to 1280x800")
        toren.wait(lambda nodes: any(n.name == "640 \u00d7 400" and "selected" in n.flags for n in nodes))
        width, pixels = toren.picture()
        rows = [pixels[at:at + width * 3] for at in range(0, len(pixels), width * 3)]
        if (width, len(rows)) != (1280, 800):
            raise AssertionError(f"the screen's mode changed: {width}x{len(rows)}")
        if any(rows[y] != rows[y + 1] for y in range(0, 800, 2)):
            raise AssertionError("the rows are not drawn twice")
        if any(row[x:x + 3] != row[x + 3:x + 6] for row in rows for x in range(0, width * 3, 6)):
            raise AssertionError("the columns are not drawn twice")
        time.sleep(16)
        toren.wait(lambda nodes: any(n.name == "1280 \u00d7 800" and "selected" in n.flags for n in nodes))
        print("Settings: half the resolution fills the screen, and goes away without an answer")


def main(iso):
    check_scale(iso)
    with tempfile.TemporaryDirectory(prefix="toren-settings-") as folder:
        check_language(iso, folder)
        check_logs(iso, folder)
    check_themes(iso)


def check_themes(iso):
    with Toren(iso) as toren:
        command(toren, "mkdir /user")
        command(toren, "settings set theme.corner_radius 13")
        toren.launch("settings")
        toren.wait_for("Button", "Export to a file...")

        # The launched window has the focus.
        focus(toren, "Export to a file...")
        open_dialog(toren)
        toren.key("esc")
        # The closed dialog gives the button its focus back.
        open_dialog(toren)
        if any(n.role == "Status" and n.name for n in toren.tree()):
            raise AssertionError(f"a closed dialog says something: {toren.tree()}")
        print("Settings: a closed dialog is no error, and Export still has the focus")

        toren.key("ret")
        toren.wait_for("Status", f"Saved as {NAME}")
        print("Settings: Enter in the dialog saves the theme file")

        mark = len(toren.transcript)
        command(toren, f"cat /user/{NAME}")
        text = bytes(toren.transcript[mark:]).decode(errors="replace")
        for line in ('id = "my-theme"', 'base = "night"', "corner_radius = 13"):
            if line not in text:
                raise AssertionError(f"{line} is missing in {text}")
        print("Settings: the file holds the look in use")

        command(toren, "theme set day")
        command(toren, "write /user/zzz.toml not a theme")
        selected(toren, "day")
        toren.wait_for("Button", "Day", "selected")
        import_file(toren, "my-theme is added. Press it to try it.")
        toren.wait_for("Button", "my-theme")
        selected(toren, "day")
        print("Settings: the import lists the theme and leaves the look alone")
        import_file(toren, "my-theme is already saved. Nothing was changed.")
        import_file(toren, "This file is not a valid theme. Nothing was added.", down=2)
        print("Settings: a second import and a broken file change nothing")

        focus(toren, "my-theme")
        toren.key("ret")
        toren.wait_for("Status", "Trying my-theme. Answer at the top of the screen to keep it.")
        selected(toren, "night")
        time.sleep(16)
        selected(toren, "day")
        toren.key("ret")
        time.sleep(2)
        selected(toren, "night")
        toren.key("meta_l", "k")
        time.sleep(16)
        selected(toren, "night")
        print("Settings: a theme on trial goes away, unless the user keeps it")


if __name__ == "__main__":
    main(sys.argv[1])
