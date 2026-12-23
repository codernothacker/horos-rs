"""Makes the hashes in tests/corpus.rs, `voi_luts_match_pydicom`.

Run with pydicom and numpy installed: python -I voi_lut_expected.py CORPUS
Each hash is over the output of pydicom's apply_voi_lut as little-endian
16-bit words, for one item of the VOI LUT Sequence.
"""

import hashlib
import sys
from pathlib import Path

import pydicom
from pydicom.pixels import apply_voi_lut

FILES = [
    "data/synth/voi/voilut_s12_negative_first.dcm",
    "data/synth/voi/voilut_u12_gamma.dcm",
    "data/pydicom-data/vlut_04.dcm",
]

print("pydicom", pydicom.__version__)
for name in FILES:
    ds = pydicom.dcmread(Path(sys.argv[1]) / name)
    for i in range(len(ds.VOILUTSequence)):
        out = apply_voi_lut(ds.pixel_array, ds, index=i)
        digest = hashlib.sha256(out.astype("<u2").tobytes()).hexdigest()
        print(f'("{name}", {i}, "{digest}"),')
