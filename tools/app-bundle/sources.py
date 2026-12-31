#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""sources.py MANIFESTS OUT: the source of the Linux apps that come with Toren, for whoever publishes an ISO with them.

MANIFESTS is the folder that `app-bundle --manifests BUNDLE MANIFESTS` wrote. The manifest in each app and runtime names every
archive with its SHA-256 and every git repository with its commit, so what is fetched is checked against that, and is the
source of exactly what is in the bundle. Three things are not named there:

  * The patches and build files of the runtime: the release of freedesktop-sdk that names every one of the runtime's sources.
  * The same for Wine: Flathub's repository, with its whole history.
  * Wine Mono and Wine Gecko, which come finished from WineHQ: the source that lies beside them there. It has no checksum
    in the manifest, only the server's certificate vouches for it.

OUT, a new folder, gets linux-apps-sources-1.tar and so on, each small enough for a release on GitHub, and
linux-apps-sources.txt, which says what each part was built from. If anything is missing, nothing is written
there, and the program says what.

Mesa, in a runtime of its own (org.freedesktop.Platform.GL.default), has no manifest. Its licenses do not ask for the source to come
along. The runtime's release has its build files (elements/extensions/mesa), which name it.

Options: --only TEXT fetches only from addresses with TEXT in them, to try it. The result is then not complete, and says so.
"""
import argparse
import collections
import concurrent.futures
import hashlib
import json
import re
import shutil
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path
from urllib.parse import urlparse

RUNTIME = "https://gitlab.com/freedesktop-sdk/freedesktop-sdk.git"
RUNTIME_ID = "org.freedesktop.Platform"
FLATHUB = "https://github.com/flathub/{}.git"
# WineHQ's finished parts, and the source beside them.
WINEHQ = re.compile(r"(https://dl\.winehq\.org/wine/(wine-(?:mono|gecko))/([0-9.]+)/)\2-\3-x86(?:_64)?\.tar\.xz")
# Others that keep archives. They have nothing to do with the makers of the runtime, but every file is checked.
NIXOS = "https://tarballs.nixos.org/sha256/{}"
GENTOO = "https://distfiles.gentoo.org/distfiles/{}/{}"
MACPORTS = "https://distfiles.macports.org/{}/{}"
# GitHub takes files under 2 GiB. A part that is itself longer than this is an error.
VOLUME = 1900 << 20
AT_ONCE = 12
# Not all of them at the same server.
PER_HOST = 4
TRIES = 3

hosts = collections.defaultdict(lambda: threading.Semaphore(PER_HOST))


def run(*command, **options):
    """Runs a program. An error has what it wrote."""
    result = subprocess.run([str(part) for part in command], capture_output=True, **options)
    if result.returncode:
        raise RuntimeError(f"{command[0]}: {result.stderr.decode(errors='replace').strip()[-300:]}")
    return result.stdout


def repeat(work):
    """Servers fail now and then."""
    for left in reversed(range(TRIES)):
        try:
            return work()
        except (RuntimeError, subprocess.TimeoutExpired):
            if not left:
                raise
            time.sleep(5 * (TRIES - left))


def git(folder, *arguments, **options):
    return run("git", "-C", folder, *arguments, **options)


def modules(manifest):
    """The modules with the ones inside them."""
    for module in manifest.get("modules", []):
        yield module
        yield from modules(module)


def commit_of(source):
    """`git describe` writes v6.18.41-0-g<commit>."""
    commit = re.search(r"(?:^|-g)([0-9a-f]{40})$", source.get("commit", ""))
    if not commit:
        raise RuntimeError(f"{source['url']}: no whole commit in the manifest, but {source.get('commit')!r}")
    return commit[1]


def fetch_archive(url, sha256, to):
    """`sha256` is None: there is none to check."""
    run("curl", "--fail", "--silent", "--show-error", "--location", "--proto", "=https,http", "--proto-redir", "=https,http",
        "--connect-timeout", 30, "--speed-limit", 1000, "--speed-time", 60, "--output", to, url)
    with open(to, "rb") as file:
        found = hashlib.file_digest(file, "sha256").hexdigest()
    if sha256 and found != sha256:
        raise RuntimeError(f"what came has SHA-256 {found}, not {sha256}")


def fetch_git(url, commit, to):
    """The files of one commit. Git checks them against the commit's own name."""
    with tempfile.TemporaryDirectory(dir=to.parent) as folder:
        git(folder, "init", "--quiet", "--bare")
        try:
            git(folder, "fetch", "--quiet", "--depth=1", url, commit, timeout=1200)
        except (RuntimeError, subprocess.TimeoutExpired):
            # Some servers give out only branches and tags.
            git(folder, "fetch", "--quiet", "--tags", url, "+refs/heads/*:refs/heads/*", timeout=2400)
        name = to.name.removesuffix(".tar.zst")
        tar = to.with_suffix("")
        git(folder, "archive", "--format=tar", f"--prefix={name}/", "--output", tar, commit)
        run("zstd", "--quiet", "--rm", "-10", "--threads=2", tar, "-o", to)


