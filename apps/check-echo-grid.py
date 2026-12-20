"""Exercise Echo Grid in Toren through the manifest-driven apps CI job."""
import sys

from toren_qemu import Toren


def fresh_board(nodes):
    cells = [n.name for n in nodes if n.role == "Cell"]
    expected = {f"Row {row}, column {col}, covered"
                for row in range(1, 10) for col in range(1, 10)}
    return (len(cells) == 81 and set(cells) == expected
            and any(n.name == "Charges remaining 10" for n in nodes))


def check(iso, scale):
    with Toren(iso, scale=scale) as toren:
        nodes = toren.start("echo-grid")
        if not fresh_board(nodes):
            raise AssertionError("Expected the covered 9 by 9 board with ten charges")

        target = next(n for n in nodes if n.name == "Row 1, column 2, covered")
        toren.click(target, "right")
        toren.wait(lambda ns: any(n.name == "Row 1, column 2, marked"
                                  and "focused" in n.flags for n in ns)
                   and any(n.name == "Charges remaining 9" for n in ns))

        toren.key("right")
        toren.wait(lambda ns: any(n.name == "Row 1, column 3, covered"
                                  and {"focused", "selected"} <= n.flags for n in ns))
        toren.key("ret")
        # A probe can reveal different neighbours on each board.
        toren.wait(lambda ns: any(n.role == "Cell"
                                  and n.name.startswith("Row 1, column 3, ")
                                  and not n.name.endswith(("covered", "marked"))
                                  and "disabled" in n.flags for n in ns)
                   and any(n.name == "Row 1, column 2, marked" for n in ns))

        toren.key("r")
        toren.wait(fresh_board)
        print(f"Echo Grid at {scale}%: mark, focus, probe and restart passed")


if __name__ == "__main__":
    for display_scale in (100, 125):
        check(sys.argv[1], display_scale)
