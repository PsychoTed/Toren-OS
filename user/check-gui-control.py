#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0

"""Boot the ISO and check the GUI control client and server over Toren IPC."""

import argparse
import os
import selectors
import subprocess
import sys
import time


def check(args):
    with subprocess.Popen(
        [
            args.qemu,
            "-M", "q35", "-cpu", "max", "-m", "512M", "-smp", "2",
            "-nic", "none", "-cdrom", args.iso, "-display", "none",
            "-serial", "stdio", "-monitor", "none", "-no-reboot",
        ],
        stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
    ) as qemu, selectors.DefaultSelector() as selector:
        selector.register(qemu.stdout, selectors.EVENT_READ)
        transcript = bytearray()
        sent = False
        deadline = time.monotonic() + 60
        try:
            while time.monotonic() < deadline:
                if not selector.select(timeout=0.5):
                    continue
                chunk = os.read(qemu.stdout.fileno(), 4096)
                if not chunk:
                    break
                transcript.extend(chunk)
                if not sent and b"toren:/>" in transcript:
                    qemu.stdin.write(b"pair gui-control gui-control-server gui-control-client\r")
                    qemu.stdin.flush()
                    sent = True
                if b"gui-control: FAIL" in transcript or b"gui-control-server: FAIL" in transcript:
                    break
                if (sent and b"gui-control: OK" in transcript
                        and b"gui-control-server: peer closed" in transcript):
                    return True
            return False
        finally:
            sys.stdout.write(transcript.decode("utf-8", errors="replace"))
            if qemu.poll() is None:
                qemu.terminate()
                try:
                    qemu.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    qemu.kill()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("iso")
    parser.add_argument("--qemu", default="qemu-system-x86_64")
    if not check(parser.parse_args()):
        sys.exit("GUI control IPC smoke test failed")
