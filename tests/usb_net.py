#!/usr/bin/env python3
"""A USB network adapter brings Toren online, also after it was unplugged and plugged in again
and after the USB driver was started again.

Then a page is fetched with `fetch`, over HTTP and HTTPS, and by a Linux program (linux/tests/programs/network.rs), which may only
reach this network with `--home`. With `--listen` the same program is a server, and this script connects to it.

    usb_net.py <QEMU monitor socket> <serial log> [driver-vm-usb]

With the last argument the adapter must reach Toren through Linux in the driver VM (docs/DRIVER_VM.md), and not through
Toren's own driver.

QEMU's `usb-net` (CDC-ECM), id `adapter` on network `net0`, leads to a small network inside QEMU, which nothing
outside sees. The monitor gets the keys. Exit status 0 if all is well; QEMU is stopped at the end in either case.
"""
import re
import socket
import sys
import time
from pathlib import Path

PROMPT = b"toren:/>"
ONLINE = b"net-service: online as 10.0.2.15/24"
ROUTER = "10.0.2.2"
KEYS = {" ": "spc", ".": "dot", "/": "slash", ":": "shift-semicolon", "-": "minus"}
# tests/http_answer.py, and an address in the same network where nobody is.
SERVER = "10.0.2.100"

REFUSED = f"\n.*{re.escape(SERVER)}: nobody that Toren trusts vouches for this machine\ntoren:/>".encode()

LINUX = """GET /a HTTP/1.0
two threads: 201441 bytes
without waiting: ok
the copy: GET /copy HTTP/1.0
another program: exit status: 0, GET /other HTTP/1.0
nobody there: Err(ConnectionRefused)
listen: Err(PermissionDenied)
toren:/>"""
SERVE_PORT = 8080


