"""Reads the files that tests/raw.rs made with pydicom and compares them with the formulas that
the raw files were made with. Usage: raw_expected.py FOLDER"""

import sys
from pathlib import Path

import numpy as np
import pydicom

n = np.arange(12, dtype=np.float64)
KINDS = {
    "U8": ("u1", n * 23),
    "I8": ("i1", n * 23 - 128),
    "U16": ("<u2", n * 5957),
    "I16": ("<i2", n * 5957 - 32768),
    "U32": ("<u4", n * 2**28),
    "I32": ("<i4", n * 2**28 - 2**31),
    "F32": ("<f4", n / 4 - 1.5),
    "F64": ("<f8", n / 4 - 1.5),
    "Rgb8": ("u1", np.arange(36, dtype=np.float64)),
}

for kind, (dtype, values) in KINDS.items():
    shape = (2, 2, 3, 3) if kind == "Rgb8" else (2, 2, 3)
    values = values.reshape(shape)
    studies = set()
    for i in range(2):
        # Not forced: preamble and file meta information have to be right.
        ds = pydicom.dcmread(Path(sys.argv[1]) / kind / f"{i:07}.dcm")
        assert ds.pixel_array.dtype == np.dtype(dtype), (kind, ds.pixel_array.dtype)
        assert np.array_equal(ds.pixel_array, values[i].astype(dtype)), kind
        assert ds.PatientName.family_name == "Example" and ds.PatientName.given_name == "José"
        assert ds.PatientID == "RD0001" and ds.InstanceNumber == i + 1
        assert ds.ImageType[0] == "DERIVED"
        studies.add((ds.StudyInstanceUID, ds.SeriesInstanceUID, ds.FrameOfReferenceUID))
        if kind.startswith("F"):
            assert ds.SOPClassUID.name == "Parametric Map Storage"
            shared, own = ds.SharedFunctionalGroupsSequence[0], ds.PerFrameFunctionalGroupsSequence[0]
            measures = shared.PixelMeasuresSequence[0]
            axes = shared.PlaneOrientationSequence[0]
            place = own.PlanePositionSequence[0]
        else:
            assert ds.SOPClassUID.name == "Secondary Capture Image Storage"
            measures = axes = place = ds
        assert list(measures.PixelSpacing) == [0.75, 0.5]
        assert measures.SliceThickness == 2.5
        assert list(axes.ImageOrientationPatient) == [1, 0, 0, 0, 1, 0]
        assert list(place.ImagePositionPatient) == [0, 0, 2.5 * i]
    assert len(studies) == 1
