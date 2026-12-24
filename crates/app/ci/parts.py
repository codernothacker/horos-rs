"""The tests of the app in parts that take about as long as each other, for machines side by side.

    parts.py run 1      runs a part
    parts.py check      proves that the parts together are all tests, each once

The last part is made by leaving out what the others have, so a new test is always in one.
"""

import subprocess
import sys
from collections import Counter

# What names of tests have in them, and what they must not have.
PARTS = [
    (["volume3d::tests::a_"], []),
    (["volume3d::", "mpr::", "cpr::"], ["volume3d::tests::a_"]),
    ([], ["volume3d::", "mpr::", "cpr::"]),
]


def cargo(part, *more, **how):
    names, without = part
    command = ["cargo", "test", "-p", "viewer-app", "--no-fail-fast", "--", *names]
    for name in without:
        command += ["--skip", name]
    return subprocess.run([*command, *more], **how)


def listed(part):
    made = cargo(part, "--list", check=True, stdout=subprocess.PIPE, encoding="utf-8")
    lines = made.stdout.splitlines()
    return Counter(line for line in lines if line.endswith(": test"))


def check():
    whole = listed(([], []))
    parts = [listed(part) for part in PARTS]
    counts = [p.total() for p in parts]
    print(f"{whole.total()} tests: {' + '.join(map(str, counts))} = {sum(counts)}")
    together = sum(parts, Counter())
    for name in (whole - together) + (together - whole):
        print(f"not in exactly one part: {name}")
    if together != whole or not all(counts):
        sys.exit(1)


if __name__ == "__main__":
    match sys.argv[1:]:
        case ["check"]:
            check()
        case ["run", number] if number in map(str, range(1, len(PARTS) + 1)):
            sys.exit(cargo(PARTS[int(number) - 1]).returncode)
        case _:
            sys.exit(__doc__)
