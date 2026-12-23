#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Generate apps/settings/src/places.txt: the cities that Settings offers as time zones (ADR-0057).

The zones and their countries come from the IANA time zone database (public domain, PyPI package
`tzdata`), the names in each language from Unicode CLDR (Unicode-3.0, PyPI package `babel`). Use the
version of `tzdata` that tools/timezones.py names:

    pip download --no-deps tzdata==2026.6 babel==2.19.0 -d /tmp/tz
    python3 tools/places.py /tmp/tz/tzdata-*.whl /tmp/tz/babel-*.whl
"""
import hashlib
import pathlib
import sys
import tempfile
import zipfile

from timezones import SHA256 as TZDATA

BABEL = "6d49734aed1d595b2c065d012174df8c83964692f26fc461702281634dd7555b"
OUT = pathlib.Path(__file__).resolve().parent.parent / "apps/settings/src/places.txt"
LANGUAGES = ("en", "sv", "de", "fr")


def checked(path, sha256):
    if hashlib.sha256(pathlib.Path(path).read_bytes()).hexdigest() != sha256:
        sys.exit(f"{path} is not the version that this tool knows")
    return zipfile.ZipFile(path)


def names(locales, get):
    """A name in each language; empty where it is the English one."""
    # Without the soft hyphens that a few names have: a search would not find past them.
    english, *others = (get(locale).replace("\u00ad", "") for locale in locales)
    return "\t".join([english, *("" if name == english else name for name in others)]).rstrip("\t")


def main(tzdata, babel):
    zoneinfo = "tzdata/zoneinfo/"
    tables = checked(tzdata, TZDATA)
    lines = lambda name: [line.split("\t") for line in tables.read(zoneinfo + name).decode().splitlines()
                          if line and not line.startswith("#")]
    # Old names of the same place, by which CLDR may know it.
    links = [line.split()[1:] for line in tables.read(zoneinfo + "tzdata.zi").decode().splitlines()
             if line.startswith("L ")]
    with tempfile.TemporaryDirectory() as folder:
        checked(babel, BABEL).extractall(folder)
        sys.path.insert(0, folder)
        from babel import Locale
        from babel.core import get_global
        locales = [Locale(language) for language in LANGUAGES]
        aliases = get_global("zone_aliases")

        def city(locale, zone):
            same = [zone, aliases.get(zone), *(old for old, new in aliases.items() if new == zone),
                    *(old for new, old in links if new == zone and old.split("/")[0] == zone.split("/")[0]
                      and old in OLD_NAMES)]
            for name in filter(None, same):
                found = locale.time_zones.get(name, {}).get("city")
                if found:
                    return found
            return zone.rsplit("/", 1)[-1].replace("_", " ")

        zones = lines("zone.tab")
        countries = sorted({line[0] for line in zones})
        out = ["# Made by tools/places.py from the IANA time zone database and Unicode CLDR. Do not edit.",
               "# Countries: code, then the name in " + ", ".join(LANGUAGES) + " (empty: as in English)."]
        out += [code + "\t" + names(locales, lambda locale: locale.territories[code]) for code in countries]
        out += ["", "# Cities: zone, country, then the name in the same languages."]
        out += [f"{zone}\t{code}\t" + names(locales, lambda locale: city(locale, zone))
                for code, _, zone, *_ in sorted(zones, key=lambda line: line[2])]
    OUT.write_text("\n".join(out) + "\n", encoding="utf-8")
    print(f"{len(countries)} countries, {len(zones)} cities")


# Zones that got a new name, and that CLDR may still have under the old one.
OLD_NAMES = {"Asia/Calcutta", "Asia/Katmandu", "Asia/Saigon", "Asia/Rangoon", "Europe/Kiev", "America/Godthab",
             "Atlantic/Faeroe", "Pacific/Truk", "Pacific/Ponape", "Pacific/Enderbury", "Africa/Asmera"}


if __name__ == "__main__":
    main(*sys.argv[1:])
