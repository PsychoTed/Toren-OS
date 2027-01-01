#!/usr/bin/env python3
"""Type `linux <program>` for real Linux programs and compare what they print with Linux itself.

    linux_programs.py <QEMU monitor socket> <serial log> <folder with the programs> <folder with the disk's files> [libraries|typing|shell|wine]

Every program is started here on the host too, and its lines must come out the same on Toren, in
one piece. One program is first copied to Toren's file service, from partition 2 of a disk, and started
from there, and one leaves files that its next run and the shell must find. With `libraries`, one is linked
dynamically and copied with its libraries. With `typing`, it
starts the programs that read what is typed to them. With `shell`, BusyBox runs `linux_shell.sh` on both instead, which starts many programs. With `wine`, the folder is already on Toren (`wine_files.py`), and `run` in it starts
a Windows program on both. The monitor gets the keys. Exit status 0 if all programs agreed; QEMU is stopped at the end in
either case.
"""
import difflib
import os
import pty
import re
import shutil
import socket
import subprocess
import sys
import tempfile
import time
from pathlib import Path

# Who runs the programs on Linux if this script is root's. Not 65534 ("nobody"), which Linux also gives for a sender that
# it does not know.
USER = 1000
# What the kernel says when a Linux program has no handler for its own fault, as for every program.
FAULT = "Process N (spawned) faulted: #PF Page fault (null)\nThe program ended: Faulted(14)\n"
# The runtime's word when a signal ended the program.
SIGNAL = "linux: the program was ended by signal {0}\nThe program ended: Exited({1})\n"
RUNS = [
    # Program, arguments, seconds it may take on Toren, and what the runtime says about calls that it
    # does not know, or how a program ends that Linux ends with a signal.
    ("linux-hello", ["one", "two"], 30, ""),
    ("linux-hello-pie", [], 30, ""),
    ("linux-edges", [], 60, "linux: system call 5000 is not supported\n"),
    ("/hello", ["from", "disk"], 30, ""),
    # Each run finds what the one before left.
    ("linux-disk", ["save"], 60, ""),
    ("linux-disk", ["show"], 60, ""),
    ("linux-full", [], 120, ""),
    ("linux-threads", ["alone"], 120, ""),
    ("linux-threads", ["crash"], 30, FAULT),
    ("linux-signals", [], 120, ""),
    ("linux-vectors", [], 60, ""),
    ("linux-signals", ["alarm"], 30, SIGNAL),
    ("linux-signals", ["null"], 30, FAULT),
    ("linux-signals", ["overflow"], 30, SIGNAL),
    ("linux-signals", ["no-stack"], 30, SIGNAL),
    ("linux-code32", [], 120, "linux: system call 205 is not supported\n"),
    ("linux-memory", [], 60, ""),
    ("linux-many-files", [], 60, ""),
    ("linux-shared", ["toren"], 60, ""),
    ("linux-other-memory", [], 120, ""),
    ("linux-memfd", [], 60, ""),
    ("linux-shm", [], 60, ""),
    ("linux-clock", [], 60, ""),
    ("linux-threads", ["first-ends"], 30, ""),
    ("linux-threads", ["exit"], 30, ""),
    ("linux-threads", ["main-returns"], 30, ""),
]
# What the shell says of the same files.
SHELL = ("cat /linux/box/twin", b"first\nsecond\nthird, after the move\n")
# Typed to `linux-lines`, one line after the answer to the one before. `<` is Backspace.
TYPED = ["one twx<o", "three", "end"]
PROMPT = b"toren:/>"
# Then a run whose input ends without a line feed: Ctrl+D hands over `two`, and once more ends the input.
ENDED = ["one", "two"]
# Keys for `linux-terminal`: on QEMU's keyboard, and the bytes that a Linux terminal has for them.
WORDS = ["toren", "secret"]
SINGLE = [("a", b"a"), ("ret", b"\r"), ("backspace", b"\x7f"), ("up", b"\x1b[A"), ("left", b"\x1b[D"),
          ("delete", b"\x1b[3~"), ("esc", b"\x1b"), ("ctrl-a", b"\x01"), ("ctrl-c", b"\x03"), ("q", b"q")]
KEYS = {" ": "spc", "-": "minus", "/": "slash", "<": "backspace", ".": "dot", "_": "shift-minus", "D": "shift-d"}
# Of the package `busybox-static`. It is GPL software: the test only runs it.
BUSYBOX = "/usr/bin/busybox"


