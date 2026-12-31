#!/usr/bin/env python3
"""The network sets Toren's clock (ADR-0056), and a program talks UDP (ADR-0053).

    net_time.py <QEMU monitor socket> <serial log> <our socket> <QEMU's socket>

This program is the network behind the adapter: QEMU's `-netdev dgram` sends every frame here. It hands out an address, a
time server (DHCP option 42) and two name servers. The time server and the first name server never answer. The second one
is this program; it says that `time.cloudflare.com` is this program too, and its clock is years ahead of the machine's. A
stranger's answer comes first each time. Then the shell's `time` must show our time, first in UTC and then in the time
zone that the test chooses, and its `udp` two answers to one datagram, but not the one that a stranger sends from another
port first. At last a Linux program (linux/tests/programs/network.rs) asks for the address of `example.org`, which is
outside, and talks UDP with it. Exit status 0 if all is well; QEMU is stopped at the end in either case.
"""
import calendar
import re
import socket
import struct
import sys
import threading
import time
from pathlib import Path

OURS, THEIRS = bytes([10, 0, 2, 2]), bytes([10, 0, 2, 15])
SILENT_TIME, SILENT_NAMES = bytes([10, 0, 2, 9]), bytes([10, 0, 2, 8])
NAME = b"\x04time\x0acloudflare\x03com\x00\x00\x01\x00\x01"
OUTSIDE = bytes([192, 0, 2, 7])
OUTSIDE_NAME = b"\x07example\x03org\x00"
OUR_MAC = bytes.fromhex("020000000002")
PROMPT = b"toren:/>"
UDP_PORT = 4433
KEYS = {" ": "spc", ".": "dot", "/": "slash", ":": "shift-semicolon", "\n": "ret", "-": "minus"}
START = calendar.timegm((2031, 5, 6, 7, 8, 9))
TO_1970 = 2_208_988_800


def checksum(data):
    total = sum(struct.unpack(f"!{len(data) // 2}H", data))
    while total >> 16:
        total = (total & 0xFFFF) + (total >> 16)
    return ~total & 0xFFFF


def udp(to_mac, to, ports, payload, sender=OURS):
    """A frame from us, or through us from outside. The UDP checksum is left out, which IPv4 allows."""
    datagram = struct.pack("!4H", *ports, 8 + len(payload), 0) + payload
    head = struct.pack("!BBHHHBBH", 0x45, 0, 20 + len(datagram), 0, 0, 64, 17, 0) + sender + to
    head = head[:10] + struct.pack("!H", checksum(head)) + head[12:]
    return to_mac + OUR_MAC + b"\x08\x00" + head + datagram


def ntp(question, seconds):
    whole, part = int(seconds), int(seconds % 1 * 2**32)
    stamp = struct.pack("!2I", whole + TO_1970, part)
    return bytes([0x24, 2, 6, 0xEC]) + bytes(12) + stamp + question[40:48] + stamp + stamp


