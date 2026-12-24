#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Generate user/toren-weather/src/towns.txt: the towns that the weather app offers.

The towns come from GeoNames (CC BY 4.0, https://www.geonames.org/export/), as the PyPI package `geonamescache` has
them, and the names of their regions from the npm package `cities.json`, which has the same source. The names of the
countries come from Unicode CLDR (Unicode-3.0, PyPI package `babel`):

    pip download --no-deps geonamescache==3.0.2 babel==2.19.0 -d /tmp/towns
    curl -o /tmp/towns/cities.tgz https://registry.npmjs.org/cities.json/-/cities.json-1.1.67.tgz
    python3 tools/towns.py /tmp/towns/geonamescache-*.whl /tmp/towns/cities.tgz /tmp/towns/babel-*.whl
"""
import collections
import hashlib
import json
import pathlib
import sys
import tarfile
import tempfile
import unicodedata
import zipfile

from places import BABEL, LANGUAGES, names

SHA256 = {
    "towns": "b830e8942f2d58c7e68782dcf4dff2ffe8c4104a35ee881ed1ad4023cefcdba4",
    "regions": "212a63794a465757634675b023363f772d2b2321eb397ba9b93ad8fa2bbdcb5d",
    "babel": BABEL,
}
OUT = pathlib.Path(__file__).resolve().parent.parent / "user/toren-weather/src/towns.txt"
# All towns with this many people, and more towns down to 1000 people in a country with fewer than MOST of them.
PEOPLE, MOST = 5000, 1000
# Towns with at least this many people can be found by their names in other languages too.
KNOWN, KNOWN_IN_EUROPE = 1_000_000, 100_000
EUROPE = set("AD AL AT BA BE BG BY CH CY CZ DE DK EE ES FI FR GB GR HR HU IE IS IT LI LT LU LV MC MD ME MK MT NL NO PL "
             "PT RO RS RU SE SI SK SM TR UA VA XK".split())
# GeoNames has some names in English. The list shows a town's own name, in Latin letters; the English one is found too.
OWN_NAMES = {
    "AT": {"Vienna": "Wien"},
    "BE": {"Antwerp": "Antwerpen", "Brussels": "Bruxelles"},
    "CH": {"Geneva": "Genève"},
    "CZ": {"Prague": "Praha", "Pilsen": "Plzeň"},
    "DE": {"Munich": "München", "Nuremberg": "Nürnberg"},
    "DK": {"Århus": "Aarhus", "Copenhagen": "København"},
    "GR": {"Athens": "Athína", "Piraeus": "Pireás"},
    "IT": {"Florence": "Firenze", "Genoa": "Genova", "Milan": "Milano", "Naples": "Napoli", "Padua": "Padova",
           "Rome": "Roma", "Turin": "Torino", "Venice": "Venezia"},
    "LV": {"Riga": "Rīga"},
    "MX": {"Mexico City": "Ciudad de México"},
    "NL": {"The Hague": "Den Haag"},
    "PL": {"Warsaw": "Warszawa"},
    "PT": {"Lisbon": "Lisboa"},
    "RO": {"Bucharest": "București"},
    "RS": {"Belgrade": "Beograd"},
    "SE": {"Gothenburg": "Göteborg"},
    "TR": {"Istanbul": "İstanbul"},
    "UA": {"Kyiv": "Kyjiv"},
    "US": {"New York City": "New York"},
    "VN": {"Hanoi": "Hà Nội"},
}
# Letters that Unicode does not take apart into a plain one and a mark.
PLAIN = {"ß": "ss", "æ": "ae", "œ": "oe", "þ": "th", "ø": "o", "ł": "l", "đ": "d", "ð": "d", "ı": "i", "ŋ": "n",
         "ħ": "h", "ə": "a", "ɓ": "b", "ɗ": "d", "ƙ": "k", "ĸ": "k", "ŧ": "t"}


def plain(letter):
    """A small letter without its marks."""
    if letter in PLAIN:
        return PLAIN[letter]
    return "".join(c for c in unicodedata.normalize("NFD", letter) if not unicodedata.combining(c))


def fold(name):
    """As `fold` in user/toren-weather/src/towns.rs."""
    name = "".join(plain(letter) for letter in name.lower())
    return "".join(" " if c in "-–" else c for c in name if c not in "'’‘ʻʼ`").strip()


def letters():
    """The small Latin letters with marks, by what they are without."""
    groups = collections.defaultdict(str)
    for code in [*range(0xDF, 0x250), *range(0x250, 0x2B0), *range(0x1E00, 0x1F00)]:
        letter = chr(code)
        base = plain(letter)
        if letter.islower() and base != letter and base.isascii() and base.isalpha():
            groups[base] += letter
    return [f"~{base}\t{group}" for base, group in sorted(groups.items())]


def other_names(town, shown):
    """What else a user could type for a well-known town, without names that another one begins with."""
    own = fold(shown)
    known = KNOWN_IN_EUROPE if town["countrycode"] in EUROPE else KNOWN
    found = {fold(town["name"])}
    if town["population"] >= known:
        found |= {fold(name) for name in town["alternatenames"]
                  if len(name) > 3 and name[0].isupper() and all(ord(c) < 0x250 for c in name)}
    found = {name for name in found if name and "|" not in name and not own.startswith(name) and not name.startswith(own)}
    return sorted(name for name in found if not any(name != other and other.startswith(name) for other in found))


def checked(path, what):
    if hashlib.sha256(pathlib.Path(path).read_bytes()).hexdigest() != SHA256[what]:
        sys.exit(f"{path} is not the version that this tool knows")
    return path


def tenths(degrees):
    return int(degrees * 10 + (0.5 if degrees >= 0 else -0.5))


def country(code, name, towns, regions):
    towns.sort(key=lambda town: (-town["population"], town["geonameid"]))
    towns = [town for at, town in enumerate(towns) if at < MOST or town["population"] >= PEOPLE]
    zones = [zone for zone, _ in collections.Counter(town["timezone"] for town in towns).most_common()]
    places = sorted({regions.get(f"{code}.{town['admin1code']}", "") for town in towns} - {""})
    lines, seen = [], set()
    for town in towns:
        shown = OWN_NAMES.get(code, {}).get(town["name"], town["name"])
        if shown != town["name"] and town["population"] < 90_000:
            shown = town["name"]  # Another one with the same name.
        shown = unicodedata.normalize("NFC", shown).strip()
        assert shown[0] not in "=+@~#" and not set(shown) & set("|\t\n"), shown
        region = regions.get(f"{code}.{town['admin1code']}", "")
        position = f"{tenths(town['latitude'])}\t{tenths(town['longitude'])}"
        # Two of one name, side by side: the weather is the same.
        if (shown, position) in seen:
            continue
        seen.add((shown, position))
        line = "|".join([shown, *other_names(town, shown)]) + f"\t{position}\t"
        line += str(places.index(region)) if region else ""
        zone = zones.index(town["timezone"])
        lines.append(line + (f"\t{zone}" if zone else ""))
    return [f"={code}\t{name}", *("@" + zone for zone in zones), *("+" + place for place in places), *lines], len(lines)


def main(towns, regions, babel):
    with zipfile.ZipFile(checked(towns, "towns")) as package:
        towns = json.loads(package.read("geonamescache/data/cities1000.json"))
    with tarfile.open(checked(regions, "regions")) as package:
        regions = json.load(package.extractfile("package/admin1.json"))
    regions = {region["code"]: unicodedata.normalize("NFC", region["name"]) for region in regions}
    by_country = collections.defaultdict(list)
    for town in towns.values():
        by_country[town["countrycode"]].append(town)
    out = ["# Made by tools/towns.py from GeoNames (CC BY 4.0, changed: a selection, rounded, some names replaced) and",
           "# Unicode CLDR. Do not edit. `~`: a letter, and the ones that a search takes for it. `=`: a country, with its",
           "# name in " + ", ".join(LANGUAGES) + " (empty: as in English). `@`: its time zones. `+`: its regions. Then",
           "# its towns, the largest first: name|other names, latitude and longitude in tenths of a degree, region, zone",
           "# (none: the first).", *letters()]
    count = 0
    with tempfile.TemporaryDirectory() as folder:
        with zipfile.ZipFile(checked(babel, "babel")) as package:
            package.extractall(folder)
        sys.path.insert(0, folder)
        from babel import Locale
        locales = [Locale(language) for language in LANGUAGES]
        for code in sorted(by_country):
            name = names(locales, lambda locale: locale.territories[code])
            lines, more = country(code, name, by_country[code], regions)
            out += lines
            count += more
    OUT.write_text("\n".join(out) + "\n", encoding="utf-8")
    print(f"{len(by_country)} countries, {count} towns, {OUT.stat().st_size} bytes")


if __name__ == "__main__":
    main(*sys.argv[1:])
