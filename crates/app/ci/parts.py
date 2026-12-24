"""The tests of the app in parts that take about as long as each other, for machines side by side.

    parts.py run 1            runs a part of all tests
    parts.py run targets-1    runs a part of those that draw to targets of the reslicer
    parts.py check            proves that the parts together are the whole, each test once

The last part is made by leaving out what the others have, so a new test is always in one.
"""

import subprocess
import sys
from collections import Counter

# What names of tests have in them, and what they must not have: the whole, and its parts.
TARGETS = ["volume3d::", "mpr::", "cpr::", "fusion"]
WHOLE = {
    "": (
        ([], []),
        [
            (["volume3d::tests::a_"], []),
            (["volume3d::", "mpr::", "cpr::"], ["volume3d::tests::a_"]),
            ([], ["volume3d::", "mpr::", "cpr::"]),
        ],
    ),
    "targets-": (
        (TARGETS, []),
        [
            (["volume3d::tests::a_"], []),
            (TARGETS, ["volume3d::tests::a_"]),
        ],
    ),
}
PARTS = {f"{name}{i}": part for name, (_, parts) in WHOLE.items() for i, part in enumerate(parts, 1)}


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


def check(whole, parts):
    whole = listed(whole)
    parts = [listed(part) for part in parts]
    counts = [p.total() for p in parts]
    print(f"{whole.total()} tests: {' + '.join(map(str, counts))} = {sum(counts)}")
    together = sum(parts, Counter())
    for name in (whole - together) + (together - whole):
        print(f"not in exactly one part: {name}")
    return together == whole and all(counts)


if __name__ == "__main__":
    match sys.argv[1:]:
        case ["check"]:
            sys.exit(0 if all([check(*of) for of in WHOLE.values()]) else 1)
        case ["run", part] if part in PARTS:
            sys.exit(cargo(PARTS[part]).returncode)
        case _:
            sys.exit(__doc__)
