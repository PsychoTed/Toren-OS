#!/usr/bin/env python3
"""Vid tidsgräns: hämta varje processorkärnas register från QEMU:s monitor
och visa var kärnan står (RIP och funktion), så att en hängning i CI går att
förstå utan omkörning.

Användning: qemu_hang.py <monitor-socket> <seriell-logg> <kärnans-ELF>
Kärnan är KASLR-förskjuten; testläget skriver adressen till `exception`
(`TEST: kaslr exception=0x...`), och skillnaden mot ELF-filens symbol ger
förskjutningen.
"""
import re
import socket
import subprocess
import sys
import time


def monitor(path, cmd, cpus_wanted=None, limit=15):
    """Skicka `cmd` och läs svaret. Med alla kärnor snurrande i TCG på få
    värdkärnor kan monitorn svara långsamt (den behöver QEMU:s globala lås),
    så vänta upp till `limit` s, eller tills sista kärnans register kommit."""
    s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    s.settimeout(1)
    s.connect(path)
    out = b""
    s.sendall(cmd.encode() + b"\n")
    end = time.time() + limit
    while time.time() < end:
        try:
            chunk = s.recv(65536)
        except socket.timeout:
            continue
        if not chunk:
            break
        out += chunk
        if cpus_wanted is not None and out.count(b"CPU#") >= cpus_wanted and out.rstrip().endswith(b"(qemu)"):
            break
    s.close()
    return out.decode(errors="replace")


def main():
    mon, log, elf = sys.argv[1:4]
    cpus = monitor(mon, "info cpus", limit=10).count("CPU #")
    regs = monitor(mon, "info registers -a", cpus_wanted=cpus or None)
    offset = None
    try:
        text = open(log, errors="replace").read()
        m = re.findall(r"TEST: kaslr exception=0x([0-9a-f]+)", text)
        sym = subprocess.run(["nm", "-C", elf], capture_output=True, text=True).stdout
        s = [l.split()[0] for l in sym.splitlines() if l.endswith(" kernel::panic::exception")]
        if m and s:
            offset = int(m[-1], 16) - int(s[0], 16)
    except OSError:
        pass
    printed = 0
    for block in re.split(r"\n(?=CPU#\d+)", regs):
        c = re.search(r"CPU#(\d+)", block)
        rip = re.search(r"RIP=([0-9a-f]+)", block)
        fl = re.search(r"RFL=([0-9a-f]+)", block)
        hlt = re.search(r"HLT=(\d)", block)
        if not (c and rip):
            continue
        r = int(rip.group(1), 16)
        where = "?"
        if offset is not None and r >= 0xFFFF_8000_0000_0000:
            out = subprocess.run(["addr2line", "-f", "-C", "-i", "-e", elf, hex(r - offset)], capture_output=True, text=True).stdout.split("\n")
            where = " <- ".join(f for f in out[0::2] if f)
        print(f"cpu{c.group(1)} rip={r:#x} rflags={fl.group(1) if fl else '?'} hlt={hlt.group(1) if hlt else '?'} {where}")
        printed += 1
    if printed == 0:
        print(f"inga register från monitorn (kärnor: {cpus}, {len(regs)} byte svar): {regs[-300:]!r}")


if __name__ == "__main__":
    main()