def runtime_release(manifest, version, folder):
    """The newest release of freedesktop-sdk that names all sources of the runtime and has all its patches."""
    names, paths = set(), set()
    for module in modules(manifest):
        for source in module.get("sources", []):
            if source["type"] in ("archive", "git"):
                names.add(source["sha256" if source["type"] == "archive" else "commit"])
            else:
                paths.add(source["path"])
    prefix = f"freedesktop-sdk-{version}."
    listed = repeat(lambda: git(folder, "ls-remote", "--tags", "--refs", RUNTIME)).decode()
    tags = [line.split("refs/tags/")[1] for line in listed.splitlines()]
    tags = [tag for tag in tags if tag.startswith(prefix) and tag.removeprefix(prefix).isdecimal()]
    tags.sort(key=lambda tag: int(tag.removeprefix(prefix)), reverse=True)
    closest = "no release"
    for tag in tags:
        repository = folder / tag
        repository.mkdir()
        git(repository, "init", "--quiet")
        repeat(lambda: git(repository, "fetch", "--quiet", "--depth=1", RUNTIME, f"refs/tags/{tag}"))
        git(repository, "checkout", "--quiet", "FETCH_HEAD")
        there = set()
        for path in repository.rglob("*"):
            if path.is_file() and not path.is_symlink() and ".git" not in path.relative_to(repository).parts[:1]:
                there |= set(re.findall(rb"[\w.+/-]{40,}", path.read_bytes()))
        missing = [name for name in names if name.encode() not in there]
        missing += [path for path in paths if not (repository / path).exists()]
        if not missing:
            return tag, repository
        if closest == "no release":
            closest = f"{tag} lacks {len(missing)}, such as {missing[0]}"
    raise RuntimeError(f"no release of freedesktop-sdk has all sources of the runtime: {closest}")


def mirrors(repository):
    """freedesktop-sdk's own mirrors, for when a server is away or an old file is gone: pairs of what an address begins
    with, and what stands there instead, the closest first."""
    # name: address, and in the other file under "aliases:" name:, with the addresses in a list.
    text = (repository / "include/_private/aliases.yml").read_text()
    aliases = dict(re.findall(r"^(\w+): (https://\S*)$", text, re.MULTILINE))
    found, alias = [], None
    for line in (repository / "include/_private/mirrors.yml").read_text().splitlines():
        if name := re.fullmatch(r"    ([\w-]+):\s*", line):
            alias = aliases.get(name[1])
        elif (address := re.fullmatch(r"    - (https://\S+)", line)) and alias:
            found.append((alias, address[1]))
    return sorted(found, key=lambda pair: len(pair[0]), reverse=True)


def file_name(url, commit=None):
    parts = urlparse(url).path.strip("/").removesuffix(".git").split("/")
    if commit:
        return f"{'-'.join(parts[-2:])}-{commit[:12]}.tar.zst"
    if "archive" in parts[2:3]:  # GitHub's own archives are named after the version alone.
        return f"{parts[1]}-{parts[-1]}"
    # sourceforge.net/projects/x/files/x.tar.gz/download
    return parts[-2] if parts[-1] == "download" else parts[-1]


