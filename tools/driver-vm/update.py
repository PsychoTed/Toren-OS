#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Brings the guests to a newer Linux and newer firmware, so that nobody writes versions or checksums by hand
(.github/workflows/driver-update.yml).

update.py look          looks for the newest Linux of our long-term line and the newest firmware that Ubuntu has, and writes their versions and
                        checksums into the scripts that fetch them. Prints what is new, or nothing.
update.py pin DIR       writes what was built into DIR: the checksums into guest.txt and packages/graphics-nvidia.txt, with new release names.
update.py image         lets image.txt name the guest of guest.txt. Prints its name, or nothing if it does already.

Not here: Mesa and the other programs in the guests, whose new versions need a person's look at how they are built."""

import gzip
import hashlib
import re
import subprocess
import sys
import tempfile
import urllib.request
from pathlib import Path

HERE = Path(__file__).resolve().parent
SOURCE = HERE / "fetch-source.sh"
FIRMWARE = HERE / "fetch-firmware.sh"
GRAPHICS_FIRMWARE = HERE / "fetch-graphics-firmware.sh"
GUEST, IMAGE = HERE / "guest.txt", HERE / "image.txt"
NVIDIA = HERE / "packages/graphics-nvidia.txt"
LINUX = "https://github.com/gregkh/linux"
UBUNTU = "https://archive.ubuntu.com/ubuntu"
# The release whose packages the scripts unpack, later ones first.
SUITES = ("resolute-updates", "resolute")
# The maintainer of Linux's stable versions, Greg Kroah-Hartman. The fingerprint is on https://www.kernel.org/signature.html, and linux-key.asc is the key.
MAINTAINER = "647F28654894E3BD457199BE38DBBDC86092693E"
KEYS = "/usr/share/keyrings/ubuntu-archive-keyring.gpg"


def fail(text):
    sys.exit(f"update.py: {text}")


def get(address):
    with urllib.request.urlopen(address, timeout=120) as answer:
        return answer.read()


def swap(text, pattern, new):
    """`text` with the one place that matches changed: a script that has changed its form is an error, never skipped."""
    text, count = re.subn(pattern, lambda _: new, text, flags=re.M)
    if count != 1:
        fail(f"{pattern} is there {count} times")
    return text


def numbers(version):
    return [int(part) for part in version.split(".")]


def signed_tag(tag, name):
    """The commit that `tag`, a tag object of git, gives the name `name`, if Linux's maintainer has signed it."""
    at = tag.find(b"-----BEGIN PGP SIGNATURE-----")
    if at < 0:
        fail(f"{name} is not signed")
    with tempfile.TemporaryDirectory() as folder:
        text, signature, key = (Path(folder) / part for part in ("text", "signature", "key"))
        text.write_bytes(tag[:at])
        signature.write_bytes(tag[at:])
        subprocess.run(["gpg", "--homedir", folder, "--quiet", "--dearmor", "--output", key, HERE / "linux-key.asc"], check=True)
        told = subprocess.run(["gpgv", "--status-fd", "1", "--keyring", key, signature, text], capture_output=True, text=True)
    good = re.findall(r"^\[GNUPG:\] GOODSIG ", told.stdout, re.M)
    signers = re.findall(r"^\[GNUPG:\] VALIDSIG .* ([0-9A-F]{40})$", told.stdout, re.M)
    if told.returncode or len(good) != 1 or signers != [MAINTAINER]:
        fail(f"{name} is not signed by {MAINTAINER}: {told.stderr}")
    head = re.match(r"object ([0-9a-f]{40})\ntype commit\ntag (\S+)\n", tag.decode())
    if not head or head[2] != name:
        fail(f"{name}: the signature is for another tag")
    return head[1]


