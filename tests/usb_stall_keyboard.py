#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""A USB keyboard that refuses requests for data, for QEMU's `usb-redir` (the usbredir protocol, version 0.7).

QEMU's own USB devices answer every request for data that the driver sends. Real keyboards do not: some stall GET_PROTOCOL, in the
data stage of a control transfer. Then the controller halts endpoint 0, and the driver must free it before the next request
(DOS-141, #529).

It types what the case `usb_keyboard_shell` waits for when the driver reads from it, and then moves QEMU's mouse. It fails if it was not
asked for what it refuses.

Usage: usb_stall_keyboard.py SOCKET MONITOR LOG
"""
import socket
import struct
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from xhci_input import point  # noqa: E402

LIMIT = 90
MARK = b"xhci-driver: keyboard input active"
HELLO, CONNECT, RESET, INTERFACES, ENDPOINTS, SET_CONFIG, GET_CONFIG, CONFIG = 0, 1, 3, 4, 5, 6, 7, 8
SET_ALT, GET_ALT, ALT, START, STOP, RECEIVING = 9, 10, 11, 15, 16, 17
CONTROL, INTERRUPT = 100, 103
OK, STALL = 0, 4
IN = 0x81

DEVICE = bytes([18, 1, 0, 2, 0, 0, 0, 64, 0x09, 0x12, 1, 0, 0, 1, 0, 0, 0, 1])
# One interface, a boot keyboard, with one interrupt endpoint of 8 bytes.
CONFIGURATION = bytes([9, 2, 34, 0, 1, 1, 0, 0xA0, 50, 9, 4, 0, 0, 1, 3, 1, 1, 0, 9, 0x21, 0x11, 1, 0, 1, 0x22, 63, 0])
CONFIGURATION += bytes([7, 5, IN, 3, 8, 0, 10])
# The boot keyboard's report descriptor of the HID specification, appendix B.1.
REPORT = bytes.fromhex(
    "05010906a101050719e029e71500250175019508810295017508810395057501050819012905910295017503910395067508150025650507190029658100c0"
)
DESCRIPTORS = {0x0100: DEVICE, 0x0200: CONFIGURATION, 0x2200: REPORT}
GET_DESCRIPTOR, GET_PROTOCOL = 6, 3
KEYS = {letter: number for number, letter in enumerate("abcdefghijklmnopqrstuvwxyz", 4)} | {"\n": 40}


class Keyboard:
    def __init__(self, connection):
        self.connection = connection
        self.data = b""
        self.reads = False
        self.typed = False
        self.refused = []
        self.sent = 0

    def send(self, kind, number, body):
        self.connection.sendall(struct.pack("<II" + self.width(kind), kind, len(body), number) + body)

    @staticmethod
    def width(kind):
        """The number of a packet has 64 bits when both sides have said that they can, which is in the first one."""
        return "I" if kind == HELLO else "Q"

    def receive(self, wait):
        """The next packet, or None."""
        until = time.monotonic() + wait
        while True:
            if len(self.data) >= 16:
                kind, length = struct.unpack_from("<II", self.data)
                head = struct.calcsize("<II" + self.width(kind))
                (number,) = struct.unpack_from("<" + self.width(kind), self.data, 8)
                if len(self.data) >= head + length:
                    body, self.data = self.data[head : head + length], self.data[head + length :]
                    return kind, number, body
            left = until - time.monotonic()
            if left <= 0:
                return None
            self.connection.settimeout(left)
            try:
                more = self.connection.recv(65536)
            except TimeoutError:
                return None
            if not more:
                assert self.typed, "QEMU ended"
                raise SystemExit
            self.data += more

    def plug_in(self):
        # The abilities that QEMU wants for an xHCI controller: the device's version, the size of the endpoints' packets, 64-bit numbers, and
        # 32-bit lengths of bulk packets, of which a keyboard has none.
        self.send(HELLO, 0, b"toren".ljust(64, b"\0") + struct.pack("<I", 1 << 1 | 1 << 4 | 1 << 5 | 1 << 6))
        self.send(INTERFACES, 0, struct.pack("<I", 1) + bytes(32) + b"\3".ljust(32, b"\0") + b"\1".ljust(32, b"\0") * 2)
        kinds, intervals, sizes = [255] * 32, [0] * 32, [0] * 32
        kinds[0] = kinds[16] = 0
        sizes[0] = sizes[16] = 64
        kinds[17], intervals[17], sizes[17] = 3, 10, 8
        self.send(ENDPOINTS, 0, bytes(kinds + intervals) + bytes(32) + struct.pack("<32H", *sizes))
        # At full speed.
        self.send(CONNECT, 0, struct.pack("<BBBBHHH", 1, 0, 0, 0, 0x1209, 1, 0x100))

    def control(self, number, body):
        endpoint, request, kind, _, value, index, length = struct.unpack_from("<BBBBHHH", body)
        answer, status = b"", OK
        if kind & 0x80:
            answer = DESCRIPTORS.get(value, b"")[:length] if request == GET_DESCRIPTOR else b""
            if not answer:
                status = STALL
                self.refused.append((kind, request))
        head = struct.pack("<BBBBHHH", endpoint, request, kind, status, value, index, len(answer) if kind & 0x80 else length)
        self.send(CONTROL, number, head + answer)

    def serve(self, wait):
        """Answers what comes in `wait` seconds."""
        until = time.monotonic() + wait
        while (left := until - time.monotonic()) > 0:
            packet = self.receive(left)
            if packet is None:
                return
            kind, number, body = packet
            if kind == CONTROL:
                self.control(number, body)
            elif kind in (SET_CONFIG, GET_CONFIG):
                self.send(CONFIG, number, bytes([OK, 1]))
            elif kind in (SET_ALT, GET_ALT):
                self.send(ALT, number, bytes([OK, body[0], 0]))
            elif kind in (START, STOP):
                self.reads = kind == START
                self.send(RECEIVING, number, bytes([OK, body[0]]))

    def press(self, letter, seconds=0.06):
        shift = 2 if letter.isupper() else 0
        self.report(shift, KEYS[letter.lower()], seconds)
        self.report(0, 0, 0.06)

    def report(self, shift, key, seconds):
        report = bytes([shift, 0, key, 0, 0, 0, 0, 0])
        self.send(INTERRUPT, self.sent, struct.pack("<BBH", IN, OK, len(report)) + report)
        self.sent += 1
        self.serve(seconds)


def main():
    path, monitor, log = sys.argv[1], sys.argv[2], Path(sys.argv[3])
    until = time.monotonic() + LIMIT
    while not Path(path).exists():
        assert time.monotonic() < until, "no socket from QEMU"
        time.sleep(0.05)
    with socket.socket(socket.AF_UNIX) as connection:
        connection.connect(path)
        keyboard = Keyboard(connection)
        keyboard.plug_in()
        while not (keyboard.reads and MARK in log.read_bytes()):
            assert time.monotonic() < until, f"the driver does not read from the keyboard; refused {keyboard.refused}"
            keyboard.serve(0.1)
        keyboard.serve(0.5)
        for letter in "torenA":
            keyboard.press(letter)
        # Held: the driver repeats it.
        keyboard.press("k", 1.5)
        for letter in "ok\n":
            keyboard.press(letter)
        assert (0xA1, GET_PROTOCOL) in keyboard.refused, keyboard.refused
        keyboard.typed = True
        print("refused", keyboard.refused, flush=True)
        with socket.socket(socket.AF_UNIX) as commands:
            commands.connect(monitor)

            def send(command, pause):
                commands.sendall(command + b"\n")
                keyboard.serve(pause)

            point(send, log)


if __name__ == "__main__":
    main()
