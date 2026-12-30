"""Checks the output of the test case test=json (tests/run.sh).

Extracts the text between the lines "TEST: json-begin <command>" and
"TEST: json-end <command>" in the serial log and requires it to be exactly
one valid JSON object. A self-test may write lines of its own ("TEST: ...")
in the middle, such as why it is slow; those are shown and are not part of the
answer (DOS-312). Prints one error per command and exits with 1 if
anything is wrong.
"""

import json
import re
import sys

ANSI = re.compile(r"\x1b\[[0-9;]*[A-Za-z]")
# As `test::line` in the kernel writes it.
NOTE = re.compile(r"\n(TEST: [^\n]*)\n")


def main(path):
    text = open(path, encoding="utf-8", errors="replace").read()
    text = ANSI.sub("", text).replace("\r", "")
    blocks = re.findall(r"^TEST: json-begin ([^\n]+)\n(.*?)^TEST: json-end \1$", text, re.S | re.M)
    if not blocks:
        print("      no JSON blocks in the log")
        return 1
    for cmd, body in blocks:
        for note in NOTE.findall(body):
            print(f"      {cmd} --json: beside the answer: {note[:200]}")
    blocks = [(cmd, NOTE.sub("", body)) for cmd, body in blocks]
    bad = 0
    for cmd, body in blocks:
        try:
            value = json.loads(body)
            if not isinstance(value, dict):
                raise ValueError("not an object")
        except ValueError as e:
            bad += 1
            print(f"      {cmd} --json: invalid JSON: {e}")
            print("        " + body.strip()[:200])
            # Often a line that something printed in the middle: a self-test
            # that failed says there which check it was.
            pos = getattr(e, "pos", 0)
            if pos > 200:
                print("        at the fault: " + repr(body[max(0, pos - 60):pos + 200]))
    # The event log must contain boot completion with its stable ID. Checked
    # in the first `log` (run before `selftest`): the log keeps only the
    # latest events, and the self-tests produce more than it holds.
    logs = [body for cmd, body in blocks if cmd == "log"]
    try:
        events = json.loads(logs[0])["events"] if logs else []
    except (ValueError, KeyError):
        events = []  # already counted as invalid JSON above
    if not any(e.get("id") == 1 and e.get("event") == "BOOT_COMPLETE" for e in events):
        bad += 1
        print("      log --json (first, before selftest): BOOT_COMPLETE missing")
    # `run hello` starts a program in user mode and returns its result:
    # exit code 0 and exactly the line the program writes.
    for cmd, body in blocks:
        if cmd == "run hello":
            try:
                r = json.loads(body)
                want = {"ok": True, "program": "hello", "status": "exited", "code": 0,
                        "output": "Hello from user mode (ring 3).\n"}
                wrong = {k: r.get(k) for k, v in want.items() if r.get(k) != v}
                if wrong or not isinstance(r.get("pid"), int):
                    bad += 1
                    print(f"      run hello --json: unexpected {wrong or r}")
            except ValueError:
                pass
    print(f"      {len(blocks) - bad}/{len(blocks)} commands gave valid JSON")
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1]))
