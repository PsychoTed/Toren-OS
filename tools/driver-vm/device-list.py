#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""device-list.py KIND BUILD [--check]: which PCI devices the drivers of a guest say that they drive, from the tables that Linux's build
leaves in BUILD, into devices/KIND.txt. KIND is network, sound or graphics. Nobody writes these lists: a new Linux or another choice of
drivers brings its own. devices/rules.txt has the few exceptions. With --check nothing is written, and another list is an error.

`guest KIND`, a line `driver NAME`, then its devices: VENDOR:PRODUCT, perhaps /SUBVENDOR:SUBPRODUCT, perhaps @CLASS (one to three bytes). All numbers are
hexadecimal, `*` is any, and a product can be a range. user/toren-drivers reads them."""

import re
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent / "devices"
# Where Linux keeps the drivers of a kind. Every guest has a few others (serial ports, random numbers) that Toren lends nothing to.
FOLDERS = {"network": "kernel/drivers/net/", "sound": "kernel/sound/", "graphics": "kernel/drivers/gpu/"}
ALIAS = re.compile(r"pci:v(\*|\w{8})d(\*|\w{8})sv(\*|\w{8})sd(\*|\w{8})bc(\*|\w\w)sc(\*|\w\w)i(\*|\w\w)\*?")


def number(text):
    if text == "*":
        return "*"
    if int(text, 16) > 0xFFFF:
        sys.exit(f"device-list.py: {text} is no PCI number")
    return f"{int(text, 16):04x}"


def rules(kind):
    """Driver -> [(vendor, first, last)] of what stays."""
    all_rules = {}
    for line in (HERE / "rules.txt").read_text().splitlines():
        if not line or line.startswith("#"):
            continue
        of, driver, word, *devices = line.split()
        if of not in FOLDERS or word != "only" or not devices:
            sys.exit(f"device-list.py: rules.txt: {line}")
        if of != kind:
            continue
        stays = all_rules.setdefault(driver, [])
        for device in devices:
            vendor, _, products = device.partition(":")
            first, _, last = products.partition("-")
            stays.append((vendor, first or "0000", last or first or "ffff"))
    return all_rules


def limited(vendor, product, stays):
    """The products of this entry that the rules leave."""
    for maker, first, last in stays:
        if maker != vendor:
            continue
        if product != "*":
            if first <= product <= last:
                yield product
        elif (first, last) == ("0000", "ffff"):
            yield "*"
        else:
            yield first if first == last else f"{first}-{last}"


def devices(kind, build):
    folder = FOLDERS[kind]
    names = (build / "modules.builtin").read_text().splitlines()
    ours = {Path(name).stem.replace("-", "_") for name in names if name.startswith(folder)}
    exceptions = rules(kind)
    found = {}
    for entry in (build / "modules.builtin.modinfo").read_bytes().decode().split("\0"):
        driver, _, alias = entry.partition(".alias=")
        if driver not in ours or not alias.startswith("pci:"):
            continue
        fields = ALIAS.fullmatch(alias)
        if not fields:
            sys.exit(f"device-list.py: {driver} has the unknown entry {alias}")
        *numbers, base, sub, interface = fields.groups()
        vendor, product, subvendor, subproduct = map(number, numbers)
        if vendor == "*":
            sys.exit(f"device-list.py: {driver} takes devices of every maker: {alias}")
        classes = [base, sub, interface]
        while classes and classes[-1] == "*":
            classes.pop()
        if "*" in classes:
            sys.exit(f"device-list.py: {driver} has the unknown class {alias}")
        products = limited(vendor, product, exceptions[driver]) if driver in exceptions else [product]
        rest = f"/{subvendor}:{subproduct}" if (subvendor, subproduct) != ("*", "*") else ""
        rest += "@" + "".join(classes).lower() if classes else ""
        found.setdefault(driver, set()).update(f"{vendor}:{one}{rest}" for one in products)
    unused = exceptions.keys() - found.keys()
    if unused or not all(found.values()):
        sys.exit(f"device-list.py: rules.txt leaves nothing, or names a driver that is not there: {unused}")
    return found


def main():
    arguments = [one for one in sys.argv[1:] if one != "--check"]
    if len(arguments) != 2 or arguments[0] not in FOLDERS:
        sys.exit(__doc__)
    kind, build = arguments[0], Path(arguments[1])
    lines = [f"# The PCI devices of the {kind} guest. Made by tools/driver-vm/device-list.py, not by hand.", f"guest {kind}"]
    for driver, entries in sorted(devices(kind, build).items()):
        lines += [f"driver {driver}", *sorted(entries)]
    text, path = "\n".join(lines) + "\n", HERE / f"{kind}.txt"
    if "--check" not in sys.argv:
        path.write_text(text)
    elif not path.exists() or path.read_text() != text:
        sys.exit(f"device-list.py: devices/{kind}.txt is not what this Linux says. Run: tools/driver-vm/device-list.py {kind} {build}")
    print(f"{path.name}: {len(lines) - 2} lines")


main()