def keepers(url, sha256):
    """Where other systems keep an archive, if they have it: NixOS under its SHA-256, Gentoo under its name in a folder named
    after the start of the name's BLAKE2b, MacPorts, which keeps old ones too, in a folder named after the program."""
    name = file_name(url)
    program = re.match(r"(.+?)[-_]v?[0-9]", name)
    return [NIXOS.format(sha256), GENTOO.format(hashlib.blake2b(name.encode()).hexdigest()[:2], name),
            *([MACPORTS.format(program[1], name)] if program else [])]


class Collection:
    def __init__(self, folder, only):
        self.folder = folder
        self.only = only
        self.wanted = {}  # (url, hash or commit): the file's name
        self.lines = []
        self.mirrors = []

    def add(self, url, check, commit=None):
        key = (url, commit or check)
        if key not in self.wanted:
            name = file_name(url, commit)
            if name in self.wanted.values():
                name = f"{hashlib.sha256(repr(key).encode()).hexdigest()[:8]}-{name}"
            self.wanted[key] = name
        return self.wanted[key]

    def add_manifest(self, title, manifest):
        self.lines += ["", f"== {title} ==", ""]
        for module in modules(manifest):
            used = []
            for source in module.get("sources", []):
                kind = source["type"] if isinstance(source, dict) else "file"
                if kind == "git":
                    used.append(self.add(source["url"], None, commit_of(source)))
                elif kind in ("archive", "file", "patch", "extra-data") and "url" in source:
                    if not source.get("sha256"):
                        raise RuntimeError(f"{module['name']}: no SHA-256 for {source['url']}")
                    used.append(self.add(source["url"], source["sha256"]))
                    finished = WINEHQ.fullmatch(source["url"])
                    if finished:
                        beside = f"{finished[1]}{finished[2]}-{finished[3]}-src.tar.xz"
                        used.append(self.add(beside, None) + " (its source)")
                elif kind in ("dir", "patch", "file") and "path" in source:
                    used.append(f"{source['path']} (in the build files)")
                elif kind not in ("script", "shell", "inline"):  # These are in the manifest itself.
                    raise RuntimeError(f"{module['name']}: a source of an unknown kind: {source}")
            self.lines.append(f"{module['name']}: {', '.join(dict.fromkeys(used)) or 'nothing of its own'}")

    def fetch(self):
        """Everything at once, as far as the servers like it. Returns what did not come."""
        jobs = {key: name for key, name in self.wanted.items() if not self.only or self.only in key[0]}

        def one(key, name):
            own, check = key
            # Only what is checked may come from somewhere else.
            # Their mirrors of files are folders called "raw" in repositories, those of repositories are not.
            is_git = name.endswith(".tar.zst")
            others = [there + own.removeprefix(here) for here, there in self.mirrors
                      if check and own.startswith(here) and is_git == (there.startswith("https://gitlab.com/") and "/raw/" not in there)]
            if check and not is_git:
                others += keepers(own, check)
            errors = []
            for url in [own, *others]:
                try:
                    with hosts[urlparse(url).netloc]:
                        fetch = fetch_git if is_git else fetch_archive
                        repeat(lambda: fetch(url, check, self.folder / name))
                    if errors:
                        print(f"sources.py: {name} came from {url}", flush=True)
                    return
                except (RuntimeError, subprocess.TimeoutExpired) as error:
                    errors.append(f"{url}: {error}")
            raise RuntimeError("; ".join(errors))

        failed = []
        with concurrent.futures.ThreadPoolExecutor(AT_ONCE) as pool:
            running = {pool.submit(one, key, name): key for key, name in jobs.items()}
            for number, done in enumerate(concurrent.futures.as_completed(running), 1):
                if done.exception():
                    failed.append(str(done.exception()))
                    print("sources.py: FAILED", failed[-1], flush=True)
                if number % 100 == 0 or number == len(jobs):
                    print(f"sources.py: {number} of {len(jobs)}", flush=True)
        return failed