def archive_sum(version):
    """The SHA-256 of the archive that fetch-source.sh gets, unpacked: made here from the signed tag, and GitHub's is the same, byte for byte."""
    name = f"v{version}"
    with tempfile.TemporaryDirectory() as folder:
        def git(*command, **more):
            return subprocess.run(["git", "-C", folder, *command], check=True, stdout=subprocess.PIPE, **more).stdout
        git("init", "--quiet", "--bare")
        git("fetch", "--quiet", "--depth", "1", LINUX, f"refs/tags/{name}:refs/tags/{name}")
        commit = signed_tag(git("cat-file", "tag", name), name)
        with subprocess.Popen(["git", "-C", folder, "archive", "--format=tar", f"--prefix=linux-{version}/", commit], stdout=subprocess.PIPE) as made:
            digest = hashlib.file_digest(made.stdout, "sha256")
        if made.returncode:
            fail(f"no archive of {name}")
    return digest.hexdigest()


def linux():
    """A newer Linux of the same line -> its version."""
    text = SOURCE.read_text()
    ours = re.search(r"^version=(\d+\.\d+\.\d+)$", text, re.M)[1]
    line = ours.rpartition(".")[0]
    tags = subprocess.run(["git", "ls-remote", "--tags", "--refs", LINUX, f"refs/tags/v{line}.*"], check=True, capture_output=True, text=True)
    found = re.findall(rf"refs/tags/v({re.escape(line)}\.\d+)$", tags.stdout, re.M)
    if not found:
        fail(f"no versions of Linux {line}")
    newest = max(found, key=numbers)
    if numbers(newest) <= numbers(ours):
        return None
    text = swap(text, rf"^version={re.escape(ours)}$", f"version={newest}")
    SOURCE.write_text(swap(text, r"^sum=[0-9a-f]{64}$", f"sum={archive_sum(newest)}"))
    return newest


def packages():
    """Ubuntu's firmware packages -> (version, SHA-256), from lists that Ubuntu has signed."""
    found = {}
    for suite in SUITES:
        with tempfile.NamedTemporaryFile() as signed:
            signed.write(get(f"{UBUNTU}/dists/{suite}/InRelease"))
            signed.flush()
            release = subprocess.run(["gpgv", "--quiet", "--keyring", KEYS, "--output", "-", signed.name], capture_output=True, text=True)
        if release.returncode:
            fail(f"{suite} is not signed by Ubuntu: {release.stderr}")
        # An old list of another suite is signed too.
        if not re.search(rf"^Suite: {re.escape(suite)}$", release.stdout, re.M):
            fail(f"the list of {suite} is for another suite")
        name = "main/binary-amd64/Packages.gz"
        # The SHA-256 is the only one that long.
        listed = re.search(rf"^ ([0-9a-f]{{64}}) +\d+ {re.escape(name)}$", release.stdout, re.M)
        content = get(f"{UBUNTU}/dists/{suite}/{name}")
        if not listed or hashlib.sha256(content).hexdigest() != listed[1]:
            fail(f"{suite}: {name} is not what the signed list says")
        for package in gzip.decompress(content).decode().split("\n\n"):
            fields = dict(re.findall(r"^(Package|Version|SHA256): (.*)$", package, re.M))
            if fields.get("Package", "").startswith("linux-firmware-"):
                found.setdefault(fields["Package"].removeprefix("linux-firmware-"), (fields["Version"], fields["SHA256"]))
    return found


def check_newer(maker, new, ours):
    """Ubuntu's list must never bring an older version back, which could have known faults."""
    if subprocess.run(["dpkg", "--compare-versions", new, "gt", ours]).returncode:
        fail(f"linux-firmware-{maker}: Ubuntu has {new}, which is not newer than {ours}")


