#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Run the test-glass image at 4K. Times are guest nanoseconds under QEMU TCG."""
import argparse
import importlib.util
from pathlib import Path
import re
import statistics
import subprocess
import tempfile
import time

spec = importlib.util.spec_from_file_location("calc", Path(__file__).resolve().parents[1] / "apps/check-calculator.py")
calc = importlib.util.module_from_spec(spec)
spec.loader.exec_module(calc)


def measure(iso, monitor):
    with subprocess.Popen([
        "qemu-system-x86_64", "-M", "q35", "-accel", "tcg", "-cpu", "max", "-smp", "2",
        "-m", "1024M", "-nic", "none", "-vga", "none", "-device",
        "VGA,xres=3840,yres=2160,vgamem_mb=256", "-cdrom", iso, "-display", "none",
        "-serial", "stdio", "-monitor", "none", "-qmp", f"unix:{monitor},server,nowait", "-no-reboot",
    ], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.STDOUT) as qemu:
        log = bytearray()
        guest = calc.Guest(qemu, log)

        def key(name):
            calc.qmp(monitor, "send-key", {"keys": [{"type": "qcode", "data": name}]})
            time.sleep(0.7)

        try:
            guest.wait(lambda t: b"toren:/>" in t)
            guest.send(b"session --desktop gui-control-server")
            guest.wait(lambda t: b"gui-launcher: ready" in t, timeout=120)
            if calc.screen(monitor) != (3840, 2160):
                raise ValueError("the guest did not boot in 4K")
            key("meta_l")
            key("ret")
            guest.wait(lambda t: b"gui-terminal: ready" in t)
            time.sleep(3)
            key("f7")
            guest.wait(lambda t: b"glass-test done 0" in t, timeout=300)
            key("f11")
            time.sleep(4)
            key("f7")
            guest.wait(lambda t: b"glass-test done 1" in t, timeout=150)
        finally:
            qemu.terminate()
            print(log.decode(errors="replace"))
    samples = {}
    for kind, code, ns in re.findall(rb"glass-test (\w+) (\d+) (\d+)", log):
        if kind in (b"extent", b"done"):
            continue
        samples.setdefault((kind.decode(), int(code)), []).append(int(ns) / 1e6)
    if len(samples) != 39:
        raise ValueError("incomplete timing matrix")
    print("region case samples median_ms p95_ms")
    for (kind, code), values in sorted(samples.items()):
        if kind != "blur" and len(values) != 5:
            raise ValueError(f"incomplete samples for {kind} {code}")
        print(kind, code, len(values), round(statistics.median(values), 3), round(max(values), 3))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("iso")
    with tempfile.TemporaryDirectory() as folder:
        measure(parser.parse_args().iso, str(Path(folder) / "monitor"))