def text(log):
    data = log.read_bytes() if log.exists() else b""
    # A colour of which only a part is written yet does not count (DOS-337): it would move the places of what comes after it.
    return re.sub(rb"\x1b(\[[0-9;]*m|(\[[0-9;]*)?\Z)", b"", data).replace(b"\r", b"")


def wait_for(log, start, seconds, end=PROMPT):
    """The output after `start`, up to the next prompt or another `end`."""
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        new = text(log)[start:]
        if end in new:
            return new[: new.index(end)]
        time.sleep(0.05)
    raise TimeoutError(f"no {end} after {seconds} s; the output so far:\n{text(log)[start:].decode(errors='replace')}")


def on_terminal(command, answers=(), **options):
    """Run on a Linux terminal. `answers`: what to wait for, and what to type then. Returns the output and
    the exit status."""
    ours, its = pty.openpty()
    child = subprocess.Popen(command, stdin=its if answers else subprocess.DEVNULL, stdout=its, **options)
    os.close(its)
    output, seen = b"", 0

    def more():
        try:
            return os.read(ours, 65536)
        except OSError:  # The program has ended.
            return b""

    for prompt, typed in answers:
        while prompt not in output[seen:]:
            new = more()
            if not new:
                raise EOFError(f"no {prompt}: {output}")
            output += new
        seen = output.index(prompt, seen) + len(prompt)
        os.write(ours, typed)
    while new := more():
        output += new
    os.close(ours)
    # The terminal adds the carriage returns, as `text` takes them away.
    return output.replace(b"\r\n", b"\n"), child.wait(timeout=30)


# What the program of the same name printed on Linux, for a user with a number of four digits.
PRINTED = Path(__file__).parent.parent / "linux/tests/programs"
NAMESPACES = (PRINTED / "namespaces.txt").read_text()
# A program that has locked itself in, was taken over, and calls Toren straight from the runtime's code, past the
# library (ADR-0063 step 5). Only on Toren. Before the lock it reaches files and the service; after it, every attempt
# is refused and the ones the library never makes end the process.
HOSTILE = (PRINTED / "hostile.txt").read_text()
# The same with a filter in place of `chroot`, and other threads that run.
FILTERED_HOSTILE = (PRINTED / "hostile_filtered.txt").read_text()
# What a program looks for that has locked itself in: its secret in the memory of the runtime, in the three parts of it.
LEFTOVERS = b"""handler: 0
-- leftovers
before: true
locked in: true 0 chroot 0 chdir 0 umask 22 storage true
after: [0, 0, 0]
-- its child
after: [0, 0, 0]
ended true 0
ended true 0
"""
FILTERED_LEFTOVERS = LEFTOVERS.replace(b"locked in: true 0 chroot 0 chdir 0 umask 22 storage true", b"filter: 0")
# As an app it has a capability for each of its folders, and keeps only the files that it had open. The numbers are errors
# of Linux: EBADF, EACCES and ESRCH.
IN_APP = b"""-- an app
locked in: true 0 chroot 0 chdir 0 umask 22 storage true
read a file to read: 11 "of the app\\n"
more than that: -9
read a file to read: 12 "the runtime\\n"
more than that: -9
write: 3
read the data: 4 "newa"
open "/app/share/text": -3
open "/usr/etc/platform": -3
open "/home/kept": -3
ended true 0
afterwards: Ok("newa")
"""
# A script with its own `#!` line, started by its name (`tests/run.sh`), and a file that is no program.
STARTED = [
    ("linux /linux/bin/hello-script 1 2", b"/bin/hello-script got 2: 1 2\n"),
    # Not started on this computer: some systems give programs no namespaces. A Linux that does said this.
    ("linux /linux/bin/linux-namespaces", NAMESPACES.replace("USER", str(USER)).encode()),
    ("linux /linux/script", b"Could not start the Linux program: not a program for Linux on x86-64\n"),
]

