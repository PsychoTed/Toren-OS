#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Boot the ISO with a USB network adapter and fetch the weather, twice from the same disk.

The app is built with `weather/test-server` (tools/app-ci.py): it asks https://192.0.2.7, an address that is nobody's
and that counts as the internet. This script is that server, with a certificate that only the test build trusts. For the
address it runs itself in a network of its own (`unshare`), where nothing outside can be reached.

1. The first start asks for a town. Nothing is sent before the user has chosen one. Then the server gets one question,
   with the town's position in tenths of a degree and no word about who asks, and the window shows the answer.
2. After a restart the app asks for the same town by itself. The server has a bad day, which the window says.

Usage: check-weather.py ISO
"""
import fcntl
import os
import shutil
import socket
import struct
import subprocess
import sys
import tempfile
import threading
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path[:0] = [str(ROOT / "apps"), str(ROOT / "tests")]
from http_answer import tls  # noqa: E402
from toren_qemu import Toren  # noqa: E402

SERVER = "192.0.2.7"
INSIDE = "--inside"
NETWORK = ("-device", "qemu-xhci,id=xhci", "-netdev", "user,id=net0", "-device", "usb-net,netdev=net0,bus=xhci.0")
QUESTION = (
    "GET /v1/forecast?latitude=24.5&longitude=54.4"
    "&current=temperature_2m,apparent_temperature,weather_code,wind_speed_10m,is_day"
    "&daily=weather_code,temperature_2m_max,temperature_2m_min,precipitation_sum"
    "&wind_speed_unit=ms&timezone=auto&forecast_days=7 HTTP/1.0\r\n"
    f"Host: {SERVER}\r\n\r\n"
)


class Service:
    """Answers every question the same way and remembers it."""

    def __init__(self):
        self.questions, self.status = [], "200 OK"
        self.answer = (ROOT / "user/toren-weather/tests/answer.json").read_bytes()
        self.context = tls("p256")
        self.listener = socket.create_server((SERVER, 443))
        threading.Thread(target=self.serve, daemon=True).start()

    def serve(self):
        while True:
            connection, _ = self.listener.accept()
            connection.settimeout(30)
            try:
                with self.context.wrap_socket(connection, server_side=True) as client:
                    question = b""
                    while not question.endswith(b"\r\n\r\n") and (data := client.recv(4096)):
                        question += data
                    self.questions.append(question.decode("latin-1"))
                    head = f"HTTP/1.1 {self.status}\r\nContent-Length: {len(self.answer)}\r\nConnection: close\r\n\r\n"
                    client.sendall(head.encode() + self.answer)
            except OSError as error:
                self.questions.append(f"failed: {error}")


def shows(toren, *names):
    toren.wait(lambda nodes: {n.name for n in nodes} >= set(names), timeout=90)


def check(iso):
    service = Service()
    with tempfile.TemporaryDirectory() as folder:
        disk = os.path.join(folder, "data.raw")
        with Toren(iso, disk=disk, devices=NETWORK) as toren:
            toren.wait_serial(b"net-service: online as", 120)
            toren.launch("weather")
            shows(toren, "Choose a town")
            assert service.questions == [], service.questions
            toren.key("home")
            toren.wait_for("ListItem", "Abu Dhabi, AE", "selected")
            toren.key("ret")
            shows(toren, "Abu Dhabi", "-3°", "Feels like -8°", "Wind 5 m/s", "Snow", "Today", "Thursday", "4 mm",
                  "Weather data by Open-Meteo.com (CC BY 4.0), rounded")
            assert service.questions == [QUESTION], service.questions
            print("weather: a town chosen, one question, the answer shown")
        service.status = "503 Service Unavailable"
        with Toren(iso, disk=disk, devices=NETWORK) as toren:
            assert toren.pool == "mounted"
            toren.wait_serial(b"net-service: online as", 120)
            toren.launch("weather")
            shows(toren, "Abu Dhabi", "The weather service answered something that cannot be used.")
            assert service.questions == [QUESTION] * 2, service.questions
            print("weather: the town is remembered, and a refusal is said")


def give_address():
    """`ip link set lo up` and `ip address add SERVER dev lo`, with no need for the program."""
    set_flags, set_address, up = 0x8914, 0x8916, 1
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as control:
        fcntl.ioctl(control, set_flags, struct.pack("16sh22x", b"lo", up))
        address = struct.pack("16sHH4s16x", b"lo:1", socket.AF_INET, 0, socket.inet_aton(SERVER))
        fcntl.ioctl(control, set_address, address)


def main():
    if sys.argv[1:2] == [INSIDE]:
        give_address()
        return check(sys.argv[2])
    # An ordinary user may make one with a user namespace, unless the system forbids it, as Ubuntu 24.04 does.
    alone = ["unshare", "--map-root-user", "--net"]
    if subprocess.run([*alone, "true"], stderr=subprocess.DEVNULL).returncode:
        keep = [f"{name}={os.environ[name]}" for name in ("PATH", "TMPDIR") if name in os.environ]
        alone = ["sudo", "-n", "env", *keep, shutil.which("unshare"), "--net"]
    return subprocess.run([*alone, sys.executable, __file__, INSIDE, sys.argv[1]]).returncode


if __name__ == "__main__":
    sys.exit(main())
