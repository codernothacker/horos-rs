"""Reads the files of examples/write_samples.rs with pydicom and highdicom and compares
coordinates, masks and values with what was drawn.

    python -I second_reader.py FOLDER
    python -I second_reader.py FOLDER/copy

The second one is for the de-identified copies of the same files.

Lengths, areas and angles are computed here from the coordinates, not taken over.
"""
import json
import math
import sys
from pathlib import Path

import highdicom as hd
import numpy as np
import pydicom
from pydicom.sr.codedict import codes

folder = Path(sys.argv[1])
is_copy = (folder / "copy_sr.dcm").exists()
expected = json.loads((folder / "expected.json").read_text(encoding="utf-8"))
images = {}
for path in sorted(folder.glob("image*.dcm")):
    ds = pydicom.dcmread(path)
    images[ds.SOPInstanceUID] = ds


def scale(ds):
    """Column and row spacing, and whether it is in mm."""
    for name in ("PixelSpacing", "ImagerPixelSpacing"):
        if name in ds:
            return float(ds[name].value[1]), float(ds[name].value[0]), True
    return 1.0, 1.0, False


def clean(text):
    return "".join(c if c >= " " and c != "\x7f" or c in "\r\n\t" else " " for c in text).strip()


def value(group, name):
    found = [m for m in group.get_measurements() if m.name.value == name.value]
    return float(found[0].value) if found and found[0].value is not None else None


def close(a, b, tolerance):
    return np.allclose(np.asarray(a, float), np.asarray(b, float), rtol=0, atol=tolerance)


def shoelace(p):
    x, y = np.asarray(p, float).T
    return abs(np.dot(x, np.roll(y, -1)) - np.dot(y, np.roll(x, -1))) / 2


def children(item, value_type):
    return [c for c in item.get("ContentSequence", []) if c.ValueType == value_type]


def check_references(references, want):
    assert references
    for r in references:
        assert r.ReferencedSOPInstanceUID == want["image"]
        assert r.get("ReferencedFrameNumber") == want["frame"]