def main():
    monitor, log = sys.argv[1], Path(sys.argv[2])
    guest = sys.argv[3:] == ["driver-vm-usb"]

    def text():
        data = log.read_bytes() if log.exists() else b""
        return re.sub(rb"\x1b\[[0-9;]*m", b"", data).replace(b"\r", b"")

    def wait_for(what, start, seconds):
        """Waits for `what` after `start`. Answers where the output ends."""
        deadline = time.monotonic() + seconds
        while time.monotonic() < deadline:
            new = text()
            if re.search(what, new[start:]):
                return len(new)
            time.sleep(0.05)
        raise TimeoutError(f"no {what} after {seconds} s; the output so far:\n{text()[start:].decode(errors='replace')}")

    wait_for(PROMPT, 0, 120)
    with socket.socket(socket.AF_UNIX) as connection:
        connection.settimeout(3)
        connection.connect(monitor)

        def send(command):
            connection.sendall(command.encode() + b"\n")
            time.sleep(0.12)

        def command(line):
            start = len(text())
            for key in line:
                send(f"sendkey {KEYS.get(key, key)} 40")
            send("sendkey ret 40")
            return start

        def ping():
            start = command(f"ping {ROUTER}")
            # Four answers, each with its time.
            for number in range(1, 5):
                wait_for(rf"\n{re.escape(ROUTER)} +{number} +[0-9.]+ ms".encode(), start, 30)

        def fetch():
            start = command(f"fetch http://{SERVER}/a")
            page = f"\nHTTP/1.0 200 OK\nyou sent\nGET /a HTTP/1.0\nHost: {SERVER}\n\\[2Jnot cleared: åäö\ntoren:/>"
            wait_for(page.encode(), start, 30)
            start = command(f"fetch {SERVER}/long")
            end = wait_for(rb"\nthe end\ntoren:/>", start, 120)
            lines = re.findall(rb"^(\d{5}) (x+)$", text()[start:end], re.MULTILINE)
            if [int(number) for number, _ in lines] != list(range(200)) or any(len(x) != 1000 for _, x in lines):
                raise ValueError(f"the long page came with {len(lines)} whole lines of 200")

        def encrypted():
            """`fetch` in the case `usb-net` trusts the test's authority, the one in an image does not (tests/run.sh)."""
            start = command(f"fetch https://{SERVER}/a")
            if guest:
                wait_for(REFUSED, start, 60)
                return
            page = f"\nHTTP/1.0 200 OK\nyou sent\nGET /a HTTP/1.0\nHost: {SERVER}\n\\[2Jnot cleared: åäö\ntoren:/>"
            wait_for(page.encode(), start, 60)
            start = command(f"fetch https://{SERVER}/long")
            end = wait_for(rb"\nthe end\ntoren:/>", start, 120)
            if len(re.findall(rb"^\d{5} x{1000}$", text()[start:end], re.MULTILINE)) != 200:
                raise ValueError("the long page did not come whole over https")
            start = command(f"fetch https://{SERVER}/cut")
            wait_for(rb"\nnot the end\n.*the connection ended early.*\ntoren:/>", start, 60)
            start = command(f"fetch https://{SERVER}:444/a")
            wait_for(REFUSED, start, 60)

        def linux():
            start = command(f"linux linux-network get {SERVER}:80")
            wait_for(rb"\nfailed: PermissionDenied\n(.*\n)*toren:/>", start, 30)
            start = command(f"linux --home linux-network get {SERVER}:80")
            end = wait_for(rb"\ntoren:/>", start, 60)
            output = text()[start:end].decode(errors="replace").split("\n", 1)[1]
            if output.rstrip() != LINUX:
                raise ValueError(f"the Linux program wrote\n{output}")

        def serve():
            start = command(f"linux linux-network serve {SERVE_PORT}")
            wait_for(rb"\nfailed: PermissionDenied\n(.*\n)*toren:/>", start, 30)
            # A free port of this machine that leads to the one in Toren.
            with socket.socket() as probe:
                probe.bind(("127.0.0.1", 0))
                port = probe.getsockname()[1]
            send(f"hostfwd_add net0 tcp:127.0.0.1:{port}-:{SERVE_PORT}")
            start = command(f"linux --listen linux-network serve {SERVE_PORT}")
            wait_for(rb"\nfor this machine: Err\(AddrNotAvailable\)\ntwice: Err\(AddrInUse\)\n"
                     rb"nobody yet: Err\(WouldBlock\)\nready\n", start, 60)
            for said in (b"hello", bytes(range(256)) * 400, b"copy"):
                with socket.create_connection(("127.0.0.1", port), 30) as caller:
                    caller.sendall(said)
                    caller.shutdown(socket.SHUT_WR)
                    heard = b"".join(iter(lambda: caller.recv(65536), b""))
                if heard != said:
                    raise ValueError(f"{len(said)} bytes sent, {len(heard)} came back")
            wait_for(rb"\nfrom 10\.0\.2\.2\nthe copy: 0\ntoren:/>", start, 60)
            send(f"hostfwd_remove net0 tcp:127.0.0.1:{port}")

        def online(start):
            if guest:
                wait_for(rb"linux: driver-vm: carrier 1", start, 180)
            wait_for(re.escape(ONLINE), start, 60)

        try:
            online(0)
            ping()
            print("online, four answers")
            fetch()
            print("a short page and a long one over TCP")
            encrypted()
            print("the certificate refused" if guest else "the same over https, and another authority refused")
            if not guest:
                linux()
                print("the same for a Linux program")
                serve()
                print("three connections to a Linux program that listens")
            start = len(text())
            send("device_del adapter")
            start = wait_for(b"net-service: no network device", start, 30)
            send("device_add usb-net,id=adapter,netdev=net0,bus=xhci.0")
            online(start)
            ping()
            print("online again after unplugging, four answers")
            # `log save` ends the USB driver and starts it again (tests/log_save.py).
            start = command("log save")
            wait_for(rb"\nNot saved: no USB stick has a partition named TOREN-LOGS\n", start, 60)
            online(start)
            ping()
            print("online again after `log save`")
        finally:
            send("quit")
    return 0


if __name__ == "__main__":
    sys.exit(main())
