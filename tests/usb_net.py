#!/usr/bin/env python3
"""A USB network adapter brings Toren online, also after it was unplugged and plugged in again
and after the USB driver was started again.

Then a page is fetched with `fetch`, over HTTP and HTTPS, and by a Linux program (linux/tests/programs/network.rs), which may only
reach this network with `--home`. With `--listen` the same program is a server, and this script connects to it.

    usb_net.py <QEMU monitor socket> <serial log> [driver-vm-usb | driver-vm-pci-...]

With `driver-vm-pci-...` there is a network card on PCI instead, lent to Linux (ADR-0067), and nothing is unplugged.
With `-two-` in it there are two, and the cable is taken out of the first.
With `driver-vm-usb` the adapter must reach Toren through Linux in the driver VM (docs/DRIVER_VM.md), and not through
Toren's own driver.

QEMU's `usb-net` (CDC-ECM), id `adapter` on network `net0`, leads to a small network inside QEMU, which nothing
outside sees. The monitor gets the keys. Exit status 0 if all is well; QEMU is stopped at the end in either case.
"""
import os
import re
import socket
import sys
import time
from pathlib import Path

PROMPT = b"toren:/>"
ONLINE = b"net-service: online as 10.0.2.15/24"
ROUTER = "10.0.2.2"
KEYS = {" ": "spc", ".": "dot", ",": "comma", "/": "slash", ":": "shift-semicolon", "-": "minus"}
# tests/http_answer.py, and an address in the same network where nobody is.
SERVER = "10.0.2.100"

REFUSED = f"\n.*{re.escape(SERVER)}: nobody that Toren trusts vouches for this machine\ntoren:/>".encode()

LINUX = """GET /a HTTP/1.0
two threads: 151091 bytes
without waiting: ok
the copy: GET /copy HTTP/1.0
another program: exit status: 0, GET /other HTTP/1.0
without a network: 0
nobody there: Err(ConnectionRefused)
listen: Err(PermissionDenied)
toren:/>"""
# user/toren-flatpak/tests/app/hello.rs. The numbers are errors of Linux: EROFS, EXDEV and EACCES (it asks for all of
# the user's files, which the user has not let it have). The bus
# answers `OK`, its 32 digits and the end of the line.
APP = """Hello, world
Platform 1
user:x:1000:1000:user:/home:/bin/sh
nobody:x:65534:65534:nobody:{} times started: {:02}
a new file of the app: 30
a file of the app to write: 30
moved out of the data: 18
the files of the user: 13
bytes from the bus: 37
toren:/>"""
HERE = """twice: Err(AddrInUse)
to itself: hello
much: all of it
the copy: 0
without waiting: [-115, 0, -106]
passed on: 0
came without a network: 0
on its way: Err(WouldBlock), Some(0)
nobody there: Err(ConnectionRefused)
toren:/>"""
SERVE_PORT = 8080

# Before it the kernel may say what the guest did (kernel/src/virtual_guest/vm.rs).
GUEST_DIED = re.compile(rb"(?:virtual machine: ended by .*\n)?vm-host: FAIL .*")
# A line of a program's log, which can come in the middle of a line of the page, right after an x. So the programs have
# to be named here.
LOG_LINE = re.compile(rb"(?:hw +[0-9.]+ )?(?:net-service|vm-host|xhci-driver): .*\n")


def check_page(output, count):
    """`/long` or `/records` of tests/http_answer.py: `count` numbered lines of 1000 x."""
    page = LOG_LINE.sub(b"", output).replace(b"\n", b"")
    lines = re.findall(rb"(\d{5}) (x+)", page)
    whole = [int(number) for number, x in lines if len(x) == 1000]
    if whole != list(range(count)):
        missing = sorted(set(range(count)) - set(whole))
        raise ValueError(f"the page came with {len(whole)} whole lines of {count}, or not in order; not whole: {missing[:10]}")


