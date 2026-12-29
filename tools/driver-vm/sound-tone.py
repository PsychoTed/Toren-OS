#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Toren's side of try-sound.sh, with the messages of user/sound-link.rs.

sound-tone.py play SOCKET PERIOD SECONDS     sends a tone and prints how late the guest was
sound-tone.py listen RECORDING SECONDS       checks that the recording has that tone
sound-tone.py write FILE SECONDS RATE        makes a file with it
"""

import array
import math
import socket
import struct
import sys
import time

RATE = 48000
PERIODS = 2
# 440 Hz at the left and 660 Hz at the right, so that swapped or lost channels show.
TONES = (440, 660)
PEAK = 8000


def connect(path):
    for _ in range(100):
        try:
            link = socket.socket(socket.AF_UNIX)
            link.connect(path)
            return link
        except OSError:
            link.close()
            time.sleep(0.1)
    sys.exit("FAIL no guest to talk to")


def tone(rate):
    """A second, which is a whole number of waves of both."""
    return array.array("h", (
        int(PEAK * math.sin(2 * math.pi * tone * i / rate)) for i in range(rate) for tone in TONES
    )).tobytes()


def write(path, seconds, rate):
    sound = tone(rate) * seconds
    with open(path, "wb") as file:
        file.write(struct.pack("<4sI4s4sIHHIIHH4sI", b"RIFF", 36 + len(sound), b"WAVE", b"fmt ", 16, 1, 2, rate,
                               rate * 4, 4, 16, b"data", len(sound)))
        file.write(sound)


def play(path, period, seconds):
    link = connect(path)
    link.settimeout(60)
    total = seconds * RATE // period
    wave = tone(RATE)
    wave += wave[:period * 4]

    def part(number):
        at = number * period % RATE * 4
        return wave[at:at + period * 4]

    link.sendall(struct.pack("<3I", 1, period, PERIODS))
    sent = PERIODS + 1
    for number in range(sent):
        link.sendall(part(number))
    waiting, late, missed, starved, first = b"", [], 0, 0, None
    while len(late) < total:
        try:
            data = link.recv(4096)
        except TimeoutError:
            sys.exit(f"FAIL silence from the guest after {len(late)} periods")
        if not data:
            sys.exit("FAIL the guest is gone")
        waiting += data
        while len(waiting) >= 16:
            kind, *values = struct.unpack("<4I", waiting[:16])
            waiting = waiting[16:]
            if kind == 3:
                sys.exit(f"FAIL the guest cannot play: error {values[0]}")
            if kind != 2:
                continue
            frames, missed, starved = values
            if missed and first is None:
                first = len(late)
            late.append(frames)
            link.sendall(part(sent))
            sent += 1
    link.close()
    late.sort()
    ms = [1000 * frames / RATE for frames in late]
    print(
        f"period {period} ({1000 * period / RATE:.2f} ms): {len(ms)} played, {missed} missed"
        f"{'' if first is None else f' (the first at {first})'}, {starved} starved; "
        f"interrupt to program: mean {sum(ms) / len(ms):.2f} ms, "
        f"99.9 % {ms[min(len(ms) - 1, len(ms) * 999 // 1000)]:.2f}, worst {ms[-1]:.2f}"
    )


def strength(samples, tone, rate):
    """Goertzel: the amplitude of one frequency."""
    turn = 2 * math.cos(2 * math.pi * tone / rate)
    a = b = 0.0
    for sample in samples:
        a, b = sample + turn * a - b, a
    return 2 * math.sqrt(max(a * a + b * b - turn * a * b, 0)) / len(samples)


def listen(path, seconds):
    with open(path, "rb") as file:
        data = file.read()
    if data[:4] != b"RIFF" or data[36:40] != b"data":
        sys.exit("FAIL not a recording")
    channels, rate = struct.unpack("<HI", data[22:28])
    samples = array.array("h", data[44:44 + (len(data) - 44) // 4 * 4])
    if channels != 2:
        sys.exit(f"FAIL {channels} channels")
    # From the first sound on, without the silence before it.
    start = next((i // 2 for i, sample in enumerate(samples) if abs(sample) > 50), None)
    if start is None:
        sys.exit("FAIL the recording is silent")
    length = len(samples) // 2 - start
    if length < seconds * rate * 0.9:
        sys.exit(f"FAIL only {length / rate:.1f} s of sound")
    # Parts of a tenth of a second, in which both tones have whole waves.
    size, good, parts = rate // 10, 0, 0
    for at in range(start, start + int(seconds * rate * 0.9) - size, size):
        left, right = (samples[2 * at + side:2 * (at + size):2] for side in (0, 1))
        own = strength(left, TONES[0], rate), strength(right, TONES[1], rate)
        other = strength(left, TONES[1], rate), strength(right, TONES[0], rate)
        parts += 1
        good += min(own) > 100 and max(other) < min(own) / 10
    print(f"recording: {length / rate:.1f} s at {rate} Hz, the tone is right in {good} of {parts} parts")
    # A guest on a busy computer without KVM may miss a deadline now and then.
    if good < parts * 0.9:
        sys.exit("FAIL not the tone that was sent")


if sys.argv[1] == "play":
    play(sys.argv[2], int(sys.argv[3]), int(sys.argv[4]))
elif sys.argv[1] == "write":
    write(sys.argv[2], int(sys.argv[3]), int(sys.argv[4]))
else:
    listen(sys.argv[2], int(sys.argv[3]))
