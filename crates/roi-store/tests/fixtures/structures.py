"""Makes an RT Structure Set with pydicom, and works out with numpy where its contours are.

    python -I structures.py FOLDER

All data is made up. The files are committed; run again only to change them. The images are
in the test itself: columns are 0.75 mm apart and rows 0.5 mm, and the planes are tilted.
"""
import json
import sys
from pathlib import Path

import numpy as np
from pydicom.dataset import Dataset, FileMetaDataset
from pydicom.sequence import Sequence

folder = Path(sys.argv[1])
ROW, DOWN = np.array([1, 0, 0.0]), np.array([0, 0.8, 0.6])
NORMAL = np.cross(ROW, DOWN)
FRAME, SERIES, STUDY = "2.25.1001", "2.25.1000.25", "2.25.1000"


def origin(z):
    return np.array([-100.5, -90.25, z])


def item(**values):
    ds = Dataset()
    for name, value in values.items():
        setattr(ds, name, value)
    return ds


def circle(x, y, r, n):
    """In mm along rows and columns of the plane."""
    t = np.arange(n) * 2 * np.pi / n
    return np.c_[x + r * np.cos(t), y + r * np.sin(t)]


def square(x, y, side):
    return np.array([[x, y], [x + side, y], [x + side, y + side], [x, y + side]], float)


contours = {name: [] for name in ("Body", "Vessel", "Marker", "Line")}
expected = []


def add(name, z, flat, kind="CLOSED_PLANAR", named=True, off=0.0, here=True):
    at = origin(z) + flat[:, :1] * ROW + flat[:, 1:] * DOWN + off * NORMAL
    at = np.round(at, 6)
    c = item(ContourGeometricType=kind, NumberOfContourPoints=len(at),
             ContourData=[f"{v:.6f}" for v in at.ravel()])
    if named:
        ref = item(ReferencedSOPClassUID="1.2.840.10008.5.1.4.1.1.2",
                   ReferencedSOPInstanceUID=f"2.25.77.{z}")
        c.ContourImageSequence = Sequence([ref])
    contours[name].append(c)
    if here:
        # Not from the rounded points, and with the matrix of PS3.3 C.7.6.2.1.1 turned around.
        m = np.c_[ROW * 0.75, DOWN * 0.5, NORMAL, origin(z)]
        m = np.linalg.inv(np.r_[m, [[0, 0, 0, 1]]])
        pixels = (m @ np.c_[at, np.ones(len(at))].T).T[:, :2]
        expected.append({"structure": name, "z": z, "kind": kind, "points": pixels.tolist()})


# A disc of 10 mm with a hole of 4 mm and an island of 1 mm in it, and a square beside it.
add("Body", 10, circle(14, 12, 10, 180))
add("Body", 10, circle(15, 12, 4, 90)[::-1])
add("Body", 10, circle(15, 12, 1, 60))
add("Body", 10, square(30, 3, 5))
# It names no image.
add("Body", 13, circle(14, 12, 9, 180), named=False)
# 0.9 mm beside its image, which is 2.5 mm thick; then 1.1 mm, which is too far.
add("Body", 16, circle(14, 12, 8, 180), off=0.9)
add("Body", 16, circle(14, 12, 7, 180), off=1.1, here=False)
add("Vessel", 13, circle(20, 20, 2.5, 72))
add("Marker", 16, np.array([[3.0, 4.0]]), "POINT")
add("Line", 16, np.array([[1.0, 1], [8, 2], [9, 9]]), "OPEN_PLANAR")
# An image that is not in the study, at a place where none is.
add("Line", 40, square(1, 1, 3), here=False)
add("Line", 16, square(1, 1, 3), "OPEN_NONPLANAR", here=False)

ds = Dataset()
ds.file_meta = FileMetaDataset()
ds.file_meta.TransferSyntaxUID = "1.2.840.10008.1.2"
ds.file_meta.MediaStorageSOPClassUID = ds.SOPClassUID = "1.2.840.10008.5.1.4.1.1.481.3"
ds.file_meta.MediaStorageSOPInstanceUID = ds.SOPInstanceUID = "2.25.900"
ds.SpecificCharacterSet = "ISO_IR 192"
ds.PatientName, ds.PatientID = "Müller^Jürgen=山田^太郎", "=1+1"
ds.StudyInstanceUID, ds.SeriesInstanceUID, ds.Modality = STUDY, "2.25.901", "RTSTRUCT"
ds.StructureSetLabel, ds.StructureSetDate, ds.StructureSetTime = "Made up", "20200101", "1200"
series = item(SeriesInstanceUID=SERIES, ContourImageSequence=Sequence([]))
study = item(ReferencedSOPInstanceUID=STUDY, RTReferencedSeriesSequence=Sequence([series]))
ds.ReferencedFrameOfReferenceSequence = Sequence(
    [item(FrameOfReferenceUID=FRAME, RTReferencedStudySequence=Sequence([study]))])
colors = [[255, 128, 0], [255, 0, 0], [0, 255, 255], [0, 0, 255]]
ds.StructureSetROISequence = Sequence(
    [item(ROINumber=i * 3 + 1, ReferencedFrameOfReferenceUID=FRAME, ROIName=name,
          ROIGenerationAlgorithm="") for i, name in enumerate(contours)])
# In another order than above.
ds.ROIContourSequence = Sequence(
    [item(ReferencedROINumber=i * 3 + 1, ROIDisplayColor=colors[i], ContourSequence=Sequence(c))
     for i, c in reversed(list(enumerate(contours.values())))])
ds.save_as(folder / "structures.dcm", enforce_file_format=True)


def area(n, r):
    """Of a regular polygon in a circle, in square mm."""
    return n / 2 * r * r * np.sin(2 * np.pi / n)


areas = {
    "Body 10": area(180, 10) - area(90, 4) + area(60, 1) + 25,
    "Body 13": area(180, 9),
    "Body 16": area(180, 8),
    "Vessel 13": area(72, 2.5),
}
text = json.dumps({"areas": areas, "contours": expected}, indent=None)
(folder / "structures.json").write_text(text + "\n")
