"""Kontrollerar utdata från testfallet test=json (tests/run.sh).

Plockar ut texten mellan raderna "TEST: json-begin <kommando>" och
"TEST: json-end <kommando>" i seriella loggen och kräver att den är exakt
ett giltigt JSON-objekt. Skriver ett fel per kommando och avslutar med 1 om
något är fel.
"""

import json
import re
import sys

ANSI = re.compile(r"\x1b\[[0-9;]*[A-Za-z]")


def main(path):
    text = open(path, encoding="utf-8", errors="replace").read()
    text = ANSI.sub("", text).replace("\r", "")
    blocks = re.findall(r"^TEST: json-begin (\S+)\n(.*?)^TEST: json-end \1$", text, re.S | re.M)
    if not blocks:
        print("      inga JSON-block i loggen")
        return 1
    bad = 0
    for cmd, body in blocks:
        try:
            value = json.loads(body)
            if not isinstance(value, dict):
                raise ValueError("inte ett objekt")
        except ValueError as e:
            bad += 1
            print(f"      {cmd} --json: ogiltig JSON: {e}")
            print("        " + body.strip()[:200])
    # Händelseloggen ska ha uppstarten med stabilt ID.
    for cmd, body in blocks:
        if cmd == "log":
            try:
                events = json.loads(body)["events"]
                if not any(e["id"] == 1 and e["event"] == "BOOT_COMPLETE" for e in events):
                    bad += 1
                    print("      log --json: BOOT_COMPLETE saknas")
            except (ValueError, KeyError) as e:
                pass
    print(f"      {len(blocks) - bad}/{len(blocks)} kommandon gav giltig JSON")
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1]))