def pack(folder, out):
    """Files into volumes, in the order of their names."""
    volumes, size = [[]], 0
    for path in sorted(folder.iterdir()):
        room = path.stat().st_size + 2048  # What tar adds to a file, at most.
        if room > VOLUME:
            raise RuntimeError(f"{path.name} is too big for a file in a release")
        if size + room > VOLUME:
            volumes.append([])
            size = 0
        volumes[-1].append(path.name)
        size += room
    where = {}
    for number, names in enumerate(volumes, 1):
        volume = f"linux-apps-sources-{number}.tar"
        listing = folder.parent / "names"
        listing.write_text("".join(f"{name}\n" for name in names))
        run("tar", "--create", "--file", out / volume, "--directory", folder, "--owner=0", "--group=0", "--numeric-owner",
            "--mtime=@0", "--remove-files", "--verbatim-files-from", "--files-from", listing)
        where |= dict.fromkeys(names, number)
    return where


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("manifests", type=Path)
    parser.add_argument("out", type=Path)
    parser.add_argument("--only")
    options = parser.parse_args()
    if options.out.exists():
        sys.exit(f"sources.py: {options.out} exists already")
    # git runs in folders of its own.
    options.out = options.out.resolve()
    work = options.out.with_name(options.out.name + ".work")
    shutil.rmtree(work, ignore_errors=True)
    files = work / "files"
    files.mkdir(parents=True)
    collection = Collection(files, options.only)

    found = sorted(options.manifests.glob("*_manifest.json"))
    if not found:
        sys.exit(f"sources.py: no manifests in {options.manifests}")
    for path in found:
        manifest = json.loads(path.read_text())
        title = path.name.removesuffix("_files_manifest.json")
        if "id" in manifest:  # An app, built by flatpak-builder.
            name = manifest["id"]
            history = work / "app"
            repeat(lambda: run("git", "clone", "--quiet", "--bare", FLATHUB.format(name), history))
            git(history, "bundle", "create", "--quiet", files / f"{name}-build-files.bundle", "--all")
            shutil.rmtree(history)
            built = f"{name}-build-files.bundle (a git bundle: `git clone` opens it)"
        elif f"_{RUNTIME_ID}_" in path.name:
            version = title.split("_")[2]
            name = RUNTIME_ID
            tag, repository = runtime_release(manifest, version, work)
            collection.mirrors = mirrors(repository)
            git(repository, "archive", "--format=tar.gz", f"--prefix={tag}/", "--output", files / f"{tag}.tar.gz", "FETCH_HEAD")
            print(f"sources.py: the runtime is {tag}", flush=True)
            built = f"{tag}.tar.gz, which names every source below"
        else:
            sys.exit(f"sources.py: do not know where the build files of {path.name} are")
        shutil.copy(path, files / f"{name}-manifest.json")
        collection.add_manifest(title, manifest)
        collection.lines += ["", f"Build files, with the patches: {built}. What was built: {name}-manifest.json"]

    failed = collection.fetch()
    if failed:
        sys.exit("sources.py: not complete, so nothing is written:\n  " + "\n  ".join(failed))
    options.out.mkdir()
    where = pack(files, options.out)
    with open(options.out / "linux-apps-sources.txt", "w", encoding="utf-8") as text:
        if options.only:
            text.write(f"NOT COMPLETE: only what is from {options.only}\n\n")
        text.write("The source of the Linux apps on the ISO of Toren OS (boot/user/linux-apps.bundle), which are Flathub's\n"
                   "packages, unchanged. For each part: the files it was built from. In which archive a file is stands at the end.\n"
                   "Mesa (org.freedesktop.Platform.GL.default, MIT) is not among them. The runtime's build files name its source.\n")
        text.write("\n".join(collection.lines) + "\n\n== Where the files are ==\n\n")
        for name, number in where.items():
            text.write(f"{number}  {name}\n")
    shutil.rmtree(work)
    for path in sorted(options.out.iterdir()):
        print(f"sources.py: {path.name}, {path.stat().st_size / 1e6:.0f} MB")


if __name__ == "__main__":
    main()