class Network:
    def __init__(self, ours, qemus):
        Path(ours).unlink(missing_ok=True)
        self.socket = socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM)
        self.socket.bind(ours)
        self.qemus = qemus
        self.began = time.monotonic()
        self.questions = 0
        self.unanswered = set()

    def now(self):
        return START + time.monotonic() - self.began

    def run(self):
        while True:
            frame = self.socket.recv(2048)
            for answer in self.answers(frame):
                try:
                    self.socket.sendto(answer, self.qemus)
                except OSError:
                    pass  # QEMU is gone

    def answers(self, frame):
        mac, kind = frame[6:12], frame[12:14]
        if kind == b"\x08\x06" and frame[20:22] == b"\x00\x01" and frame[38:42] in (OURS, SILENT_TIME, SILENT_NAMES):
            yield mac + OUR_MAC + kind + frame[14:20] + b"\x00\x02" + OUR_MAC + frame[38:42] + frame[22:32]
        if kind != b"\x08\x00" or frame[23] != 17:
            return
        port, to_port = struct.unpack("!2H", frame[34:38])
        data = frame[42:]
        if to_port == 67:
            # The type of the message is the first option of smoltcp's.
            reply = b"\x05" if b"\x35\x01\x03" in data[240:] else b"\x02"
            options = b"\x35\x01" + reply + b"\x36\x04" + OURS + b"\x33\x04\x00\x00\x0e\x10"
            options += b"\x01\x04\xff\xff\xff\x00" + b"\x03\x04" + OURS + b"\x2a\x04" + SILENT_TIME
            options += b"\x06\x08" + SILENT_NAMES + OURS + b"\xff"
            head = b"\x02" + data[1:4] + data[4:8] + bytes(8) + THEIRS + OURS + bytes(4) + data[28:236]
            yield udp(mac, THEIRS, (67, 68), head + data[236:240] + options)
        elif to_port == UDP_PORT and frame[30:34] == OUTSIDE:
            data = data[:struct.unpack("!H", frame[38:40])[0] - 8]
            yield udp(mac, frame[26:30], (UDP_PORT, port), b"outside got " + data, OUTSIDE)
        elif to_port in (53, 123) and frame[30:34] != OURS:
            self.unanswered.add((to_port, frame[30:34]))
        elif to_port == 53 and data[12:] == NAME:
            answer = b"\xc0\x0c\x00\x01\x00\x01\x00\x00\x00\x3c\x00\x04" + OURS
            yield udp(mac, frame[26:30], (53, port), data[:2] + b"\x81\x80\x00\x01\x00\x01" + bytes(4) + NAME + answer)
        elif to_port == 53 and data[12:].startswith(OUTSIDE_NAME):
            question = data[12:12 + len(OUTSIDE_NAME) + 4]
            # It has an address for IPv4 only.
            answer = b"\xc0\x0c\x00\x01\x00\x01\x00\x00\x00\x3c\x00\x04" + OUTSIDE
            answer = answer if question[-4:] == b"\x00\x01\x00\x01" else b""
            head = data[:2] + b"\x81\x80\x00\x01" + struct.pack("!H", len(answer) // 16) + bytes(4)
            yield udp(mac, frame[26:30], (53, port), head + question + answer)
        elif to_port == UDP_PORT and frame[30:34] == OURS:
            data = data[:struct.unpack("!H", frame[38:40])[0] - 8]
            yield udp(mac, frame[26:30], (UDP_PORT + 1, port), b"a stranger")
            yield udp(mac, frame[26:30], (UDP_PORT, port), b"you sent " + data)
            yield udp(mac, frame[26:30], (UDP_PORT, port), b"\x1b[2Jand more")
        elif to_port == 123 and frame[30:34] == OURS:
            self.questions += 1
            # One from a stranger, who does not know the question, and then ours.
            yield udp(mac, frame[26:30], (123, port), ntp(bytes(48), self.now() - 1e8))
            yield udp(mac, frame[26:30], (123, port), ntp(data, self.now()))


def main():
    monitor, log, ours, qemus = sys.argv[1], Path(sys.argv[2]), sys.argv[3], sys.argv[4]
    network = Network(ours, qemus)
    threading.Thread(target=network.run, daemon=True).start()

    def text():
        data = log.read_bytes() if log.exists() else b""
        # A colour of which only a part is written yet does not count (DOS-337): it would move the places of what comes after it.
        return re.sub(rb"\x1b(\[[0-9;]*m|(\[[0-9;]*)?\Z)", b"", data).replace(b"\r", b"")

    def wait_for(what, start, seconds):
        deadline = time.monotonic() + seconds
        while time.monotonic() < deadline:
            found = re.search(what, text()[start:])
            if found:
                return found
            time.sleep(0.05)
        raise TimeoutError(f"no {what} after {seconds} s; the output so far:\n{text()[start:].decode(errors='replace')}")

    def is_ours(stamp, ahead=0):
        shown = calendar.timegm(time.strptime(stamp.decode(), "%Y-%m-%d %H:%M:%S")) - ahead
        # The shell's own time to answer, on a busy test machine.
        if not network.now() - 20 < shown <= network.now() + 1:
            raise ValueError(f"the clock shows {stamp}, and ours {time.gmtime(network.now())}")

    def command(line):
        """Type a line for the shell, and return where its output starts."""
        start = len(text())
        for char in line + "\n":
            key = f"shift-{char.lower()}" if char.isupper() else KEYS.get(char, char)
            connection.sendall(f"sendkey {key} 40\n".encode())
            time.sleep(0.12)
        return start

    connection = None
    try:
        wait_for(PROMPT, 0, 120)
        connection = socket.socket(socket.AF_UNIX)
        connection.settimeout(3)
        connection.connect(monitor)
        line = wait_for(rb"\nClock: set from the network to ([0-9: -]{19}) UTC, it was (?:not set|[0-9]+ s behind)\n", 0, 60)
        is_ours(line[1])
        start = command("time")
        line = wait_for(rb"\n([0-9: -]{19}) UTC \(from the network\)\n", start, 30)
        is_ours(line[1])
        # START is in May: summer time in Stockholm (ADR-0057).
        start = command("settings set locale.timezone Europe/Stockholm")
        wait_for(rb"locale.timezone = Europe/Stockholm\n", start, 30)
        start = command("time")
        line = wait_for(rb"\n([0-9: -]{19}) \+02:00 Europe/Stockholm \(from the network\)\n", start, 30)
        is_ours(line[1], 2 * 3600)
        if network.questions != 1:
            raise ValueError(f"{network.questions} questions instead of one")
        if network.unanswered != {(123, SILENT_TIME), (53, SILENT_NAMES)}:
            raise ValueError(f"the silent servers were not asked first: {network.unanswered}")
        print("the clock is set from the network, with one question")
        start = command(f"udp 10.0.2.2:{UDP_PORT} hello there")
        wait_for(rb"\nyou sent hello there\n\[2Jand more\ntoren:/>", start, 30)
        print("a datagram and its two answers")
        start = command(f"linux linux-network ask example.org:{UDP_PORT} hello")
        said = f"example.org:{UDP_PORT} is 192.0.2.7:{UDP_PORT}\n192.0.2.7:{UDP_PORT}: outside got hello\nconnected: outside \n"
        wait_for(re.escape(f"\n{said}toren:/>".encode()), start, 60)
        print("the same for a Linux program, with a name")
    finally:
        if connection:
            connection.sendall(b"quit\n")
            time.sleep(0.2)
    return 0


if __name__ == "__main__":
    sys.exit(main())
