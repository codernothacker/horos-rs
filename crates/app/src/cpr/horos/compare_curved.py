"""Compares a curved reformation of Horos with ours. Needs pydicom and numpy.

    compare_curved.py case SESSION SERIES > case.json
    VIEWER_CORPUS=CORPUS VIEWER_CPR_CASE=$PWD/case.json VIEWER_CPR_EXPORT=$PWD/ours \
        cargo test -p viewer-app --bin viewer-app horos_path -- --nocapture
    compare_curved.py compare SESSION ours

SESSION holds `notes/F_curved.json` and `curved/` with `path.curvedPath`, `straightened.dcm` and
`stretched.dcm`, as saved from the curved MPR window of Horos. SERIES is the folder of the
series below `data` of the corpus. Nothing of this belongs into the repository.

The straightened file of Horos has no pixel spacing. Its width is the length of the path.
"""

import json
import pathlib
import plistlib
import sys

import numpy
import pydicom


def notes(session):
    return json.loads((session / "notes/F_curved.json").read_text())


def segments(session):
    """Pieces of the curve of Horos: start, two control points, end."""
    objects = None

    def read(x):
        x = objects[x.data] if isinstance(x, plistlib.UID) else x
        if isinstance(x, dict):
            if "NS.keys" in x:
                return {read(k): read(v) for k, v in zip(x["NS.keys"], x["NS.objects"])}
            if "NS.objects" in x:
                return [read(v) for v in x["NS.objects"]]
            return {k: read(v) for k, v in x.items() if k != "$class"}
        return x

    archive = plistlib.loads((session / "curved/path.curvedPath").read_bytes())
    objects = archive["$objects"]
    path = read(archive["$top"]["root"])["bezierPath"]
    parts, last = [], None
    for s in path["bezierPathDictionaryRepresentation"]["segments"]:
        at = {k: numpy.array([v[a] for a in "xyz"]) for k, v in s.items() if k != "segmentType"}
        if s["segmentType"] == "curveTo":
            parts.append((last, at["control1"], at["control2"], at["endpoint"]))
        last = at["endpoint"]
    return parts


def curve(session, steps=20000):
    """Places close together on the curve of Horos and their distance from its start."""
    t = numpy.linspace(0, 1, steps)[:, None]
    places = [
        (1 - t) ** 3 * a + 3 * (1 - t) ** 2 * t * b + 3 * (1 - t) * t**2 * c + t**3 * d
        for a, b, c, d in segments(session)
    ]
    places = numpy.concatenate(places)
    steps = numpy.linalg.norm(numpy.diff(places, axis=0), axis=1)
    return places, numpy.concatenate([[0], numpy.cumsum(steps)])


def picture(path):
    d = pydicom.dcmread(path)
    return d.pixel_array * float(d.RescaleSlope) + float(d.RescaleIntercept)


def case(session, series):
    n = notes(session)
    places, along = curve(session)
    at = (numpy.arange(512) + 0.5) / 512 * along[-1]
    theirs = numpy.stack([numpy.interp(at, along, places[:, i]) for i in range(3)], 1)
    print(
        json.dumps(
            {
                "series": series,
                "points": n["nodes_mm_from_horos"],
                "reference": n["initial_normal"],
                "turn_degrees": n["cpr_angle_degrees"],
                "pixel_mm": n["length_mm_from_horos_bezier_path"] / 512,
                "width_mm": 100.0,
                "slab_mm": n["slab_mm"],
                "theirs": theirs.tolist(),
            },
            indent=1,
        )
    )


def said(name, ours, theirs):
    good = numpy.isfinite(ours) & numpy.isfinite(theirs)
    d = (ours - theirs)[good]
    span = theirs[good].max() - theirs[good].min()
    correlation = numpy.corrcoef(ours[good], theirs[good])[0, 1]
    print(
        f"{name}: {good.sum()} values, r {correlation:.5f}, mean {d.mean():+.1f}, median |d| "
        f"{numpy.median(abs(d)):.1f}, largest |d| {abs(d).max():.1f}, span {span:.0f}"
    )


def compare(session, ours):
    info = json.loads((ours / "curved.json").read_text())
    length = notes(session)["length_mm_from_horos_bezier_path"]
    places, along = curve(session)
    print(f"length: Horos {length:.4f}, its curve {along[-1]:.4f}, ours {info['length_mm']:.4f}")
    arcs = numpy.array([a for a, _, _ in info["along"]])
    points = numpy.array([p for _, p, _ in info["along"]])
    values = numpy.array([numpy.nan if v is None else v for _, _, v in info["along"]])
    theirs = numpy.stack(
        [numpy.interp(arcs * along[-1] / arcs[-1], along, places[:, i]) for i in range(3)], 1
    )
    away = numpy.linalg.norm(theirs - points, axis=1)
    print(f"at the same share of the length: mean {away.mean():.3f}, largest {away.max():.3f} mm")
    beside = [numpy.linalg.norm(places[::20] - p, axis=1).min() for p in points]
    print(f"beside the curve of Horos: mean {numpy.mean(beside):.3f}, largest {max(beside):.3f} mm")

    straight = picture(session / "curved/straightened.dcm")
    rows, columns = straight.shape
    middle = (straight[rows // 2 - 1] + straight[rows // 2]) / 2
    at = (numpy.arange(columns) + 0.5) / columns * arcs[-1]
    said("values on the path", numpy.interp(at, arcs, values), middle)
    same = numpy.array([numpy.nan if v is None else v for v in info["theirs"]])
    said("our values on the curve of Horos", same, middle)

    # Is one shifted along the path?
    def error(by):
        d = numpy.interp(at + by, arcs, values) - middle
        return numpy.sqrt(numpy.mean(d[20:-20] ** 2))

    by = numpy.arange(-60, 61) / 10
    errors = [error(b) for b in by]
    best = int(numpy.argmin(errors))
    print(f"best when shifted by {by[best]:+.1f} mm along the path, error {errors[best]:.1f}, "
          f"without a shift {error(0):.1f}")

    # Down the picture is along the path in ours, and to the right in theirs.
    view = next(v for v in info["views"] if v["name"] == "straightened")
    width, height = view["size"]
    image = numpy.fromfile(ours / "straightened.f32", "<f4").reshape(height, width).T
    pixel = view["pixel_mm"]
    across = min(width, rows) // 2 - 2
    mm = numpy.arange(-across, across + 1) * pixel
    column = numpy.clip(numpy.round(at / pixel), 0, height - 1).astype(int)

    def part(picture, center):
        r = numpy.clip(numpy.round(center + mm / pixel), 0, picture.shape[0] - 1).astype(int)
        return picture[r]

    here = part(image, (width - 1) / 2)[:, column]
    there = part(straight, (rows - 1) / 2)
    said("straightened", here, there)
    said("straightened, turned over", here[::-1], there)


if __name__ == "__main__":
    folder = pathlib.Path(sys.argv[2])
    if sys.argv[1] == "case":
        case(folder, sys.argv[3])
    else:
        compare(folder, pathlib.Path(sys.argv[3]))
