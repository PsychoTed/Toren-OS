"""Connect to a monitor of QEMU every few seconds, until QEMU has ended.

    python3 -I tests/wake_qemu.py SOCKET PROCESS

QEMU's main loop fires the machine's timers. Now and then it sleeps past them, and the kernel in the machine waits for a timer
that it did set (DOS-372). A connection to a monitor that the main loop serves wakes it. Nothing is sent, so a kernel that
waits for something else still waits, and its test fails.
"""

import os
import socket
import sys
import time

SECONDS = 5


def main():
    path, process = sys.argv[1], int(sys.argv[2])
    while True:
        time.sleep(SECONDS)
        try:
            os.kill(process, 0)
        except ProcessLookupError:
            return
        try:
            with socket.socket(socket.AF_UNIX) as monitor:
                monitor.connect(path)
        except OSError:
            # QEMU has not made it yet, or has just ended.
            pass


if __name__ == "__main__":
    main()
