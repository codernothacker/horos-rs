"""Median time between two frames in each step of a flow: before and after, in ms.

Only the machine is the same for both, so the runs of each are put together.
"""

import re
import statistics
import sys
from pathlib import Path


def times(folder, which):
    steps = {}
    for file in sorted(Path(folder).glob(f"{which}-*-output.txt")):
        step = None
        for line in file.read_text(encoding="utf-8").splitlines():
            if re.match(r"\d\d-", line):
                step = line.split("-", 1)[1].strip()
            elif step and (found := re.match(r"\s+gaps: .*median ([\d.]+) ms", line)):
                steps.setdefault(step, []).append(float(found[1]))
            elif step and (found := re.match(r"\s+input to picture: ([\d.]+) ms", line)):
                steps.setdefault(step + " (input)", []).append(float(found[1]))
    return steps


before, after = (times(sys.argv[1], which) for which in ("before", "after"))
both = [step for step in before if step in after]
if not both:
    sys.exit("no step is in both")
print(f"{'step':48} before  after  change")
for step in both:
    old, new = statistics.median(before[step]), statistics.median(after[step])
    print(f"{step:48} {old:6.1f} {new:6.1f} {100 * (new / old - 1):+6.0f} %  {before[step]} {after[step]}")
