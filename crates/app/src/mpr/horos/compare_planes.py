"""Compares planes of Horos with ours. Needs pydicom and numpy.

    compare_planes.py planes HOROS_FOLDER > planes.json
    VIEWER_CORPUS=CORPUS VIEWER_MPR_CASES=$PWD/planes.json VIEWER_MPR_EXPORT=$PWD/ours \
        cargo test -p viewer-app --bin viewer-app horos_planes -- --nocapture
    compare_planes.py compare HOROS_FOLDER ours

HOROS_FOLDER holds what the MPR window of Horos exported as DICOM (full depth, one image per
case), named like the cases in cases.json, for example `tilted-gantry.dcm`. The first
command takes the geometry from these files, so both programs show exactly the same plane
and nothing has to be set to the same angle by hand. Slab thickness and mode come from
cases.json.
"""

import json
import pathlib
import sys

import numpy
import pydicom

HERE = pathlib.Path(__file__).parent


def cases():
    return {c["name"]: c for c in json.loads((HERE / "cases.json").read_text())}


def planes(folder):
    found = []
    for name, case in cases().items():
        path = folder / f"{name}.dcm"
        if not path.exists():
            print(f"{name}: no file", file=sys.stderr)
            continue
        d = pydicom.dcmread(path, stop_before_pixels=True)
        directions = [float(v) for v in d.ImageOrientationPatient]
        found.append(
            {
                "name": name,
                "series": case["series"],
                "plane": {
                    "origin": [float(v) for v in d.ImagePositionPatient],
                    "row_dir": directions[:3],
                    "col_dir": directions[3:],
                    "row_spacing": float(d.PixelSpacing[0]),
                    "col_spacing": float(d.PixelSpacing[1]),
                },
                "size": [int(d.Columns), int(d.Rows)],
                "slab_mm": case["slab_mm"],
                "mode": case["mode"],
            }
        )
    print(json.dumps(found, indent=2))


def compare(horos, ours):
    for name in cases():
        if not (horos / f"{name}.dcm").exists():
            print(f"{name}: OPEN, no file from Horos")
            continue
        d = pydicom.dcmread(horos / f"{name}.dcm")
        theirs = d.pixel_array.astype(float)
        theirs = theirs * float(d.get("RescaleSlope", 1)) + float(d.get("RescaleIntercept", 0))
        info = json.loads((ours / f"{name}.json").read_text())
        width, height = info["size"]
        mine = numpy.fromfile(ours / f"{name}.f32", "<f4").reshape(height, width)
        assert theirs.shape == mine.shape, f"{name}: {theirs.shape} and {mine.shape}"
        # Outside the volume we write NaN, and Horos writes a value of its own. One pixel
        # along that edge depends on rounding.
        inside = numpy.isfinite(mine)
        for axis in (0, 1):
            for step in (-1, 1):
                inside &= numpy.roll(numpy.isfinite(mine), step, axis)
        a, b = mine[inside], theirs[inside]
        difference = numpy.abs(a - b)
        spread = numpy.percentile(a, 99) - numpy.percentile(a, 1)
        print(
            f"{name}: {inside.sum()} pixels, range {spread:.1f} {info['unit']}, difference "
            f"mean {difference.mean():.3f}, 99 % {numpy.percentile(difference, 99):.3f}, "
            f"largest {difference.max():.3f}, correlation {numpy.corrcoef(a, b)[0, 1]:.6f}"
        )


if __name__ == "__main__":
    folders = [pathlib.Path(a) for a in sys.argv[2:]]
    if sys.argv[1:2] == ["planes"] and len(folders) == 1:
        planes(*folders)
    elif sys.argv[1:2] == ["compare"] and len(folders) == 2:
        compare(*folders)
    else:
        sys.exit(__doc__)
