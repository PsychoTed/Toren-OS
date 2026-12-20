"""Launch through the Apps menu and check motion and pause in a real window."""
import os
import re
import sys
import tempfile

from toren_qemu import Toren


def named(nodes, prefix):
    return next((n.name for n in nodes if n.name.startswith(prefix)), None)


def scores(nodes):
    status = named(nodes, "Score ") or ""
    match = re.fullmatch(r"Score (\d+).*Best (\d+)", status)
    return tuple(map(int, match.groups())) if match else None


def check(iso, scale, disk, previous):
    with Toren(iso, scale=scale, disk=disk) as toren:
        assert toren.pool == ("created" if previous is None else "mounted")
        first = toren.launch("ion-weave")
        ball = named(first, "Ball ")
        assert ball and named(first, "Paddle") and named(first, "Score ")
        # The window can appear before the private data capability arrives.
        if previous is None:
            assert scores(first) == (0, 0)
        elif scores(first) != (0, previous):
            toren.wait(lambda nodes: scores(nodes) == (0, previous))
        print(f"{scale}%: pool {toren.pool}, initial best {previous or 0}")
        samples = []

        def moving(nodes):
            pos = named(nodes, "Ball ")
            timing = named(nodes, "Ticks ")
            if not timing or not pos or pos == ball:
                return False
            count, ms = map(int, re.findall(r"\d+", timing))
            if ms < 500:
                return False
            if not samples:
                samples.append((count, ms))
            # Earn an actual record on the blank disk before the first reboot.
            values = scores(nodes)
            return previous is not None or (values and values[0] > 0)

        toren.key("spc")
        toren.wait(moving)
        count, ms = samples[-1]
        print(f"{scale}%: {count} ticks in {ms} ms ({1000 * count / ms:.1f} Hz)")
        paused = []

        def frozen(nodes):
            pos = named(nodes, "Ball ")
            if pos and named(nodes, "Paused"):
                paused.append((pos, scores(nodes)))
                return True
            return False

        toren.key("p")
        toren.wait(frozen)
        # Changing a setting produces a second distinct trace without unpausing.
        toren.key("s")
        toren.wait(lambda nodes: named(nodes, "S  Half speed") and frozen(nodes))
        assert paused[0] == paused[-1], paused
        score, best = paused[-1][1]
        assert best == max(previous or 0, score) and best > 0
        print(f"{scale}%: paused at {score}, best {best}")
        return best


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as folder:
        image = os.path.join(folder, "data.raw")
        record = None
        for percent in (100, 125, 150):
            record = check(sys.argv[1], percent, image, record)
