"""Compare Horos's windowing, geometry, SUV factors and ROI values with references.

usage: compare_horos_measures.py <horos export folder> <corpus folder> [ROI file]

The ROI file has the same ROIs measured by crates/roi:
  cargo run -p viewer-roi --example measure_horos_export -- <horos export folder> > <ROI file>
"""
import collections, json, math, os, sys
import numpy as np
import pydicom

out, corpus = sys.argv[1:3]
measured = json.load(open(sys.argv[3])) if len(sys.argv) > 3 else []
images = json.load(open(os.path.join(out, "results.json")))["images"]
manifest = json.load(open(os.path.join(corpus, "manifest.json")))["files"]
uids = collections.defaultdict(list)
for e in manifest:
    try:
        uid = pydicom.dcmread(os.path.join(corpus, e["path"]), stop_before_pixels=True, force=True).SOPInstanceUID
    except Exception:
        continue
    uids[str(uid)].append(e)
one = {u: v[0] for u, v in uids.items() if len(v) == 1}

win, geo, suv, roi = (collections.Counter() for _ in range(4))
notes = []
for im in images:
    e = one.get(im.get("sopInstanceUID"))
    if im.get("notAbleToLoadImage") or im.get("isRGB") or not isinstance(im.get("fImage"), dict):
        continue
    f = np.fromfile(os.path.join(out, im["fImage"]["file"]), "<f4").astype(np.float64)
    w8 = im.get("windowed8")
    if isinstance(w8, dict) and w8.get("format") == "gray8" and im["WW"] >= 1:
        h = np.fromfile(os.path.join(out, w8["file"]), "u1").astype(int)
        c, w = im["WL"] - 0.5, im["WW"] - 1
        ref = np.where(f <= c - w / 2, 0, np.where(f > c + w / 2, 255, ((f - c) / max(w, 1e-9) + 0.5) * 255))
        if h.size == f.size:
            d = np.abs(h - np.floor(ref + 0.5)).max()
            # A shift of half a grey value of input plus rounding, given this width.
            slack = 1 + math.ceil(255 / im["WW"])
            win["within 1 level" if d <= 1 else "explained by narrow window" if d <= slack else "larger"] += 1
            if d > slack:
                notes.append(("window", (e or {}).get("path"), f"max diff {d:.0f}, WL {im['WL']} WW {im['WW']}"))
    if e and im["frameIndex"] == 0 and (e.get("frames") or 1) == 1:
        g = e.get("geometry") or {}
        if g.get("position") and g.get("orientation") and g.get("pixel_spacing_row_col_mm"):
            sp = im["pixelSpacing"]
            row, col = g["pixel_spacing_row_col_mm"]
            half = np.array(im["origin"]) - np.array(g["position"])
            o = np.array(g["orientation"], float)
            corner = -(o[:3] * col + o[3:] * row) / 2
            ok_o = np.abs(half).max() < 1e-2 or np.abs(half - corner).max() < 1e-2
            ok_d = np.abs(np.array(im["orientation"][:6]) - o).max() < 1e-4
            ok_s = abs(sp["x"] - col) < 1e-4 and abs(sp["y"] - row) < 1e-4
            tag = "match" if ok_o and ok_d and ok_s else f"origin={ok_o} direction={ok_d} spacing={ok_s}"
            geo[tag] += 1
            if tag != "match":
                notes.append(("geometry", e["path"], tag))
        s = e.get("suv")
        if s:
            want, h = s.get("suvbw_factor"), im["suv"]
            have = h.get("viewerFactor") if h.get("hasSUV") else None
            if want is None and have is None:
                tag = "no SUV possible (weight, dose or half-life missing or zero), and Horos shows none"
            elif want is None:
                tag = "Horos shows an SUV although the file has too little for one"
            elif have is None:
                tag = f"Horos shows no SUV although the file has all it needs ({s.get('units')})"
            else:
                r = have / want - 1
                tag = "match" if abs(r) < 1e-4 else "differs"
                if tag == "differs":
                    tag = f"differs by {100 * r:+.2f}%"
            suv[(os.path.dirname(e["path"]), tag)] += 1
    for r in im.get("rois") or []:
        if not isinstance(r, dict):
            continue
        t, sp = r.get("type"), im["pixelSpacing"]
        if t == "rectangle" and r.get("mean"):
            x, y, w, hgt = r["rect"]
            n = r["total"] / r["mean"]
            tag = "true size" if abs(n - w * hgt) < 0.5 else "one extra row and column" if abs(n - (w + 1) * (hgt + 1)) < 0.5 else "other"
            roi["rectangle pixels used: " + tag] += 1
        elif t == "angle":
            a, v, b = (np.array(p, float) * [sp["x"] or 1, sp["y"] or 1] for p in r["points"])
            u, z = a - v, b - v
            want = math.degrees(math.atan2(abs(u[0] * z[1] - u[1] * z[0]), u @ z))
            roi["angle " + ("match" if abs(r["angleDegrees"] - want) < 1e-2 else "differs")] += 1
        elif t == "length":
            p, q = (np.array(p, float) for p in r["points"])
            mm = sp["x"] > 0 and r["lengthUnit"] != "pixel"
            want = np.linalg.norm((q - p) * ([sp["x"], sp["y"]] if mm else [1, 1]))
            have = r["length"] * (10 if r["lengthUnit"] == "cm" else 1)
            roi[f"length ({r['lengthUnit']}) " + ("match" if abs(have - want) < 1e-3 * max(want, 1) else "differs")] += 1



