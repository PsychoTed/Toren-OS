# SPDX-License-Identifier: MIT OR Apache-2.0
"""For the checks whose app asks a server on the internet: the script runs itself in a network of its own (`unshare`), where
nothing outside can be reached, and where it has the server's address."""
import fcntl
import os
import shutil
import socket
import struct
import subprocess
import sys

# Nobody's, and it counts as the internet.
SERVER = "192.0.2.7"
INSIDE = "--inside"


def give_address():
    """`ip link set lo up` and `ip address add SERVER dev lo`, with no need for the program."""
    set_flags, set_address, up = 0x8914, 0x8916, 1
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as control:
        fcntl.ioctl(control, set_flags, struct.pack("16sh22x", b"lo", up))
        address = struct.pack("16sHH4s16x", b"lo:1", socket.AF_INET, 0, socket.inet_aton(SERVER))
        fcntl.ioctl(control, set_address, address)


def in_own_network(check):
    """Runs `check` with the arguments of the script. Returns an exit code."""
    if sys.argv[1:2] == [INSIDE]:
        give_address()
        return check(*sys.argv[2:])
    # An ordinary user may make one with a user namespace, unless the system forbids it, as Ubuntu 24.04 does.
    alone = ["unshare", "--map-root-user", "--net"]
    if subprocess.run([*alone, "true"], stderr=subprocess.DEVNULL).returncode:
        keep = [f"{name}={os.environ[name]}" for name in ("PATH", "TMPDIR") if name in os.environ]
        alone = ["sudo", "-n", "env", *keep, shutil.which("unshare"), "--net"]
    return subprocess.run([*alone, sys.executable, sys.argv[0], INSIDE, *sys.argv[1:]]).returncode
