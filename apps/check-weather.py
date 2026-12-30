#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Boot the ISO with a USB network adapter and fetch the weather, twice from the same disk.

The app is built with `weather/test-server` (tools/app-ci.py): it asks https://192.0.2.7, an address that is nobody's
and that counts as the internet. This script is that server, with a certificate that only the test build trusts. For the
address it runs itself in a network of its own (`unshare`), where nothing outside can be reached.

1. The first start asks for a country and then for a town, with a search. Nothing is sent before the user has chosen
   one. Then the server gets one question, with the town's position in tenths of a degree and no word about who asks,
   and the window shows the answer.
2. The user chooses another weather service. Its question has the name of the program, as that service wants, and the
   answer is not asked for again while the service says that it is the newest.
3. The user takes the internet from the app while it is open, in the list of what every app may do (ADR-0065). It asks nobody
   any more and says why, also when the network service has crashed (`net-service/test-end`).
4. After a restart it starts without the internet, as the user chose, and gets it back while it is open. Then it asks the same
   service about the same town. The server has a bad day, which the window says.

Usage: check-weather.py ISO
"""
import os
import re
import socket
import sys
import tempfile
import threading
import time
from datetime import datetime, timezone
from email.utils import formatdate
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path[:0] = [str(ROOT / "apps"), str(ROOT / "tests")]
from http_answer import tls  # noqa: E402
from own_network import SERVER, in_own_network  # noqa: E402
from toren_qemu import Toren  # noqa: E402

# A port that leads to nobody in Toren: a connection to it is only something that comes in from the network (`knock`).
KNOCK = 2222
NETWORK = ("-device", "qemu-xhci,id=xhci", "-netdev", f"user,id=net0,hostfwd=tcp:127.0.0.1:{KNOCK}-:9",
           "-device", "usb-net,netdev=net0,bus=xhci.0")
OPEN_METEO = (
    "GET /v1/forecast?latitude=24.5&longitude=54.4"
    "&current=temperature_2m,apparent_temperature,weather_code,wind_speed_10m,is_day"
    "&daily=weather_code,temperature_2m_max,temperature_2m_min,precipitation_sum"
    "&wind_speed_unit=ms&timezone=auto&forecast_days=7 HTTP/1.0\r\n"
    f"Host: {SERVER}\r\n\r\n"
)


MET_NORWAY = (
    "GET /weatherapi/locationforecast/2.0/compact?lat=24.5&lon=54.4 HTTP/1.0\r\n"
    f"Host: {SERVER}\r\n"
    "User-Agent: TorenOS-Weather/0.1.0 https://github.com/PsychoTed/Toren-OS\r\n\r\n"
)

NOT_ALLOWED = "The app may not reach this address."


def new_hours(text):
    """The hours of an answer of 2026-12-24 10:00, moved so that they begin now."""
    form = "%Y-%m-%dT%H:%M:%SZ"
    first = datetime.strptime("2026-12-24T10:00:00Z", form)
    later = datetime.now(timezone.utc).replace(tzinfo=None, minute=0, second=0, microsecond=0) - first
    moved = lambda found: (datetime.strptime(found[0], form) + later).strftime(form)
    return re.sub(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ", moved, text)


class Service:
    """Answers like Open-Meteo and MET Norway, always the same, and remembers the questions."""

    def __init__(self):
        self.questions, self.status = [], "200 OK"
        answers = ROOT / "user/toren-weather/tests"
        self.open_meteo = (answers / "open-meteo.json").read_bytes()
        self.met_norway = new_hours((answers / "met-norway.json").read_text()).encode()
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
                    answer, more = self.open_meteo, ""
                    if question.startswith(b"GET /weatherapi/"):
                        now = time.time()
                        answer = self.met_norway
                        more = f"Date: {formatdate(now, usegmt=True)}\r\nExpires: {formatdate(now + 1800, usegmt=True)}\r\n"
                    head = f"HTTP/1.1 {self.status}\r\n{more}Content-Length: {len(answer)}\r\nConnection: close\r\n\r\n"
                    client.sendall(head.encode() + answer)
            except OSError as error:
                self.questions.append(f"failed: {error}")


def shows(toren, *names):
    toren.wait(lambda nodes: {n.name for n in nodes} >= set(names), timeout=90)


def knock(toren, mark):
    """Until the network is there again: its driver sees that the service is a new one when nobody takes what comes in."""
    deadline = time.monotonic() + 90
    while b"net-service: online as" not in toren.transcript[mark:]:
        assert time.monotonic() < deadline, "the network did not come back"
        try:
            socket.create_connection(("127.0.0.1", KNOCK), 1).close()
        except OSError:
            pass
        time.sleep(0.5)
        toren.pump()


def check(iso):
    service = Service()
    with tempfile.TemporaryDirectory() as folder:
        disk = os.path.join(folder, "data.raw")
        with Toren(iso, disk=disk, devices=NETWORK) as toren:
            toren.wait_serial(b"net-service: online as", 120)
            toren.launch("weather")
            shows(toren, "Choose a country")
            for letter in "emirates":
                toren.key(letter)
            toren.wait_for("ListItem", "United Arab Emirates", "selected")
            toren.key("ret")
            shows(toren, "Choose a town", "United Arab Emirates")
            for letter in "abu":
                toren.key(letter)
            toren.wait_for("ListItem", "Abu Dhabi, Abu Dhabi", "selected")
            assert service.questions == [], service.questions
            toren.key("ret")
            shows(toren, "Abu Dhabi", "-3°", "Feels like -8°", "Wind 5 m/s", "Snow", "Today", "Thursday", "4 mm",
                  "Weather data by Open-Meteo.com (CC BY 4.0), adapted")
            assert service.questions == [OPEN_METEO], service.questions
            print("weather: a country and a town found, one question, the answer shown")
            toren.home()
            toren.click(toren.find("Button", "Other source"))
            toren.wait_for("ListItem", "Open-Meteo.com, From many countries", "selected")
            assert not any("SMHI" in node.name for node in toren.tree()), "SMHI does not cover this town"
            toren.key("down")
            toren.wait_for("ListItem", "MET Norway, National, Norway", "selected")
            toren.key("ret")
            shows(toren, "Abu Dhabi", "4°", "Wind 3 m/s", "Rain", "Weather data by MET Norway (CC BY 4.0), adapted")
            toren.click(toren.find("Button", "Update"))
            shows(toren, "Fetching the weather…")
            shows(toren, "Up to date. It is fetched again by itself.")
            assert service.questions == [OPEN_METEO, MET_NORWAY], service.questions
            print("weather: another service asked, with the program's name, and only once while its answer lasts")
            toren.set_right("Internet", "Weather", False)
            toren.home()
            toren.click(toren.find("Button", "Other source"))
            toren.wait_for("ListItem", "MET Norway, National, Norway", "selected")
            toren.key("up")
            toren.wait_for("ListItem", "Open-Meteo.com, From many countries", "selected")
            toren.key("ret")
            shows(toren, NOT_ALLOWED)
            assert service.questions == [OPEN_METEO, MET_NORWAY], service.questions
            print("weather: without the internet, taken while it is open, it asks nobody")
            # The app began with the internet, and the new service has not seen that the user took it.
            mark = len(toren.transcript)
            toren.shell("ping 192.0.2.254")
            toren.wait_serial(b"Network: the service ended", 30, after=mark)
            knock(toren, mark)
            toren.click(toren.find("Button", "Update"))
            time.sleep(5)
            shows(toren, "Abu Dhabi", NOT_ALLOWED)
            assert service.questions == [OPEN_METEO, MET_NORWAY], service.questions
            print("weather: nor does it when the network service has crashed and was started again")
            # The disk has it before QEMU is stopped.
            time.sleep(3)
        service.status = "503 Service Unavailable"
        with Toren(iso, disk=disk, devices=NETWORK) as toren:
            assert toren.pool == "mounted"
            toren.wait_serial(b"net-service: online as", 120)
            toren.launch("weather")
            shows(toren, "Abu Dhabi", NOT_ALLOWED)
            assert service.questions == [OPEN_METEO, MET_NORWAY], service.questions
            toren.set_right("Internet", "Weather", True)
            toren.home()
            toren.click(toren.find("Button", "Update"))
            shows(toren, "Abu Dhabi", "The weather service answered something that cannot be used.")
            assert service.questions == [OPEN_METEO, MET_NORWAY, OPEN_METEO], service.questions
            print("weather: the choice, the town and the service are remembered, and a refusal is said")


if __name__ == "__main__":
    sys.exit(in_own_network(check))