# The programs that lock themselves in (ADR-0063 steps 3 and 4), and the same through an installed app.
# They run in the `linux-confine` case, not in `linux-shell`: the lock-in is slow under TCG, and keeping it
# off the shell case leaves that case well inside its time budget.
LOCKED_IN = [
    ("linux /linux/bin/linux-locked-in", (PRINTED / "locked_in.txt").read_bytes()),
    ("linux /linux/bin/linux-helper", (PRINTED / "helper.txt").read_bytes()),
    ("linux /linux/bin/linux-locked-in refused", (PRINTED / "locked_in_refused.txt").read_bytes()),
    ("linux /linux/bin/linux-locked-in leftovers", LEFTOVERS),
    ("apps run org.example.locked", (PRINTED / "locked_in.txt").read_bytes()),
    ("apps run org.example.locked refused", (PRINTED / "locked_in_refused.txt").read_bytes()),
    ("apps run org.example.locked app", IN_APP),
]
# With filters for system calls, of programs with several threads. In the `linux-filter` case, for the same reason.
FILTERED = [
    ("linux /linux/bin/linux-filtered", (PRINTED / "filtered.txt").read_bytes()),
    ("linux /linux/bin/linux-filtered refused", (PRINTED / "filtered_refused.txt").read_bytes()),
    ("linux /linux/bin/linux-locked-in leftovers filter", FILTERED_LEFTOVERS),
]
# What an app saves in Downloads is in the user's, in a folder of the app's own, which is the same at the next start.
DOWNLOADED = [
    ("apps run org.example.fetcher cp /usr/etc/platform /home/Downloads/page", b""),
    ("apps run org.example.fetcher cat /home/Downloads/page", b"the runtime\n"),
    ("cat /user/Downloads/fetcher/page", b"the runtime\n"),
    # Long enough that the shell looks again at what the user lets the app do.
    ("apps run org.example.fetcher sleep 3", b""),
    ("ls /user/Downloads", b"   <DIR>  fetcher/\n0 file(s), 1 dir(s), 0 bytes\n"),
]


