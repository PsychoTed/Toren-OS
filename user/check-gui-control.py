#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0

"""Boot the ISO and check the GUI control client and server over Toren IPC."""

import argparse
import json
import os
import selectors
import subprocess
import sys
import time


def idle_samples(transcript):
    samples = []
    for line in transcript.splitlines():
        start = line.find(b'{"processes":')
        if start < 0:
            continue
        try:
            snapshot, _ = json.JSONDecoder().raw_decode(line[start:].decode())
        except (UnicodeDecodeError, json.JSONDecodeError):
            continue
        pids = {p["pid"] for p in snapshot["processes"]
                if p["name"] == "gui-control-server"}
        clients = {p["pid"] for p in snapshot["processes"]
                   if p["name"] == "gui-control-client"}
        threads = [t for t in snapshot["threads"] if t["pid"] in pids | clients]
        if len(pids) != 1 or len(clients) != 2 or len(threads) != 3:
            raise ValueError("expected one compositor and two live clients")
        if any(t["state"] != "blocked" for t in threads):
            raise ValueError("compositor and both idle clients must be blocked")
        server = next(t for t in threads if t["pid"] in pids)
        samples.append((server["id"], server["cpu_ms"]))
    return samples


def check(args, idle=False):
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
        idle_since = None
        first_sample_sent = False
        first_sample_at = None
        second_sample_sent = False
        passed_idle = False
        def send(command):
            qemu.stdin.write(command + b"\r")
            qemu.stdin.flush()
        deadline = time.monotonic() + 60
        try:
            while time.monotonic() < deadline:
                if selector.select(timeout=0.1):
                    chunk = os.read(qemu.stdout.fileno(), 4096)
                    if not chunk:
                        break
                    transcript.extend(chunk)
                if not sent and b"toren:/>" in transcript:
                    if idle:
                        send(b"session gui-control-server gui-control-client gui-control-client")
                    else:
                        send(b"pair gui-control gui-control-server gui-control-client")
                    sent = True
                if b"gui-control: FAIL" in transcript or b"gui-control-server: FAIL" in transcript:
                    break
                if idle:
                    if idle_since is None and transcript.count(b"gui-control: idle") == 2:
                        idle_since = time.monotonic()
                    if (idle_since is not None and not first_sample_sent
                            and time.monotonic() - idle_since >= 0.1):
                        send(b"ps --json")
                        first_sample_sent = True
                    if first_sample_sent and not passed_idle:
                        samples = idle_samples(transcript)
                        if len(samples) == 1 and first_sample_at is None:
                            first_sample_at = time.monotonic()
                        if (len(samples) == 1 and not second_sample_sent
                                and time.monotonic() - first_sample_at >= 1.0):
                            send(b"ps --json")
                            second_sample_sent = True
                        if len(samples) == 2:
                            if samples[0] != samples[1]:
                                raise ValueError(f"idle compositor CPU advanced: {samples}")
                            passed_idle = True
                            print(f"Idle compositor: 0 ms CPU delta over at least one second "
                                  f"({samples[0][1]} ms total, two blocked clients)")
                if (sent and transcript.count(b"gui-control: OK") == (2 if idle else 1)
                        and b"gui-control-server: peer closed" in transcript):
                    return not idle or passed_idle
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
    args = parser.parse_args()
    if not check(args) or not check(args, idle=True):
        sys.exit("GUI control IPC smoke test failed")
