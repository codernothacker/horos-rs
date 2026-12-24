#!/usr/bin/env python3
"""Compares the results of `viewer-app --flow-part script` with reference values.

    python3 tools/compare_script.py SCENARIO.json REFERENCE.json FLOW_FOLDER [OTHER.json]

SCENARIO names series, images and positions, REFERENCE holds the values that were computed from
the files. OTHER holds what another program gave, in the form of REFERENCE, and may be partial.
Prints one line for each check; the exit code is 1 when one of them fails or is missing.
"""
import json
import math
import sys
from pathlib import Path

bad = 0
VALUE = 1e-4  # relative: 32 bit floats
LENGTH = 1e-6
LINE = 0.05  # pixels


def say(ok, what, detail=""):
    global bad
    bad += not ok
    print("ok  " if ok else "FAIL", what, detail)


def near(a, b, relative=VALUE, absolute=1e-3):
    if a is None or b is None:
        return a is b
    return math.isclose(a, b, rel_tol=relative, abs_tol=absolute)


def check_image(name, want, got):
    say(got["instance"] == want["instance"], f"{name}: image")
    values = [(p["value"], q["value"]) for p, q in zip(want["points"], got["points"])]
    say(all(near(a, b) for a, b in values), f"{name}: values at points", values)
    shapes = {r["shape"].split(" ")[0]: r for r in got["rois"]}
    length = shapes["Length"]["length"]
    say(near(length, want["length_mm"], LENGTH), f"{name}: length", (want["length_mm"], length))
    for key, shape in (("rect", "Rect"), ("oval", "Oval")):
        w, g = want[key], shapes[shape]
        area = (w["area_mm2"], g["area"])
        # An oval is drawn with the mouse, whose positions are 32 bit floats.
        loose = 1e-4 if key == "oval" else LENGTH
        say(near(*area, loose), f"{name}: {key} area", area)
        for field in ("count", "mean", "sd", "min", "max"):
            pair = (w[field], g["stats"] and g["stats"][field])
            exact = 1e-3 if key == "oval" else VALUE
            say(near(*pair, exact), f"{name}: {key} {field}", pair)


def ends(line):
    return sorted([tuple(line[0]), tuple(line[1])])


def main():
    scenario, reference = (json.loads(Path(p).read_text()) for p in sys.argv[1:3])
    flow = Path(sys.argv[3])

    def read(name):
        file = flow / f"{name}.json"
        if not file.exists():
            say(False, name, "no result")
            return None
        return json.loads(file.read_text())

    for key, want in reference["series"].items():
        got = read("order-" + key.lower())
        if got is None:
            continue
        images = [i for i in got["images"] if i]
        seen = [i["instance"] for i in images]
        numbers = want["order_by_number"]
        if got["split"]:
            say(set(seen) <= set(numbers), f"{key}: part", f"{got['split']}: {len(seen)} images")
        else:
            say(len(seen) == want["count"], f"{key}: images", (want["count"], len(seen)))
            way = "number" if seen == numbers else "number, reversed" if seen == numbers[::-1] else None
            say(way is not None, f"{key}: order", way or "neither by number nor reversed")
        spacing = want["spacing_row_col"]
        if spacing:
            say(all(near(a, b, 1e-6) for i in images for a, b in zip(spacing, i["spacing"] or [None] * 2)),
                f"{key}: spacing", spacing)
        if "suv" in want:
            factor = images[0]["suv_factor"]
            say(near(factor, want["suv"]["suvbw"], 1e-6, 0), f"{key}: SUVbw factor", (want["suv"]["suvbw"], factor))

    for image in scenario["images"]:
        name = image["name"]
        got = read("measure-" + name)
        if got:
            check_image(name, reference["images"][name], got)
        shown = read("image-" + name)
        letters = reference["series"][image["series"]].get("letters")
        if shown and letters:
            want = [letters[s] for s in ("left", "right", "top", "bottom")]
            got = shown["tiles"][0]["letters"]
            # Programs differ in when they add the letter of a small tilt.
            say([g[:1] for g in got] == [w[:1] for w in want], f"{name}: letters", (want, got))

    for name, want in reference["lines"].items():
        got = read("lines-" + name)
        if not got:
            continue
        lines = [l for l in got["tiles"][1]["lines"] if l["current"]] or got["tiles"][1]["lines"]
        if len(lines) != 1:
            say(False, f"line {name}", f"{len(lines)} lines")
            continue
        drawn = ends([lines[0]["from"], lines[0]["to"]])
        def off(kind):
            return max(math.dist(a, b) for a, b in zip(ends(want[kind]), drawn))
        best = min(("ends_px", "ends_if_only_cut_by_this_image"), key=off)
        # The slope and place count; programs differ in how far they draw the line.
        say(off(best) <= LINE, f"line {name}", f"{off(best):.3f} px from {best}")

    for step in scenario["pair"]["go"]:
        got = read(f"pair-go-{step['number']}")
        if got:
            want = reference["series"][scenario["pair"]["second"]]["order_by_number"][step["expect"] - 1]
            seen = got["beside"][0]["instance"]
            numbers = reference["series"][scenario["pair"]["second"]]["order_by_number"]
            say(seen == want, f"pair at {step['number']}", (step["expect"], numbers.index(seen) + 1))

    for name, points in reference["mpr"].items():
        got = read(name)
        for want, have in zip(points, got["points"] if got else []):
            pair = (want["base"]["value"], (have["value"] or {}).get("value"))
            say(near(*pair, 1e-3, 0.05), f"{name}: value", pair)
            if want.get("over"):
                over = have.get("over") or {}
                pair = (want["over_suvbw"], over.get("suv"))
                say(near(*pair, 1e-3, 1e-3), f"{name}: SUVbw", pair)

    for name, want in reference["volume"].items():
        got = read(name)
        if not got:
            continue
        say(got["dims"] == want["dims"], f"{name}: size", got["dims"])
        if "connected_ml" in want:
            # With a margin around it, so at least as much.
            say(got["hidden_ml"] >= want["connected_ml"], f"{name}: removed ml", (want["connected_ml"], got["hidden_ml"]))

    if len(sys.argv) > 4:
        other = json.loads(Path(sys.argv[4]).read_text())
        for name, theirs in other.get("images", {}).items():
            got = read("measure-" + name)
            if got:
                for a, b in zip(theirs["points"], got["points"]):
                    say(near(a["value"], b["value"]), f"{name}: other program at {b['at']}", (a["value"], b["value"]))
    print(f"{bad} failed")
    return bad > 0


sys.exit(main())