def compare_rois():
    """Horos (H) against crates/roi (R) and against the pixel rule of Horos imitated (I)."""
    by_index = {im["index"]: im for im in images}
    table = collections.defaultdict(lambda: collections.defaultdict(list))
    for m in measured:
        im = by_index[m["index"]]
        h = next(r for r in im["rois"] if r["type"] == m["type"])
        sp = im["pixelSpacing"]
        square = sp["x"] == sp["y"]
        rows = [table[(m["type"], "all")]] + ([] if square else [table[(m["type"], "non-square pixels")]])
        ours, rules = m["statistics"], m["horosRule"]
        # Several results where the last bit may decide the pixel of a vertex. Take the nearest.
        rule = min(rules, key=lambda r: sum(abs(r[k] - h[k]) for k in ("mean", "sd", "min", "max")), default=None)
        for t in rows:
            t["placeholder"].append(bool(im["notAbleToLoadImage"]))
            t["area"].append(abs(m["area"] / h["areaPixels"] - 1))
            # Without a pixel spacing roiArea gives 0.
            if sp["x"] > 0 and sp["y"] > 0:
                t["area in cm2"].append(abs(m["areaCalibrated"] / 100 / h["areaCm2"] - 1))
            if "outlinePointCount" in h:
                t["points"].append(m["horosOutlinePoints"] == h["outlinePointCount"])
            if not ours or not rule:
                t["missing"].append(m["index"])
                continue
            # Horos does not export its count; total / mean gives it unless the mean is 0.
            if h["mean"]:
                n = h["total"] / h["mean"]
                t["count R"].append(abs(ours["count"] - n) < 0.5)
                t["count I"].append(abs(rule["count"] - n) < max(0.5, 1e-6 * n))
                t["extra pixels H"].append(n / m["area"] - 1)
                t["extra pixels R"].append(ours["count"] / m["area"] - 1)
            t["rounded"].append(rule["count"] != rules[0]["count"])
            flat = im["fImage"]["max"] == im["fImage"]["min"]
            t["flat"].append(flat)
            span = im["fImage"]["max"] - im["fImage"]["min"] or 1
            for k in ("mean", "sd", "min", "max"):
                t[k + " R"].append(abs(ours[k] - h[k]) / span)
                t[k + " I"].append(abs(rule[k] - h[k]) / span)

    same = 1e-6
    for (kind, group), t in table.items():
        print(f"\n{kind}, {group}: {len(t['area'])} compared, {sum(t['placeholder'])} of them on the picture "
              f"Horos shows for a file it cannot load, {len(t['missing'])} without statistics")
        for k in ("area", "area in cm2"):
            v = np.array(t[k])
            print(f"  {k}: {np.sum(v < 1e-6)} of {len(v)} equal within 1e-6, largest difference {100 * v.max():.6f} %")
        if t["points"]:
            print(f"  number of outline points of Horos reproduced: {sum(t['points'])} of {len(t['points'])}")
        if not t["count R"]:
            continue
        print(f"  pixel count, where it can be derived ({len(t['count R'])}): crate equal {sum(t['count R'])}, "
              f"imitated Horos rule equal {sum(t['count I'])}")
        for who, name in (("H", "Horos"), ("R", "crate")):
            v = 100 * np.array(t["extra pixels " + who])
            print(f"  pixels against the geometric area, {name}: median {np.median(v):+.2f} %, "
                  f"range {v.min():+.2f} to {v.max():+.2f} %")
        if any(t["rounded"]):
            print(f"  of these, {sum(t['rounded'])} only if a vertex that is a whole number falls just below it by rounding")
        print(f"  images of one single value: {sum(t['flat'])}")
        for k in ("mean", "sd", "min", "max"):
            r, i = np.array(t[k + " R"]), np.array(t[k + " I"])
            print(f"  {k}: crate equal {np.sum(r < same)}, largest difference {100 * r.max():.3f} % of the value range; "
                  f"imitated rule equal {np.sum(i < same)}, largest {100 * i.max():.2g} %")


for name, c in (("window", win), ("geometry", geo), ("roi", roi)):
    print(name, dict(c))
for (folder, tag), n in sorted(suv.items()):
    print("suv", folder, tag, n)
print(len(notes), "notes")
for n in notes[:40]:
    print(" | ".join(map(str, n)))
if measured:
    print("\nROIs measured by crates/roi (equal: within 1e-6 of the value range of the image)")
    compare_rois()
    print("""
Why they differ, and which is right:
- Pixels. Horos cuts each vertex to whole pixels, then takes both ends of every run, so it
  counts more pixels than the outline covers, always. The crate takes the pixels whose centre
  is inside, and its count is close to the geometric area. The crate is right. The imitated
  rule on the same outline gives Horos's values, so this is the only cause of the
  differences in mean, SD, minimum and maximum.
- Area of smooth outlines. The same curve, cut into straight pieces: by Horos at every fifth
  of a pixel, by the crate to within a thousandth of a pixel. Neither is exact; the
  difference has no meaning in practice.""")
    colour = sum(1 for im in images if im.get("isRGB"))
    print(f"\nNot compared, because the export has none: open polygon, pencil, brush; "
          f"any ROI on the {colour} colour frames; median, skewness, kurtosis.")
