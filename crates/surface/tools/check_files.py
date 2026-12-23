"""Read the files of `cargo run -p viewer-surface --example shapes -- <folder>` with
trimesh and numpy-stl and compare them with the true shapes and the crate's numbers.

usage: check_files.py <folder>        needs: trimesh, numpy-stl
"""
import json, os, sys
import numpy as np
import stl
import trimesh

folder = sys.argv[1]
failed = 0
for e in json.load(open(os.path.join(folder, "expected.json"))):
    path = os.path.join(folder, e["file"])
    m = trimesh.load(path, force="mesh")
    corners = np.sort(np.array(e["true_corners"]), axis=0)
    checks = {
        "triangles": len(m.faces) == e["triangles"],
        "watertight": m.is_watertight and m.is_winding_consistent,
        # Signed, so inward normals fail.
        "volume": abs(m.volume / e["volume"] - 1) < 1e-4,
        "true volume": abs(m.volume / e["true_volume"] - 1) < 0.01,
        "area": abs(m.area / e["area"] - 1) < 1e-4,
        # The shape "arms" is only here when nothing is mirrored or swapped.
        "bounds": np.abs(m.bounds - corners).max() < 0.4,
    }
    second = ""
    if path.endswith(".stl"):
        # Otherwise it replaces the normals of the file.
        s = stl.mesh.Mesh.from_file(path, calculate_normals=False)
        volume = float(s.get_mass_properties()[0])
        checks["numpy-stl"] = len(s.vectors) == e["triangles"] and abs(volume / e["volume"] - 1) < 1e-3
        stored = s.data["normals"].astype(float)
        true = np.cross(s.v1.astype(float) - s.v0, s.v2.astype(float) - s.v0)
        size = np.linalg.norm(true, axis=1)
        # Tiny triangles lose their direction in single precision.
        big = size > 1e-3
        checks["normals"] = (stored[big] * true[big]).sum(1).min() > 0 and \
            np.abs((stored[big] * true[big]).sum(1) / size[big] - 1).max() < 1e-3
        second = f", numpy-stl {volume:.1f}"
    bad = [k for k, ok in checks.items() if not ok]
    failed += bool(bad)
    print(f"{'FAIL ' + ', '.join(bad) if bad else 'ok':4} {e['file']}: {len(m.faces)} triangles, volume {m.volume:.1f} "
          f"(true {e['true_volume']:.1f}, crate {e['volume']:.1f}{second}), closed {m.is_watertight}, "
          f"bounds off by {np.abs(m.bounds - corners).max():.2f} mm")
print(f"trimesh {trimesh.__version__}, {failed} failed")
sys.exit(failed > 0)
