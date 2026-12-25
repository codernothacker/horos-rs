"""Reads what tests/recode.rs compressed: pydicom takes the file apart and checks every other
element against the original, and OpenJPEG (in Pillow) decodes the frames."""

import io
import pathlib
import sys

import numpy
import pydicom
from PIL import Image
from pydicom.encaps import generate_frames

folder = pathlib.Path(sys.argv[1])
CHANGED = {0x7FE00010, 0x00280004, 0x00280006}
for raw in sorted(folder.glob("*.raw")):
    was = pydicom.dcmread(folder / raw.stem)
    now = pydicom.dcmread(folder / f"{raw.stem}-Compress.dcm")
    assert now.file_meta.TransferSyntaxUID == "1.2.840.10008.1.2.4.90"
    assert now.file_meta.MediaStorageSOPInstanceUID == was.SOPInstanceUID
    assert {e.tag for e in was} == {e.tag for e in now}
    for e in was:
        assert e.tag in CHANGED or now[e.tag] == e, e.tag
    n = int(was.get("NumberOfFrames", 1))
    frames = list(generate_frames(now.PixelData, number_of_frames=n))
    assert len(frames) == n
    kind = f"{'<i' if was.PixelRepresentation else '<u'}{was.BitsAllocated // 8}"
    wanted = numpy.fromfile(raw, kind).reshape(n, was.Rows, was.Columns, -1)
    for frame, values in zip(frames, wanted):
        # SOC and SIZ first: a code stream without the boxes of a JP2 file.
        assert frame[:4] == b"\xff\x4f\xff\x51"
        # Ssiz of the first component: the sign, and the bits less one.
        assert frame[42] == (was.PixelRepresentation << 7) | (was.BitsStored - 1)
        # Reversible 5-3 transform, in the COD segment after two bytes of length.
        cod = frame.index(b"\xff\x52")
        assert frame[cod + 13] == 1
        colours = was.SamplesPerPixel == 3
        rgb = was.PhotometricInterpretation == "RGB"
        assert frame[cod + 8] == int(rgb)
        got = numpy.asarray(Image.open(io.BytesIO(frame))).astype(numpy.int64)
        got = got.reshape(was.Rows, was.Columns, -1)
        want = values.astype(numpy.int64)
        if not colours:
            # Pillow gives signed values and those of less than 16 bits moved and scaled.
            want = want + (1 << (was.BitsStored - 1)) * was.PixelRepresentation
            if 8 < was.BitsStored < 16:
                got = got >> (16 - was.BitsStored) if got.max() >= 1 << was.BitsStored else got
        assert (got == want).all(), (raw.stem, got.ravel()[:5], want.ravel()[:5])
    term = {"RGB": "YBR_RCT"}.get(was.PhotometricInterpretation, was.PhotometricInterpretation)
    assert now.PhotometricInterpretation == term
    print(raw.stem, "ok")