def main():
    monitor, log = sys.argv[1], Path(sys.argv[2])
    case = "".join(sys.argv[3:4])
    lent = case.startswith("driver-vm-pci")
    guest = lent or sys.argv[3:] == ["driver-vm-usb"]

    def text():
        data = log.read_bytes() if log.exists() else b""
        # A colour of which only a part is written yet does not count (DOS-337): it would move the places of what comes after it.
        return re.sub(rb"\x1b(\[[0-9;]*m|(\[[0-9;]*)?\Z)", b"", data).replace(b"\r", b"")

    def wait_for(what, start, seconds):
        """Waits for `what` after `start`. Answers where the output ends."""
        deadline = time.monotonic() + seconds
        while time.monotonic() < deadline:
            new = text()
            if guest and (died := GUEST_DIED.search(new)):
                raise ConnectionError(f"Linux in the driver VM ended, and the network with it: {died[0].decode()}")
            if re.search(what, new[start:]):
                return len(new)
            time.sleep(0.05)
        raise TimeoutError(f"no {what} after {seconds} s; the output so far:\n{text()[start:].decode(errors='replace')}")

    began = time.monotonic()

    def step(done):
        print(f"{time.monotonic() - began:5.1f} s  {done}", flush=True)

    wait_for(PROMPT, 0, 120)
    step("the shell is there")
    with socket.socket(socket.AF_UNIX) as connection:
        connection.settimeout(3)
        connection.connect(monitor)

        def send(command):
            connection.sendall(command.encode() + b"\n")
            time.sleep(0.12)

        def command(line):
            start = len(text())
            for key in line:
                name = f"shift-{key.lower()}" if key.isupper() else KEYS.get(key, key)
                send(f"sendkey {name} 40")
            send("sendkey ret 40")
            return start

        def ping():
            start = command(f"ping {ROUTER}")
            # Four answers, each with its time.
            for number in range(1, 5):
                wait_for(rf"\n{re.escape(ROUTER)} +{number} +[0-9.]+ ms".encode(), start, 30)
            wait_for(rb"\ntoren:/>", start, 30)
            start = command("ping 1,1,1,1")
            wait_for(rb"\n1,1,1,1: not an address or a name .*\ntoren:/>", start, 30)

        def fetch():
            start = command(f"fetch http://{SERVER}/a")
            page = f"\nHTTP/1.0 200 OK\nyou sent\nGET /a HTTP/1.0\nHost: {SERVER}\n\\[2Jnot cleared: åäö\ntoren:/>"
            wait_for(page.encode(), start, 30)
            start = command(f"fetch {SERVER}/long")
            end = wait_for(rb"\nthe end\ntoren:/>", start, 120)
            check_page(text()[start:end], 150)

        def encrypted():
            """`fetch` in the case `usb-net` trusts the test's authority, the one in an image does not (tests/run.sh)."""
            start = command(f"fetch https://{SERVER}/a")
            if guest:
                wait_for(REFUSED, start, 60)
                return
            page = f"\nHTTP/1.0 200 OK\nyou sent\nGET /a HTTP/1.0\nHost: {SERVER}\n\\[2Jnot cleared: åäö\ntoren:/>"
            wait_for(page.encode(), start, 60)
            start = command(f"fetch https://{SERVER}/records")
            end = wait_for(rb"\nthe end\ntoren:/>", start, 120)
            check_page(text()[start:end], 40)
            start = command(f"fetch https://{SERVER}/cut")
            wait_for(rb"\nnot the end\n.*the connection ended early.*\ntoren:/>", start, 60)
            start = command(f"fetch https://{SERVER}:444/a")
            wait_for(REFUSED, start, 60)

        def update_check():
            """`update check`, with one answer of the server after the other (tests/run.sh, `make_notices`)."""
            answer = Path(os.environ["TOREN_TEST_NOTICE"])
            for name, said in {
                "same": rb"\nThis is the latest version\.",
                "newer": rb"\nToren OS 0\.99\.0 \(2033-05-18, commit abc\)\nThat version is newer than this one\.",
                # Of another notice key, and with a head that is not the one the notice names.
                "forged": rb"\nThe answer cannot be trusted:",
                "changed": rb"\nThe answer cannot be trusted:",
            }.items():
                answer.write_bytes((answer.parent / name).read_bytes())
                start = command("update check")
                wait_for(said + rb".*\ntoren:/>", start, 60)

        def apps():
            """The app of toren-flatpak's test repository, with its runtime: installed, there, and removed."""
            app = "org.example.Hello"
            # A word that only the app's own text has, not its id.
            start = command("apps find goodbye")
            wait_for(rf"\n[+?] {re.escape(app)}  1 MB\n    Greeter: Says hello & goodbye\ntoren:/>".encode(), start, 60)
            start = command(f"apps install {app}")
            wait_for(rf"\n[+?] {re.escape(app)}\n(.*\n)*{re.escape(app)}: installed\ntoren:/>".encode(), start, 60)
            start = command("apps list")
            wait_for(rf"\n{re.escape(app)}  \(org.example.Platform/x86_64/1\)\ntoren:/>".encode(), start, 30)
            start = command(f"apps install {app}")
            wait_for(rb": the newest version is already installed\ntoren:/>", start, 30)
            for times in 1, 2:
                start = command(f"apps run {app}")
                end = wait_for(rb"\ntoren:/>", start, 60)
                output = text()[start:end].decode(errors="replace").split("\n", 1)[1]
                if output.rstrip() != APP.format("x" * times, times):
                    raise ValueError(f"the app wrote\n{output}")
            start = command(f"apps remove {app}")
            wait_for(rb": removed\ntoren:/>", start, 30)
            start = command(f"apps run {app}")
            wait_for(rb": not installed\ntoren:/>", start, 30)
            start = command("ls /apps/runtimes")
            wait_for(rb"\ntoren:/>", start, 30)
            if b"example" in text()[start:].split(b"\n", 1)[1]:
                raise ValueError("the runtime is still there, and no app needs it")
            start = command("apps install org.example.Nothing")
            wait_for(rb"no such app.*\ntoren:/>", start, 30)

        def linux():
            start = command(f"linux linux-network get {SERVER}:80")
            wait_for(rb"\nfailed: PermissionDenied\n(.*\n)*toren:/>", start, 30)
            start = command(f"linux --home linux-network get {SERVER}:80")
            end = wait_for(rb"\ntoren:/>", start, 60)
            output = text()[start:end].decode(errors="replace").split("\n", 1)[1]
            if output.rstrip() != LINUX:
                raise ValueError(f"the Linux program wrote\n{output}")

            start = command("linux linux-network here")
            end = wait_for(rb"\ntoren:/>", start, 60)
            output = text()[start:end].decode(errors="replace").split("\n", 1)[1]
            if output.rstrip() != HERE:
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
            wait_for(rb"\nfor this machine: Ok\(\(\)\)\ntwice: Err\(AddrInUse\)\n"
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
            step("online, four answers")
            fetch()
            step("a short page and a long one over TCP")
            encrypted()
            step("the certificate refused" if guest else "the same over https, and another authority refused")
            if not guest:
                update_check()
                step("a newer version found, and false answers refused")
                apps()
                step("an app installed, listed and removed")
                linux()
                step("the same for a Linux program")
                serve()
                step("three connections to a Linux program that listens")
            if "two" in case:
                # Both cards are Linux's. Without a cable in the first the second takes over, and stays until its own is out.
                if text().count(b"Driver VM: gets the network card") != 2:
                    raise ValueError("Linux did not get both cards")
                for back, out in ("net1", "net0"), ("net0", "net1"):
                    start = len(text())
                    send(f"set_link {back} on")
                    send(f"set_link {out} off")
                    wait_for(rb"linux: driver-vm: card gone", start, 30)
                    online(start)
                    ping()
                step("online through the other card, and back")
            if lent:
                return 0
            start = len(text())
            send("device_del adapter")
            start = wait_for(b"net-service: no network device", start, 30)
            send("device_add usb-net,id=adapter,netdev=net0,bus=xhci.0")
            online(start)
            ping()
            step("online again after unplugging, four answers")
            # `log save` ends the USB driver and starts it again (tests/log_save.py).
            start = command("log save")
            wait_for(rb"\nNot saved: no USB stick has a partition named TOREN-LOGS\n", start, 60)
            online(start)
            ping()
            step("online again after `log save`")
        finally:
            send("quit")
    return 0


if __name__ == "__main__":
    sys.exit(main())