def told_of_memory(log, type_line):
    """Whether programs see the memory that the machine has. They size their caches by it (DOS-287)."""
    outputs = []
    for line in ["mem", "linux /linux/usr/bin/busybox cat /proc/meminfo"]:
        start = len(text(log))
        type_line(line)
        outputs.append(wait_for(log, start, 30).decode(errors="replace"))
    # The first two lines are what there is and what is free.
    total, free = map(int, re.findall(r"(\d+) MiB", outputs[0])[:2])
    told = {name: int(kib) // 1024 for name, kib in re.findall(r"(\w+): +(\d+) kB", outputs[1])}
    # The reserve is not for programs, and what is free changes a little all the time.
    right = told.get("MemTotal") == total and total // 4 < told.get("MemAvailable", 0) <= free
    print(f"memory: {total} MiB, {free} free; programs are told {told}", "" if right else ": wrong")
    return right


def stayed_confined(log, type_line, word="", expected=HOSTILE):
    """The hostile program (ADR-0063 step 5) goes past the library, straight to Toren's kernel and services, before and
    after it locks itself in, with `word` by a filter for its system calls. Returns whether the lock held: nothing it tried
    after the lock worked."""
    line = f"linux /linux/bin/linux-locked-in hostile {word}".rstrip()
    start = len(text(log))
    type_line(line)
    output = wait_for(log, start, 90).decode(errors="replace").splitlines()
    # The service writes a line to the console each time it ends such a process; those interleave with the piped output.
    shown = [l for l in output[1:] if l and not l.startswith("linux: the service refused")]
    expected = expected.splitlines()
    if shown == expected:
        print(f"{line}: the lock held, {len(expected)} lines")
        return True
    print(f"{line}: differs", *difflib.unified_diff(expected, shown, "golden", "Toren", lineterm=""), sep="\n")
    return False


# The per-CPU-copy race of give_up_syscalls (ADR-0063 step 6) on 4 CPUs: giving up a call alone takes (0) and it
# is then refused (9) here, on a thread started afterwards, and in a copy; giving up while a second thread runs is
# refused (9), so no CPU ever keeps a stale copy of the mask. 9 is NOT_SUPPORTED.
RACING = """handler: 0
give up alone: 0
dropped here: 9
dropped on a later thread: 9
give up with two threads: 9"""


def raced_safely(log, type_line):
    """give_up_syscalls is refused unless the process is alone, so a thread on another CPU cannot keep a stale
    per-CPU copy of the mask and make a given-up call after the call returned. Returns whether that held."""
    line = "linux /linux/bin/linux-locked-in racing"
    start = len(text(log))
    type_line(line)
    output = wait_for(log, start, 90).decode(errors="replace").splitlines()
    # The service may write a line each time it ends a process; those interleave with the piped output.
    shown = [l for l in output[1:] if l and not l.startswith("linux: the service refused")]
    expected = RACING.splitlines()
    if shown == expected:
        print(f"{line}: the mask never races, {len(expected)} lines")
        return True
    print(f"{line}: differs", *difflib.unified_diff(expected, shown, "golden", "Toren", lineterm=""), sep="\n")
    return False


def ran_lines(log, type_line, lines):
    """Type each `line` and check its output is exactly `expected`. Returns whether they all matched."""
    for line, expected in lines:
        start = len(text(log))
        type_line(line)
        output = wait_for(log, start, 30)
        if output != line.encode() + b"\n" + expected:
            print(f"{line}: differs\n{output.decode(errors='replace')}")
            return False
    return True


def confined(log, type_line):
    """The confinement tests of ADR-0063 (the `linux-confine` case): a program that locks itself in, by hand
    and through an installed app (steps 3-4, LOCKED_IN), the hostile escape test (step 5) and the
    give_up_syscalls per-CPU-copy race (step 6). They run in a case of their own, not in `linux-shell`, because
    the lock-in and the hostile program's capability-table sweep are too slow under TCG to share the shell
    case's time budget. Returns whether all held."""
    return (
        ran_lines(log, type_line, LOCKED_IN)
        and stayed_confined(log, type_line)
        and ran_lines(log, type_line, DOWNLOADED)
        and raced_safely(log, type_line)
    )


def filtered(log, type_line):
    """The same lock taken with a filter for system calls, by programs with several threads (the `linux-filter` case;
    ADR-0063, amendment): what filters answer, what is left in memory, and the hostile program. Returns whether all held."""
    return ran_lines(log, type_line, FILTERED) and stayed_confined(log, type_line, "filter", FILTERED_HOSTILE)


def in_shell(log, type_line, disk):
    """Run `disk`/script, which uses the programs in `disk`/bin, on Linux and on Toren. Returns whether they agreed."""
    if not ran_lines(log, type_line, STARTED):
        return False
    if not told_of_memory(log, type_line):
        return False
    folder = Path(tempfile.mkdtemp())
    shutil.copytree(disk, folder, dirs_exist_ok=True)
    folder.chmod(0o777)
    # A user and a group with the same number, as on Toren.
    user = dict(user=USER, group=USER, extra_groups=[]) if os.geteuid() == 0 else {}
    native = subprocess.run(
        [BUSYBOX, "sh", "script"], env={}, cwd=folder, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
        timeout=60, check=False, **user)
    # Whether Linux also wrote a core file depends on how the machine is set up.
    expected = native.stdout.replace(b" (core dumped)", b"")
    line = "linux /linux/usr/bin/busybox sh script"
    start = len(text(log))
    type_line(line)
    output = wait_for(log, start, 120)
    if output == line.encode() + b"\n" + expected and native.returncode == 0:
        print(f"{line}: {len(expected)} bytes, the same as on Linux")
        return True
    ours, theirs = (data.decode(errors="replace").splitlines() for data in (output, expected))
    print(f"{line}: differs", *difflib.unified_diff(theirs, ours[1:], "Linux", "Toren", lineterm=""), sep="\n")
    return False


def as_text(output):
    """What a terminal shows. Wine moves the cursor to the right instead of writing spaces."""
    output = re.sub(rb"\x1b\[(\d*)C", lambda m: b" " * int(m[1] or 1), output)
    return re.sub(rb"\x1b\[[?\d;]*[A-Za-z]|\r", b"", output).decode(errors="replace").splitlines()


def in_wine(log, type_line, disk):
    """Start the Windows program, and then Wine's command prompt with its background programs, on Linux and on Toren.
    Returns whether they agreed."""
    alone = the_same_in_wine(log, type_line, disk, "w", "alone", "status 3")
    return the_same_in_wine(log, type_line, disk, "full", "services", '"Name"="kept"') and alone


def the_same_in_wine(log, type_line, disk, prefix, script, last):
    """Run `script` on Linux and on Toren, with Wine's drive in `prefix`. It ends with the line `last`."""
    folder = Path(tempfile.mkdtemp())
    shutil.copytree(disk / prefix, folder / prefix, symlinks=True)
    native, status = on_terminal([BUSYBOX, "sh", disk.resolve() / script], env={}, cwd=folder)
    theirs = as_text(native)
    line = f"linux /linux/usr/bin/busybox sh {script}"
    start = len(text(log))
    type_line(line)
    began = time.monotonic()
    ours = as_text(wait_for(log, start, 300))[1:]
    if ours == theirs and status == 0 and theirs[-1] == last:
        print(f"{line}: {len(theirs)} lines, the same as on Linux, after {time.monotonic() - began:.0f} s")
        return True
    print(f"{line}: differs", *difflib.unified_diff(theirs, ours, "Linux", "Toren", lineterm=""), sep="\n")
    return False


def with_libraries(log, type_line, disk, folder):
    """A program that is linked dynamically, with the loader and the libraries where the loader looks for them. It
    makes code while it runs, and then `execve` starts it again. Returns whether it did the same as on Linux."""
    shutil.copy(disk / "loading", folder / "loading")
    for made in ["/linux", "/linux/lib", "/linux/lib64"]:
        start = len(text(log))
        type_line(f"mkdir {made}")
        wait_for(log, start, 30)
    for file in sorted(path.name for path in disk.iterdir()):
        place = "" if file == "loading" else "lib64/" if file.startswith("ld-") else "lib/"
        start = len(text(log))
        type_line(f"foreign copy 2 /{file} /linux/{place}{file}")
        print(wait_for(log, start, 60).decode(errors="replace"))
    native = subprocess.run(["./loading", "./loading"], cwd=folder, stdout=subprocess.PIPE, timeout=30, check=False)
    line = "linux /linux/loading ./loading"
    start = len(text(log))
    type_line(line)
    output = wait_for(log, start, 120)
    expected = native.stdout + f"The program ended: Exited({native.returncode})\n".encode()
    if output == line.encode() + b"\n" + expected:
        print(f"{line}: {len(native.stdout)} bytes and status {native.returncode}, the same as on Linux")
        return True
    print(f"{line}: differs\n--- Linux\n{expected.decode(errors='replace')}\n--- Toren\n{output.decode(errors='replace')}")
    return False


def typed_to(log, type_line, send, on_linux):
    """The programs that read what is typed. Returns how many did something else than on Linux."""
    failed = 0
    corrected = [re.sub(".<", "", line) for line in TYPED]
    native = on_linux("linux-lines", [], "".join(line + "\n" for line in corrected).encode())
    answers = native.stdout.decode().splitlines()
    start = len(text(log))
    type_line("linux linux-lines")
    for line, before in zip(TYPED, answers, strict=True):
        wait_for(log, start, 30, before.encode() + b"\n")
        type_line(line)
    output = wait_for(log, start, 30)
    # The screen shows the typed lines between the answers.
    shown = ["linux linux-lines"] + [part for pair in zip(answers, corrected) for part in pair]
    expected = "\n".join([*shown, f"The program ended: Exited({native.returncode})\n"])
    output = re.sub(rb".\x08( \x08)?", b"", output).decode(errors="replace")
    if output == expected:
        print(f"linux-lines: {len(TYPED)} typed lines and status {native.returncode}, the same as on Linux")
    else:
        failed += 1
        print(f"linux-lines: differs\n--- Expected\n{expected}\n--- Toren\n{output}")

    native = on_linux("linux-lines", [], "\n".join(ENDED).encode())
    greeting, first, last = native.stdout.decode().splitlines()
    start = len(text(log))
    type_line("linux linux-lines")
    wait_for(log, start, 30, greeting.encode() + b"\n")
    type_line(ENDED[0])
    wait_for(log, start, 30, first.encode() + b"\n")
    for key in [*ENDED[1], "ctrl-d", "ctrl-d"]:
        send(f"sendkey {key} 40")
    output = wait_for(log, start, 30).decode(errors="replace")
    expected = "\n".join(["linux linux-lines", greeting, ENDED[0], first, ENDED[1], last, ""])
    if output == expected and native.returncode == 0:
        print("linux-lines: Ctrl+D ends the input as on Linux")
    else:
        failed += 1
        print(f"linux-lines, Ctrl+D: differs\n--- Expected\n{expected}\n--- Toren\n{output}")

    # On a terminal: each key after the answer to the one before.
    single = [(b"keys:" if i == 0 else b"]", typed) for i, (_, typed) in enumerate(SINGLE)]
    answers = [(b"name? ", WORDS[0].encode() + b"\n"), (b"word? ", WORDS[1].encode() + b"\n"), *single]
    native = on_linux("linux-terminal", [], answers=answers)
    start = len(text(log))
    type_line("linux linux-terminal")
    for (prompt, _), keys in zip(answers, [*([*word, "ret"] for word in WORDS), *([k] for k, _ in SINGLE)]):
        wait_for(log, start, 30, prompt)
        start = text(log).index(prompt, start) + len(prompt)
        for key in keys:
            send(f"sendkey {key} 40")
    wait_for(log, start, 30)
    shown = text(log)
    begin = shown.rindex(b"linux linux-terminal\n") + len(b"linux linux-terminal\n")
    output = shown[begin : shown.index(PROMPT, begin)].decode(errors="replace")
    # Backspace only moves the cursor there; Toren's console has a sequence for that.
    expected = native.stdout.decode().replace("\x08", "\x1b[0D")
    if output == expected and native.returncode == 0:
        print("linux-terminal: the same as on a Linux terminal")
    else:
        failed += 1
        print(f"linux-terminal: differs\n--- Linux\n{expected}\n--- Toren\n{output}")
    return failed


def main():
    monitor, log, programs, disk = sys.argv[1], *map(Path, sys.argv[2:5])
    wait_for(log, 0, 120)
    # The drivers write to the log for a moment after the first prompt.
    size = -1
    while size != len(text(log)):
        size = len(text(log))
        time.sleep(2)
    failed = 0
    # As on Toren, whatever it is for who runs the tests.
    os.umask(0o022)
    # Where the programs run on the host. Toren gives them a folder too.
    folder = Path(tempfile.mkdtemp())
    folder.chmod(0o777)
    with socket.socket(socket.AF_UNIX) as connection:
        connection.settimeout(3)
        connection.connect(monitor)

        def send(command):
            connection.sendall(command.encode() + b"\n")
            time.sleep(0.12)

        try:
            def type_line(line):
                for key in line:
                    send(f"sendkey {KEYS.get(key, key)} 40")
                send("sendkey ret 40")

            def on_linux(name, arguments, typed=b"", answers=()):
                options = dict(
                    executable=(programs / name.replace("/", "linux-")).resolve(), env={}, cwd=folder,
                    # Programs on Toren are never root.
                    user=USER if os.geteuid() == 0 else None)
                command = [name, *arguments]
                if answers:
                    return subprocess.CompletedProcess(command, *reversed(on_terminal(command, answers, **options)))
                if typed:
                    return subprocess.run(
                        command, input=typed, stdout=subprocess.PIPE, timeout=30, check=False, **options)
                return subprocess.CompletedProcess(command, *reversed(on_terminal(command, **options)))

            if sys.argv[5:] == ["libraries"]:
                return 0 if with_libraries(log, type_line, disk, folder) else 1
            if sys.argv[5:] == ["typing"]:
                return 1 if typed_to(log, type_line, send, on_linux) else 0
            if sys.argv[5:] == ["shell"]:
                return 0 if in_shell(log, type_line, disk) else 1
            if sys.argv[5:] == ["confine"]:
                return 0 if confined(log, type_line) else 1
            if sys.argv[5:] == ["filter"]:
                return 0 if filtered(log, type_line) else 1
            if sys.argv[5:] == ["wine"]:
                return 0 if in_wine(log, type_line, disk) else 1
            start = len(text(log))
            type_line("foreign copy 2 /hello /hello")
            print(wait_for(log, start, 60).decode(errors="replace"))
            for name, arguments, seconds, note in RUNS:
                native = on_linux(name, arguments)
                line = " ".join(["linux", name, *arguments])
                start = len(text(log))
                type_line(line)
                output = wait_for(log, start, seconds)
                signal = -native.returncode
                expected = native.stdout + note.format(signal, 128 + signal).encode()
                output = re.sub(rb"^Process \d+ ", b"Process N ", output, flags=re.M)
                if native.returncode > 0:
                    expected += f"The program ended: Exited({native.returncode})\n".encode()
                if output == line.encode() + b"\n" + expected:
                    print(f"{line}: {len(native.stdout)} bytes and status {native.returncode}, the same as on Linux")
                else:
                    failed += 1
                    print(f"{line}: differs\n--- Linux\n{expected.decode(errors='replace')}\n--- Toren\n{output.decode(errors='replace')}")

            line, expected = SHELL
            start = len(text(log))
            type_line(line)
            output = wait_for(log, start, 30)
            if output == line.encode() + b"\n" + expected:
                print(f"{line}: what the program saved")
            else:
                failed += 1
                print(f"{line}: differs\n--- Toren\n{output.decode(errors='replace')}")
        finally:
            send("quit")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
