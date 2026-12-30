#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""fetch-satellite.py FOLDER: the source of xwayland-satellite 0.8.3 (MPL-2.0) into FOLDER, which must not be there yet.

From the archive that the Nix project keeps of sources: it is the project's tag v0.8.3 as one file whose checksum says all there is in
it. An archive that a forge makes of a tag has no such promise.
"""
import hashlib
import io
import os
import struct
import subprocess
import sys

URL = "https://cache.nixos.org/nar/1phn1s7kswlr8vim6b0j9xxxil7sdy9p23sdb6g24c7254426lbq.nar.zst"
SUM = "7851230829e230229e594d0f71936ffad0d87b4f122c53e34699723d8f0e16de"
LARGEST = 4 << 20


class Archive:
    def __init__(self, data):
        self.data = io.BytesIO(data)

    def text(self):
        (size,) = struct.unpack("<Q", self.data.read(8))
        text = self.data.read(size)
        if len(text) != size:
            sys.exit("the archive is cut short")
        self.data.read(-size % 8)
        return text

    def expect(self, wanted):
        if self.text() != wanted:
            sys.exit(f"the archive has no {wanted!r} where it should")

    def put(self, path):
        self.expect(b"(")
        self.expect(b"type")
        kind = self.text()
        if kind == b"regular":
            word, mode, text = self.text(), 0o644, b""
            if word == b"executable":
                self.expect(b"")
                word, mode = self.text(), 0o755
            if word == b"contents":
                text, word = self.text(), self.text()
            with open(path, "xb") as file:
                file.write(text)
            os.chmod(path, mode)
        elif kind == b"directory":
            os.mkdir(path)
            while (word := self.text()) == b"entry":
                self.expect(b"(")
                self.expect(b"name")
                name = self.text()
                if name in (b"", b".", b"..") or b"/" in name:
                    sys.exit(f"not a name: {name!r}")
                self.expect(b"node")
                self.put(os.path.join(path, os.fsdecode(name)))
                self.expect(b")")
        else:
            sys.exit(f"the archive has a {kind!r}")
        if word != b")":
            sys.exit("the archive is broken")


def main():
    fetch = ["curl", "--fail", "--silent", "--show-error", "--location", "--retry", "3", "--max-filesize", str(LARGEST), URL]
    packed = subprocess.run(fetch, check=True, capture_output=True).stdout
    unpack = ["zstd", "--decompress", "--stdout", "--memory=64MB"]
    data = subprocess.run(unpack, input=packed, check=True, capture_output=True).stdout
    if hashlib.sha256(data).hexdigest() != SUM:
        sys.exit("fetch-satellite.py: not the source that was expected")
    archive = Archive(data)
    archive.expect(b"nix-archive-1")
    archive.put(sys.argv[1])


main()
