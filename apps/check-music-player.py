#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Boot the ISO on a computer with a sound controller, play files in Music, and listen to what comes out.

Needs an ISO with the sound guest (tools/driver-vm/image.txt), built with
`make iso TEXT_FIRST=1 USER_FEATURES=gui-control-server/test-menu-trace,sound-service/test-end APP_FEATURES=music-player/test-trace,files/test-trace,powerbox/test-trace`.

1. The shell copies an MP3 file, a WAV file and one that is neither from a FAT disk into the home folder.
2. The WAV file is picked in the system's dialog. It pauses, and goes where the keys and the bar say.
3. The file that is no sound is refused with a reason.
4. The MP3 file, opened in Files, plays to its end.
5. The user takes the sound from the app while it plays, in the list of what every app may do (ADR-0065), and gives it back. In
   between the sound service crashes (`sound-service/test-end`).
6. QEMU has recorded the loudspeakers: the tones of both files are in it, each at its own side, and nothing from the time
   without the sound.

Usage: check-music-player.py ISO [--qemu qemu-system-x86_64]
"""

import argparse
import math
import os
import pathlib
import struct
import tempfile
import time

from fat16 import fat16
from toren_qemu import Toren

SAMPLES = pathlib.Path(__file__).resolve().parents[1] / "user/toren-audio/samples"
DIALOG = b'powerbox: semantics [Window "Open file: '
# The trusted dialog ignores keys for half a second after it opens (GUI-171).
DIALOG_DELAY = 1
RATE = 48000
SECONDS = 60


def wav(rate, left, right):
    """A mono sound would not show which side is which."""
    sound = b"".join(struct.pack("<hh", round(9000 * math.sin(2 * math.pi * left * i / rate)),
                                 round(9000 * math.sin(2 * math.pi * right * i / rate)))
                     for i in range(rate * SECONDS))
    head = struct.pack("<4sI4s4sIHHIIHH4sI", b"RIFF", 36 + len(sound), b"WAVE", b"fmt ", 16, 1, 2, rate,
                       rate * 4, 4, 16, b"data", len(sound))
    return head + sound


def wait_text(toren, mark, text, timeout=60):
    deadline = time.monotonic() + timeout
    while text not in toren.transcript[mark:]:
        if time.monotonic() > deadline:
            raise TimeoutError(f"no {text!r} in {bytes(toren.transcript[mark:])!r}")
        toren.pump()


def fill_home(toren):
    # The home folder is made when it is first needed.
    mark = len(toren.transcript)
    toren.shell("mkdir /user")
    wait_text(toren, mark, b"toren:/>")
    for source, target in (("TONE.MP3", "aaa.mp3"), ("TEXT.MP3", "aab.mp3"), ("TONE.WAV", "aac.wav")):
        mark = len(toren.transcript)
        toren.shell(f"foreign copy 1 /{source} /user/{target}")
        wait_text(toren, mark, f"read back) to /user/{target}".encode())


def pick(toren, down):
    """Open the dialog with Ctrl+O and pick the entry `down` rows after the first, the folder Desktop."""
    mark = len(toren.transcript)
    toren.key("ctrl", "o")
    wait_text(toren, mark, DIALOG)
    time.sleep(DIALOG_DELAY)
    for _ in range(down + 1):
        toren.key("down")
    toren.key("ret")


def place(nodes):
    """The seconds that the bar's name says: where we are, and the whole."""
    bar = next((n.name for n in nodes if n.role == "Canvas" and n.name.startswith("Position ")), None)
    if bar is None:
        return None
    return [int(m) * 60 + int(s) for m, s in (part.split(":") for part in bar.split()[1::2])]


def wait_place(toren, check):
    return place(toren.wait(lambda nodes: (place(nodes) or [0, 0])[1] > 0 and check(place(nodes)[0]), 60))


