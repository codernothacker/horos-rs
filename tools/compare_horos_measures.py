"""Compare Horos's windowing, geometry, SUV factors and ROI values with references.

usage: compare_horos_measures.py <horos export folder> <corpus folder>
"""
import collections, json, math, os, sys
import numpy as np
import pydicom

out, corpus = sys.argv[1:3]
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
            if want is None or have is None:
                tag = f"reference={'yes' if want else 'none'} horos={'yes' if have else 'none'}"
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

for name, c in (("window", win), ("geometry", geo), ("roi", roi)):
    print(name, dict(c))
for (folder, tag), n in sorted(suv.items()):
    print("suv", folder, tag, n)
print(len(notes), "notes")
for n in notes[:40]:
    print(" | ".join(map(str, n)))
