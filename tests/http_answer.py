#!/usr/bin/env python3
"""A web server for one question, on standard input and output: QEMU starts it for every connection to the addresses in
tests/run.sh (`guestfwd`). With the name of a certificate in user/toren-tls/tests/certificates it speaks TLS (OpenSSL's).
`/long` is a long page, `/records` one of some TLS records, `/cut` ends without the end that TLS has, any other path gets a short page with what the client sent."""
import os
import ssl
import sys
import tempfile
from pathlib import Path

# The pages of numbered lines, and how many. `/long` is more than the receive buffer in net-service holds (128 KiB), so
# that the window closes and opens. `/records` is three TLS records: Toren's console takes most of the test's time.
PAGES = {"/long": 150, "/records": 40}

CERTIFICATES = Path(__file__).resolve().parent.parent / "user/toren-tls/tests/certificates"


class Plain:
    def read(self):
        return os.read(0, 4096)

    def write(self, data):
        while data:
            data = data[os.write(1, data) :]

    def end(self):
        pass


def tls(name):
    """A server's side of TLS with one of the certificates."""
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    with tempfile.NamedTemporaryFile("w") as pem:
        certificate = ssl.DER_cert_to_PEM_cert((CERTIFICATES / f"{name}.der").read_bytes())
        key = ssl.DER_cert_to_PEM_cert((CERTIFICATES / f"{name}.key").read_bytes())
        kind = "RSA" if name == "rsa" else "EC"
        pem.write(certificate + key.replace("CERTIFICATE", f"{kind} PRIVATE KEY"))
        pem.flush()
        context.load_cert_chain(pem.name)
    return context


class Encrypted(Plain):
    def __init__(self, name):
        context = tls(name)
        self.came, self.leaves = ssl.MemoryBIO(), ssl.MemoryBIO()
        self.tls = context.wrap_bio(self.came, self.leaves, server_side=True)
        self.do(lambda: self.tls.do_handshake() or True)

    def do(self, step):
        """What `step` answers, once the client has sent enough for it."""
        while True:
            try:
                result = step()
            except ssl.SSLWantReadError:
                result = None
            super().write(self.leaves.read())
            if result is not None:
                return result
            data = super().read()
            if not data:
                sys.exit(1)
            self.came.write(data)

    def read(self):
        return self.do(lambda: self.tls.read(4096))

    def write(self, data):
        self.do(lambda: self.tls.write(data))

    def end(self):
        try:
            self.tls.unwrap()
        except ssl.SSLWantReadError:
            pass
        super().write(self.leaves.read())


def main():
    client = Encrypted(sys.argv[1]) if sys.argv[1:] else Plain()
    head = b""
    while not head.endswith(b"\r\n\r\n"):
        data = client.read()
        if not data:
            return 1
        head += data
    lines = head.decode("latin-1").split("\r\n")
    if count := PAGES.get(lines[0].removeprefix("GET ").removesuffix(" HTTP/1.0")):
        body = "".join(f"{number:05} {'x' * 1000}\n" for number in range(count)) + "the end\n"
    elif lines[0] == "GET /cut HTTP/1.0":
        body = "not the end\n"
    else:
        body = "\n".join(["you sent", *lines[:2], "\x1b[2Jnot cleared: \u00e5\u00e4\u00f6"]) + "\n"
    client.write(b"HTTP/1.0 200 OK\r\nServer: test\r\n\r\n" + body.encode())
    if lines[0] != "GET /cut HTTP/1.0":
        client.end()
    return 0


if __name__ == "__main__":
    sys.exit(main())