def play(toren):
    toren.launch("music-player")
    toren.home()
    pick(toren, 2)
    toren.wait_for("Window", "aac.wav")
    wait_place(toren, lambda now: now >= 3)
    toren.key("spc")
    toren.wait_for("Button", "Play")
    time.sleep(1)
    now, whole = place(toren.tree())
    time.sleep(2)
    assert place(toren.tree()) == [now, SECONDS] and whole == SECONDS, (now, whole)
    toren.key("right")
    wait_place(toren, lambda later: later in (now + 4, now + 5, now + 6))
    print("Music: a WAV file plays and pauses, and the arrow keys go five seconds ahead")

    toren.click(next(n for n in toren.tree() if n.name.startswith("Position ")))
    wait_place(toren, lambda later: abs(later - SECONDS // 2) <= 1)
    toren.key("spc")
    wait_place(toren, lambda later: later >= SECONDS // 2 + 3)
    print("Music: a click in the middle of the bar goes there, and it plays on")

    pick(toren, 1)
    toren.wait_for("Status", "“aab.mp3” is not a WAV or MP3 file.")
    print("Music: a file that is no sound says so")

    # The row after the folder Desktop.
    toren.launch("files")
    toren.wait(lambda nodes: any(n.name.startswith("aaa.mp3") for n in nodes))
    toren.key("home")
    toren.key("down")
    toren.key("ret")
    toren.app = "music-player"
    toren.wait_for("Window", "aaa.mp3")
    toren.wait(lambda nodes: place(nodes) == [2, 2], 60)
    toren.wait_for("Button", "Play")
    print("Music: a file opened in Files plays to its end")


def silence(toren, recording):
    """Play without the right to it. The two places in the recording between which there must be no sound."""
    pick(toren, 2)
    toren.wait_for("Window", "aac.wav")
    wait_place(toren, lambda now: now >= 2)
    toren.set_right("Sound", "Music", False)
    # What was on its way to the loudspeakers.
    time.sleep(2)
    begin = os.path.getsize(recording)
    time.sleep(4)
    # The app began with the right to it, and the new service has not seen that the user took it.
    mark = len(toren.transcript)
    toren.shell("sound 13")
    wait_text(toren, mark, b"Sound: the service ended")
    wait_text(toren, mark, b"sound-service: there is a controller")
    # Music goes on by itself.
    toren.pump()
    before = place(toren.tree())[0]
    wait_place(toren, lambda now: now >= before + 4)
    end = os.path.getsize(recording)
    toren.set_right("Sound", "Music", True)
    time.sleep(4)
    toren.pump()
    return begin, end


def strength(sound, frequency):
    """The amplitude of a tone in a list of samples."""
    turn = 2 * math.pi * frequency / RATE
    re = sum(s * math.cos(turn * i) for i, s in enumerate(sound))
    im = sum(s * math.sin(turn * i) for i, s in enumerate(sound))
    return 2 * math.hypot(re, im) / len(sound)


def listen(recording, begin, end):
    with open(recording, "rb") as file:
        file.seek(44)
        data = file.read()
    sound = struct.unpack(f"<{len(data) // 4 * 2}h", data[:len(data) // 4 * 4])
    left, right = sound[::2], sound[1::2]
    heard = set()
    piece = RATE // 20
    # QEMU on a busy machine leaves gaps, so any clean twentieth of a second will do.
    for start in range(0, len(left) - piece, piece):
        sides = left[start:start + piece], right[start:start + piece]
        for name, tones in (("mp3", (440, 660)), ("wav", (880, 1320))):
            if name in heard:
                continue
            own = [strength(side, tone) for side, tone in zip(sides, tones)]
            other = [strength(side, tone) for side, tone in zip(sides, tones[::-1])]
            if min(own) > 500 and max(other) < min(own) / 20:
                heard.add(name)
        if begin <= 44 + 4 * start < end - 4 * piece:
            assert max(*map(abs, sides[0]), *map(abs, sides[1])) == 0, "sound from an app that may not"
        if 44 + 4 * start > end and strength(sides[0], 880) > 500:
            heard.add("again")
    assert heard == {"mp3", "wav", "again"}, f"{heard} in {len(left) / RATE:.1f} s of sound"
    print("Music: both files were heard, each tone at its own side")
    print(f"Music: without the right to sound nothing is heard ({(end - begin) / 4 / RATE:.1f} s recorded), and with it again")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("iso")
    parser.add_argument("--qemu", default="qemu-system-x86_64")
    parser.add_argument("--log", help="keep what the serial port said")
    options = parser.parse_args()
    with tempfile.TemporaryDirectory() as directory:
        disk, ears = os.path.join(directory, "songs.raw"), os.path.join(directory, "ears.wav")
        with open(disk, "wb") as image:
            image.write(fat16({"TONE.MP3": (SAMPLES / "cbr-24000.mp3").read_bytes(),
                               "TEXT.MP3": b"This is text.",
                               "TONE.WAV": wav(22050, 880, 1320)}))
        # The controller is behind an IOMMU, without which it is not lent (docs/DRIVER_VM.md). Nor would it be if the
        # disk were at the SATA controller, which is in the same chip and could reach it.
        devices = ["-cpu", "max,+svm,+npt", "-device", "intel-iommu,intremap=on",
                   "-device", "ich9-intel-hda,addr=0x1f.6", "-device", "hda-output,audiodev=ears",
                   "-audiodev", f"wav,id=ears,path={ears},out.frequency={RATE},timer-period=1000",
                   "-drive", f"if=none,id=songs,format=raw,file={disk}",
                   "-device", "nvme,serial=songs,drive=songs", "-boot", "order=d"]
        with Toren(options.iso, qemu=options.qemu, devices=devices) as toren:
            try:
                fill_home(toren)
                play(toren)
                quiet = silence(toren, ears)
            finally:
                if options.log:
                    pathlib.Path(options.log).write_bytes(toren.transcript)
        listen(ears, *quiet)


if __name__ == "__main__":
    main()
