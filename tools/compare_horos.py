"""Compare Horos's exported values with the corpus manifest.

usage: compare_horos.py <horos export folder> <corpus folder>
Matches on SOP Instance UID, so UIDs shared by several files are reported apart.
"""
import collections, hashlib, json, os, sys
import numpy as np
import pydicom

out, corpus = sys.argv[1:3]
images = json.load(open(os.path.join(out, "results.json")))["images"]
manifest = json.load(open(os.path.join(corpus, "manifest.json")))["files"]

by_uid = collections.defaultdict(list)
for e in manifest:
    p = os.path.join(corpus, e["path"])
    if not os.path.exists(p):
        continue
    try:
        uid = pydicom.dcmread(p, stop_before_pixels=True, force=True).get("SOPInstanceUID")
    except Exception:
        uid = None
    by_uid[str(uid)].append(e)

frames = collections.defaultdict(dict)
for im in images:
    frames[im.get("sopInstanceUID")][im.get("frameIndex")] = im

tally, rows = collections.Counter(), []
for uid, entries in by_uid.items():
    for e in entries:
        got = frames.get(uid)
        if len(entries) > 1:
            tag = "ambiguous-uid"
        elif not got:
            tag = "not-in-horos"
        elif any(g.get("notAbleToLoadImage") or not isinstance(g.get("fImage"), dict) for g in got.values()):
            tag = "horos-load-failed"
        elif next(iter(got.values())).get("isRGB"):
            tag = "colour-skipped"
        elif not (e.get("rescaled") or {}).get("float32_sha256"):
            tag = "no-reference"
        else:
            data = [np.fromfile(os.path.join(out, got[k]["fImage"]["file"]), "<f4") for k in sorted(got)]
            allf = np.concatenate(data)
            r = e["rescaled"]
            sha = lambda a: hashlib.sha256(a.astype("<f4").tobytes()).hexdigest()
            if sha(allf) == r["float32_sha256"]:
                tag = "exact"
            elif sha(-allf) == r["float32_sha256"]:
                tag = "exact-negated"
            elif len(got) != (e.get("frames") or 1):
                tag = "frame-count-differs"
            elif not e["pixels"].get("hash_comparable", True):
                tag = "lossy-check-stats"
            else:
                tag = "DIFFERENT"
                try:
                    d = pydicom.dcmread(os.path.join(corpus, e["path"]))
                    # Same decoded pixels as the reference, before judging rounding.
                    px = d.pixel_array
                    m, b = r["slope_intercept"][0]
                    ref = px.astype(np.float64).ravel() * m + b
                    diff = np.abs(allf - ref).max()
                    ulp = np.spacing(np.float32(np.abs(ref).max()))
                    if len(r["slope_intercept"]) == 1 and not r.get("modality_lut") and diff <= 2 * ulp:
                        tag = "rounding-only"
                except Exception:
                    pass
            if tag not in ("exact", "exact-negated", "rounding-only"):
                rows.append((tag, e["path"], e["transfer_syntax_name"], e["photometric"],
                             f"horos {allf.min():.5g}/{allf.max():.5g}/{allf.mean():.6g}",
                             f"ref {r['min']:.5g}/{r['max']:.5g}/{r['mean']:.6g}"))
        tally[tag] += 1
        if tag in ("not-in-horos", "horos-load-failed"):
            rows.append((tag, e["path"], e.get("transfer_syntax_name"), e.get("photometric"), "", ""))

print(dict(tally), "total", sum(tally.values()))
for r in sorted(rows, key=str):
    print(" | ".join(str(x) for x in r))