for version in ("copy",) if is_copy else ("v1", "v2"):
    report = hd.sr.srread(folder / f"{version}_sr.dcm")
    assert isinstance(report, hd.sr.ComprehensiveSR), type(report)
    segs = {}
    for path in sorted(folder.glob(f"{version}_seg*.dcm")):
        seg = hd.seg.segread(path)
        segs[seg.SOPInstanceUID] = seg

    planar = report.content.get_planar_roi_measurement_groups()
    other = report.content.get_image_measurement_groups()
    groups = {g.tracking_uid: g for g in list(planar) + list(other)}
    container = report.ContentSequence[-1]
    order = [g for g in container.ContentSequence]
    assert len(order) == len(groups) == len(expected), (len(order), len(groups), len(expected))

    count = {}
    worst = 0.0
    clipped = no_angle = 0
    for item, want in zip(order, expected):
        texts = {c.ConceptNameCodeSequence[0].CodeMeaning: c.TextValue for c in children(item, "TEXT")}
        uid = next(c.UID for c in children(item, "UIDREF"))
        group = groups[uid]
        kind = want["kind"]
        count[kind] = count.get(kind, 0) + 1
        image = images[want["image"]]
        dx, dy, in_mm = scale(image)
        name = clean(want["name"])
        assert not name or texts["Tracking Identifier"] == name, (texts, name)
        assert texts.get("Comment", "") == clean(want["comments"])

        if kind == "brush":
            region = group.reference_type
            assert region == codes.DCM.ReferencedSegmentationFrame, region
            target = children(item, "IMAGE")[0].ReferencedSOPSequence[0]
            source = children(item, "IMAGE")[1].ReferencedSOPSequence[0]
            seg = segs[target.ReferencedSOPInstanceUID]
            number = int(target.ReferencedSegmentNumber)
            frame = int(target.get("ReferencedFrameNumber", 1))
            mask = np.zeros((image.Rows, image.Columns), np.uint8)
            for c, r in want["pixels"]:
                mask[r, c] = 1
            array = seg.pixel_array.reshape(-1, seg.Rows, seg.Columns)
            assert np.array_equal(array[frame - 1], mask)
            described = seg.get_segment_description(number)
            assert described.tracking_uid == uid
            # Through highdicom's own index, by the source image.
            if want["frame"] is None:
                found = seg.get_pixels_by_source_instance(
                    [want["image"]], segment_numbers=[number], ignore_spatial_locations=False)
            else:
                found = seg.get_pixels_by_source_frame(
                    want["image"], [want["frame"]], segment_numbers=[number],
                    assert_missing_frames_are_empty=True)
            assert np.array_equal(found[0, ..., 0], mask)
            groups_of_frame = seg.PerFrameFunctionalGroupsSequence[frame - 1]
            if "ImagePositionPatient" in image:
                position = groups_of_frame.PlanePositionSequence[0].ImagePositionPatient
                assert close(position, image.ImagePositionPatient, 1e-6)
                shared = seg.SharedFunctionalGroupsSequence[0]
                assert close(shared.PlaneOrientationSequence[0].ImageOrientationPatient,
                             image.ImageOrientationPatient, 1e-6)
                assert close(shared.PixelMeasuresSequence[0].PixelSpacing, image.PixelSpacing, 1e-9)
            else:
                assert "PlanePositionSequence" not in groups_of_frame
            assert abs(value(group, codes.SCT.Area) - mask.sum() * dx * dy) < 1e-6
            references = [source]
        else:
            coords = children(item, "SCOORD")
            for number in children(item, "NUM"):
                coords += children(number, "SCOORD")
            points = [np.array(c.GraphicData, float).reshape(-1, 2) for c in coords]
            types = [c.GraphicType for c in coords]
            references = [children(c, "IMAGE")[0].ReferencedSOPSequence[0] for c in coords]
            # The half pixel: 0 here is 0.5 in DICOM.
            p = np.array(want["points"], float)
            half = p + 0.5
            single = len(p) == 1
            if kind == "oval":
                (cx, cy), (rx, ry) = half[0], p[1]
                x, y = [(cx + rx, cy), (cx - rx, cy)], [(cx, cy + ry), (cx, cy - ry)]
                half = np.array(x + y if rx >= ry else y + x)
                assert types == ["ELLIPSE"]
                area = value(group, codes.SCT.Area)
                assert abs(area - math.pi * rx * ry * dx * dy) < 1e-6
            elif kind == "closed" and not single:
                assert types == ["POLYLINE"]
                assert abs(value(group, codes.SCT.Area) - shoelace(p) * dx * dy) < 1e-5
                half = np.vstack([half, half[:1]])
            elif kind == "arrow":
                half = half[::-1]
            if single or kind in ("point", "text"):
                assert types == ["POINT"]
            if kind in ("length", "open"):
                length = np.hypot(*(np.diff(p, axis=0) * [dx, dy]).T).sum()
                name = codes.SCT.Length if kind == "length" else codes.DCM.PathLength
                assert abs(value(group, name) - length) < 1e-6
                unit = children(item, "NUM")[0].MeasuredValueSequence[0]
                unit = unit.MeasurementUnitsCodeSequence[0].CodeValue
                assert unit == ("mm" if in_mm else "{pixels}")
            if kind in ("angle", "cobb"):
                a, b = (p[0] - p[1], p[2] - p[1]) if kind == "angle" else (p[1] - p[0], p[3] - p[2])
                a, b = a * [dx, dy], b * [dx, dy]
                name = codes.SCT.CobbAngle if kind == "cobb" else hd.sr.CodedConcept("1483009", "SCT", "Angle")
                lengths = np.linalg.norm(a) * np.linalg.norm(b)
                if lengths == 0:
                    # An arm without length has no angle: the file must not state one.
                    assert value(group, name) is None
                    no_angle += 1
                else:
                    cos = np.clip(np.dot(a, b) / lengths, -1, 1)
                    angle = math.degrees(math.acos(abs(cos) if kind == "cobb" else cos))
                    assert abs(value(group, name) - angle) < 1e-5, (value(group, name), angle)
            got = np.vstack(points)
            size = np.array([image.Columns, image.Rows])
            assert (got >= 0).all() and (got <= size).all()
            if kind != "oval" and ((half < 0) | (half > size)).any():
                # A smooth curve that leaves the image is cut at the border, as the
                # standard demands. What is inside must still be there.
                assert kind in ("closed", "open"), kind
                clipped += 1
                for q in half[((half > 0) & (half < size)).all(axis=1)]:
                    off = np.abs(got - q).max(axis=1).min()
                    assert off < 1e-4, off
                on_border = ((got == 0) | (got == size)).any(axis=1)
                own = [np.abs(half - q).max(axis=1).min() < 1e-4 for q in got]
                assert (on_border | own).all()
                check_references(references, want)
                continue
            assert got.shape == half.shape, (kind, got.shape, half.shape)
            worst = max(worst, np.abs(got - half).max())
        check_references(references, want)

    assert worst < 1e-4, worst
    print(f"{version}: {len(order)} groups agree: {dict(sorted(count.items()))}")
    print(f"{version}: largest coordinate difference {worst:.1e} pixel")
    print(f"{version}: {clipped} curves cut at the border, the rest of them agrees")
    print(f"{version}: {no_angle} angles with an arm of no length have no value")
    print(f"{version}: {len(segs)} segmentations,",
          sum(int(s.NumberOfFrames) for s in segs.values()), "masks agree")
    patient = {str(d.PatientName) for d in [report, *segs.values(), *images.values()]}
    assert len(patient) == 1 and {report.StudyInstanceUID} == {i.StudyInstanceUID for i in images.values()}

if is_copy:
    # A mark that anyone can check, and nothing about who drew them and with what.
    for ds in [report, *segs.values(), *images.values()]:
        assert ds.PatientIdentityRemoved == "YES" and ds.DeidentificationMethodCodeSequence
        assert ds.PatientID.startswith("DEID-") and not ds.get("InstitutionName")
        assert not ds.PatientBirthDate and not ds.StudyDate and not ds.AccessionNumber
        assert ds.get("Manufacturer", "") in ("", "REMOVED")
    names = {c.ConceptNameCodeSequence[0].CodeMeaning for c in report.ContentSequence}
    assert not any("Observer" in n for n in names), names
    assert "PredecessorDocumentsSequence" not in report
    print("copy: no patient, observer or equipment")
    sys.exit()

first, second = (pydicom.dcmread(folder / f"{v}_sr.dcm") for v in ("v1", "v2"))
before = second.PredecessorDocumentsSequence[0].ReferencedSeriesSequence[0]
assert before.ReferencedSOPSequence[0].ReferencedSOPInstanceUID == first.SOPInstanceUID
assert first.SeriesInstanceUID == second.SeriesInstanceUID
print("v2 names v1 as its predecessor")

rows = (folder / "rois.csv").read_bytes()
assert rows.startswith(b"\xef\xbb\xbf")
import csv
import io

rows = list(csv.DictReader(io.StringIO(rows.decode("utf-8-sig"), newline="")))
assert len(rows) == len(expected)
assert all(not v.lstrip().startswith(("=", "+", "-", "@")) for r in rows for v in r.values())
print(f"csv: {len(rows)} lines")
print("pydicom", pydicom.__version__, "highdicom", hd.__version__)
