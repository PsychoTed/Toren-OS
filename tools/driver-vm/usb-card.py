#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""An imitated USB network adapter (CDC-ECM) for the driver VM's guest.

usb-card.py PORT-SOCKET OWN-UDP-PORT QEMU-UDP-PORT

Plays the part that xhci-driver will have: it answers the guest's USB transfers, sent as USB/IP
messages (https://docs.kernel.org/usb/usbip_protocol.html) through the virtio port at the UNIX
socket PORT-SOCKET. The adapter's cable is QEMU's `dgram` network on the UDP ports.
"""

import selectors
import socket
import struct
import sys
from collections import deque

MAC = "525400123456"
HIGH_SPEED = 3
DEVICE = 1
SUBMIT, UNLINK, RET_SUBMIT, RET_UNLINK = 1, 2, 3, 4
EPIPE, ECONNRESET = 32, 104
INTERRUPT_IN, BULK_IN, BULK_OUT = 1, 2, 3
HEADER = 48
TRANSFER_MAX = 1 << 20


def descriptor(kind, body):
    return bytes([len(body) + 2, kind]) + body


def endpoint(address, attributes, size, interval):
    return descriptor(5, struct.pack("<BBHB", address, attributes, size, interval))


DEVICE_DESCRIPTOR = descriptor(
    1, struct.pack("<HBBBBHHHBBBB", 0x200, 2, 0, 0, 64, 0x1209, 0x0001, 0x100, 0, 1, 0, 1)
)
INTERFACES = (
    descriptor(4, bytes([0, 0, 1, 2, 6, 0, 0]))
    + descriptor(0x24, struct.pack("<BH", 0, 0x110))
    + descriptor(0x24, bytes([6, 0, 1]))
    + descriptor(0x24, struct.pack("<BBIHHB", 15, 2, 0, 1514, 0, 0))
    + endpoint(0x80 | INTERRUPT_IN, 3, 16, 9)
    + descriptor(4, bytes([1, 0, 0, 10, 0, 0, 0]))
    + descriptor(4, bytes([1, 1, 2, 10, 0, 0, 0]))
    + endpoint(0x80 | BULK_IN, 2, 512, 0)
    + endpoint(BULK_OUT, 2, 512, 0)
)
CONFIGURATION = (
    descriptor(2, struct.pack("<HBBBBB", 9 + len(INTERFACES), 2, 1, 0, 0x80, 50)) + INTERFACES
)
STRINGS = {
    0: descriptor(3, struct.pack("<H", 0x409)),
    1: descriptor(3, "Toren test adapter".encode("utf-16-le")),
    2: descriptor(3, MAC.encode("utf-16-le")),
}
CONNECTED = bytes([0xA1, 0, 1, 0, 0, 0, 0, 0])


def control(setup):
    """The data for a control request, or None to refuse it."""
    kind, request, value, _index, length = struct.unpack("<BBHHH", setup)
    if (kind, request) == (0x80, 6):
        found = {1: DEVICE_DESCRIPTOR, 2: CONFIGURATION, 3: STRINGS.get(value & 0xFF)}
        data = found.get(value >> 8)
        return data and data[:length]
    if (kind, request) == (0x80, 0):
        return b"\0\0"
    # Set configuration, set interface, packet filter, clear a halted endpoint.
    if (kind, request) in ((0, 9), (1, 11), (0x21, 0x43), (2, 1)):
        return b""
    return None


class Card:
    def __init__(self, port, cable):
        self.port, self.cable = port, cable
        self.bulk, self.interrupts = deque(), deque()
        self.frames = deque(maxlen=256)
        self.told = False

    def complete(self, seqnum, status, length, data=b""):
        head = struct.pack(">5I", RET_SUBMIT, seqnum, 0, 0, 0)
        result = struct.pack(">iIIII", status, length, 0, 0, 0) + bytes(8)
        self.port.sendall(head + result + data)

    def receive(self, length):
        data = b""
        while len(data) < length:
            part = self.port.recv(length - len(data))
            if not part:
                raise EOFError
            data += part
        return data

    def message(self):
        head = self.receive(HEADER)
        command, seqnum, _device, to_host, number = struct.unpack(">5I", head[:20])
        if command == UNLINK:
            wanted = struct.unpack(">I", head[20:24])[0]
            status = 0
            for queue in (self.bulk, self.interrupts):
                for item in [item for item in queue if item[0] == wanted]:
                    queue.remove(item)
                    status = -ECONNRESET
            reply = struct.pack(">5Ii", RET_UNLINK, seqnum, 0, 0, 0, status)
            self.port.sendall(reply.ljust(HEADER, b"\0"))
            return
        length = struct.unpack(">I", head[24:28])[0]
        if command != SUBMIT or length > TRANSFER_MAX:
            raise ValueError(f"message {command}, {length} bytes")
        data = b"" if to_host else self.receive(length)
        if number == 0:
            answer = control(head[40:48])
            if answer is None:
                self.complete(seqnum, -EPIPE, 0)
            elif to_host:
                self.complete(seqnum, 0, len(answer), answer)
            else:
                self.complete(seqnum, 0, length)
        elif number == BULK_OUT and not to_host:
            self.cable.send(data)
            self.complete(seqnum, 0, length)
        elif number == BULK_IN and to_host:
            self.bulk.append((seqnum, length))
        elif number == INTERRUPT_IN and to_host:
            self.interrupts.append((seqnum, length))
        else:
            self.complete(seqnum, -EPIPE, 0)

    def answer_waiting(self):
        while self.frames and self.bulk:
            seqnum, length = self.bulk.popleft()
            frame = self.frames.popleft()[:length]
            self.complete(seqnum, 0, len(frame), frame)
        if self.interrupts and not self.told:
            self.told = True
            seqnum, _length = self.interrupts.popleft()
            self.complete(seqnum, 0, len(CONNECTED), CONNECTED)


def main():
    path, own, qemu = sys.argv[1], int(sys.argv[2]), int(sys.argv[3])
    port = socket.socket(socket.AF_UNIX)
    port.connect(path)
    cable = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    cable.bind(("127.0.0.1", own))
    cable.connect(("127.0.0.1", qemu))
    port.sendall(struct.pack(">II", HIGH_SPEED, DEVICE))
    card = Card(port, cable)
    waiting = selectors.DefaultSelector()
    waiting.register(port, selectors.EVENT_READ)
    waiting.register(cable, selectors.EVENT_READ)
    while True:
        for key, _events in waiting.select():
            if key.fileobj is port:
                card.message()
            else:
                try:
                    card.frames.append(cable.recv(2048))
                except ConnectionRefusedError:
                    pass
        card.answer_waiting()


if __name__ == "__main__":
    try:
        main()
    except (EOFError, ConnectionResetError, BrokenPipeError):
        pass