def firmware():
    """Newer firmware -> what changed."""
    ubuntu = packages()
    changed = []

    def newest(maker):
        if maker not in ubuntu:
            fail(f"Ubuntu has no firmware of {maker}")
        version, sum_ = ubuntu[maker]
        parts = re.fullmatch(r"(\d{8}\.git[0-9a-f]+)-0ubuntu([0-9.]+)", version)
        if not parts or not re.fullmatch(r"[0-9a-f]{64}", sum_):
            fail(f"linux-firmware-{maker} has the unknown version {version} or checksum {sum_}")
        return parts[1], parts[2], sum_

    text = FIRMWARE.read_text()
    makers = re.findall(r"^fetch (\S+) (\S+) ([0-9a-f]{64})$", text, re.M)
    versions = {newest(maker)[0] for maker, *_ in makers}
    if len(versions) != 1:
        fail(f"the makers' packages have different versions, and the script knows one: {versions}")
    ours = re.search(r"^version=(\S+)$", text, re.M)[1]
    for maker, revision, sum_ in makers:
        version, new, new_sum = newest(maker)
        if (version, new, new_sum) != (ours, revision, sum_):
            check_newer(maker, f"{version}-0ubuntu{new}", f"{ours}-0ubuntu{revision}")
            text = swap(text, rf"^fetch {re.escape(maker)} \S+ [0-9a-f]{{64}}$", f"fetch {maker} {new} {new_sum}")
            changed.append(f"{maker} {version}-{new}")
    FIRMWARE.write_text(swap(text, r"^version=\S+$", f"version={versions.pop()}"))

    text = GRAPHICS_FIRMWARE.read_text()
    version, new, new_sum = newest("nvidia-graphics")
    old = re.search(r"^sum=([0-9a-f]{64})$", text, re.M)[1]
    if old != new_sum:
        check_newer("nvidia-graphics", f"{version}-0ubuntu{new}", re.search(r"\$\{package\}_(\S+)_all\.deb", text)[1])
        text = swap(text, r"^sum=[0-9a-f]{64}$", f"sum={new_sum}")
        text = swap(text, r"\$\{package\}_\S+_all\.deb", f"${{package}}_{version}-0ubuntu{new}_all.deb")
        GRAPHICS_FIRMWARE.write_text(text.replace("# This one has run on an RTX 2060.\n", "# Not tried on a real card yet.\n"))
        changed.append(f"nvidia-graphics {version}-{new}")
    return changed


def after(release, version):
    """The name after `release`: the next number, or 1 with another version."""
    name, number = release.rsplit("-", 1)
    name, old = name.rsplit("-", 1)
    return f"{name}-{version or old}-{int(number) + 1 if version in (None, old) else 1}"


def pin(built):
    text = GUEST.read_text()
    release = re.search(r"^release (\S+)$", text, re.M)[1]
    sums = re.findall(r"^([0-9a-f]{64})  (\S+)$", text, re.M)
    now = [(hashlib.sha256((built / name).read_bytes()).hexdigest(), name) for _, name in sums]
    if now != sums:
        version = re.search(r"^version=(\S+)$", SOURCE.read_text(), re.M)[1]
        head = re.split(r"^release ", text, flags=re.M)[0]
        GUEST.write_text(f"{head}release {after(release, version)}\n" + "".join(f"{sum_}  {name}\n" for sum_, name in now))
    text = NVIDIA.read_text()
    release = re.search(r"^release (\S+)$", text, re.M)[1]
    new = text
    for use, name in re.findall(r"^file (\S+) \d+ [0-9a-f]{96} (\S+)$", text, re.M):
        content = (built / name).read_bytes()
        new = swap(new, rf"^file {use} .*$", f"file {use} {len(content)} {hashlib.sha384(content).hexdigest()} {name}")
    if new != text:
        NVIDIA.write_text(swap(new, r"^release .*$", f"release {after(release, None)}"))


def image():
    # The comment at the top stays.
    (head, ours), (_, new) = (re.split(r"^(?=release )", path.read_text(), maxsplit=1, flags=re.M) for path in (IMAGE, GUEST))
    if ours != new:
        IMAGE.write_text(head + new)
        print(re.search(r"^release (\S+)$", new, re.M)[1])


def main():
    match sys.argv[1:]:
        case ["look"]:
            version = linux()
            for line in ([f"Linux {version}"] if version else []) + [f"firmware: {one}" for one in firmware()]:
                print(line)
        case ["pin", folder]:
            pin(Path(folder))
        case ["image"]:
            image()
        case _:
            sys.exit(__doc__)


if __name__ == "__main__":
    main()
