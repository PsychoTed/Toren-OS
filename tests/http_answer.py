#!/usr/bin/env python3
"""A web server for one question, on standard input and output: QEMU starts it for every connection to the address in
tests/run.sh (`guestfwd`). Any other path than `/long` gets a short page with what the client sent."""
import sys


def main():
    head = b""
    while not head.endswith(b"\r\n\r\n"):
        byte = sys.stdin.buffer.read(1)
        if not byte:
            return 1
        head += byte
    lines = head.decode("latin-1").split("\r\n")
    if lines[0] == "GET /long HTTP/1.0":
        # More than the receive buffer in net-service holds, so that the window closes and opens.
        body = "".join(f"{number:05} {'x' * 1000}\n" for number in range(200)) + "the end\n"
    else:
        body = "\n".join(["you sent", *lines[:2], "\x1b[2Jnot cleared: \u00e5\u00e4\u00f6"]) + "\n"
    sys.stdout.buffer.write(b"HTTP/1.0 200 OK\r\nServer: test\r\n\r\n" + body.encode())
    sys.stdout.buffer.flush()
    return 0


if __name__ == "__main__":
    sys.exit(main())
