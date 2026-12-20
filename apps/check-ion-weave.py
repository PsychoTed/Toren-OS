"""Check the real window. Manifest and compositor tests cover menu registration."""
import re
import sys

from toren_qemu import Toren


def named(nodes, prefix):
    return next((n.name for n in nodes if n.name.startswith(prefix)), None)


def check(iso, scale):
    with Toren(iso, scale=scale) as toren:
        first = toren.start("ion-weave")
        ball = named(first, "Ball ")
        assert ball and named(first, "Paddle") and named(first, "Score ")
        samples = []

        def moving(nodes):
            pos = named(nodes, "Ball ")
            timing = named(nodes, "Ticks ")
            if not timing or not pos or pos == ball:
                return False
            count, ms = map(int, re.findall(r"\d+", timing))
            if ms < 500:
                return False
            samples.append((count, ms))
            return True

        toren.key("spc")
        toren.wait(moving)
        count, ms = samples[-1]
        print(f"{scale}%: {count} ticks in {ms} ms ({1000 * count / ms:.1f} Hz)")
        paused = []

        def frozen(nodes):
            pos = named(nodes, "Ball ")
            if pos and named(nodes, "Paused"):
                paused.append(pos)
                return True
            return False

        toren.key("p")
        toren.wait(frozen)
        # Changing a setting produces a second distinct trace without unpausing.
        toren.key("s")
        toren.wait(lambda nodes: named(nodes, "S  Half speed") and frozen(nodes))
        assert paused[0] == paused[-1], paused


if __name__ == "__main__":
    for percent in (100, 125, 150):
        check(sys.argv[1], percent)
