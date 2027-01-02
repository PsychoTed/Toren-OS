#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Tests what stands between driver-update.yml's downloads and the repository: apply-change.sh and the signature in update.py. And that license.sh
finds a license in both forms that Ubuntu's packages have had."""

import gzip
import os
import runpy
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
ENV = {"PATH": os.environ["PATH"], "GIT_CONFIG_GLOBAL": "/dev/null", "GIT_CONFIG_SYSTEM": "/dev/null",
       **{f"GIT_{who}_{what}": "a@b.invalid" for who in ("AUTHOR", "COMMITTER") for what in ("NAME", "EMAIL")}}


def git(at, *command):
    return subprocess.run(["git", *command], cwd=at, env=ENV, check=True, capture_output=True).stdout


def rename(at):
    (at / "list.txt").unlink()
    (at / "job.yml").rename(at / "list.txt")


def link(at):
    (at / "list.txt").unlink()
    (at / "list.txt").symlink_to("job.yml")


CASES = {
    "only the file named": (True, lambda at: (at / "list.txt").write_text("new\n" * 20)),
    "nothing": (True, lambda at: None),
    "another file": (False, lambda at: (at / "job.yml").write_text("bad\n")),
    "another file is renamed to it": (False, rename),
    "it becomes a link": (False, link),
    "it becomes a program": (False, lambda at: (at / "list.txt").chmod(0o755)),
    "it is removed": (False, lambda at: (at / "list.txt").unlink()),
    "a new file": (False, lambda at: (at / "new\nlist.txt").write_text("bad\n")),
}


def changes():
    for name, (good, change) in CASES.items():
        for form in ("-M", "--no-renames"):
            with tempfile.TemporaryDirectory() as folder:
                at = Path(folder) / "repository"
                at.mkdir()
                git(at, "init", "-q")
                (at / "list.txt").write_text("old\n" * 20)
                (at / "job.yml").write_text("".join(f"step {n}\n" for n in range(20)))
                git(at, "add", "-A")
                git(at, "commit", "-qm", "before")
                change(at)
                git(at, "add", "-A")
                patch = Path(folder) / "patch"
                patch.write_bytes(git(at, "diff", "--cached", "--binary", form))
                if name == "another file is renamed to it" and form == "-M":
                    # As `git diff` writes it when the file is not there before: only the new name is in the numbers.
                    patch.write_text("diff --git a/job.yml b/list.txt\nsimilarity index 100%\nrename from job.yml\nrename to list.txt\n")
                    git(at, "reset", "-q", "--hard")
                    git(at, "rm", "-q", "list.txt")
                    git(at, "commit", "-qm", "without it")
                git(at, "reset", "-q", "--hard")
                done = subprocess.run([HERE / "apply-change.sh", patch, "list.txt"], cwd=at, env=ENV, capture_output=True, text=True)
                # It must be refused by the check, not because the patch is broken.
                if (done.returncode == 0) != good or not good and "not allowed" not in done.stderr:
                    sys.exit(f"FAIL {name} ({form}): {done.returncode} {done.stderr}")
        print(f"ok: {name}: {'applied' if good else 'refused'}")


def signature():
    signed = runpy.run_path(str(HERE / "update.py"), run_name="update")["signed_tag"]
    # The real tag of Linux 6.18.70, as its maintainer has signed it.
    tag = (HERE / "test-tag.txt").read_bytes()
    commit = tag.split(b"\n")[0].split()[1].decode()
    if signed(tag, "v6.18.70") != commit:
        sys.exit("FAIL the real tag")
    for what, other, name in (("another commit", tag.replace(commit.encode(), b"0" * 40), "v6.18.70"), ("another version's tag", tag, "v6.18.71"),
                              ("no signature", tag.split(b"-----BEGIN")[0], "v6.18.70")):
        try:
            signed(other, name)
        except SystemExit:
            print(f"ok: {what} is refused")
        else:
            sys.exit(f"FAIL {what} was taken")


def licenses():
    text = "One card only.\n\n  No warranty.\n"
    together = ("Files: a/*\nCopyright: A\nLicense: Redistributable-a\n\nLicense: Redistributable-a-b\n Another one.\n\n"
                "License: Redistributable-a\n One card only.\n .\n   No warranty.\n\nLicense: GPL-2+\n Not this.\n")
    for form, file, content in (("its own file", "licenses/LICENCE.a.txt.gz", gzip.compress(text.encode())), ("all in one", "copyright", together.encode())):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "usr/share/doc/linux-firmware-maker" / file
            path.parent.mkdir(parents=True)
            path.write_bytes(content)
            (path.parents[len(Path(file).parts) - 1] / "copyright").touch()
            found = subprocess.run([HERE / "license.sh", folder, "LICENCE.a.txt"], capture_output=True, text=True)
            missing = subprocess.run([HERE / "license.sh", folder, "LICENSE.none"], capture_output=True, text=True)
        if found.stdout != text or found.returncode or not missing.returncode:
            sys.exit(f"FAIL license, {form}: {found} {missing}")
        print(f"ok: a license is found, {form}, and a missing one is an error")


changes()
signature()
licenses()
