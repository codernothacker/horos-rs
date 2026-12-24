"""Makes the files in tests/jpeg12, for tests/jpeg12.rs.

Run with numpy, imagecodecs, pydicom, python-gdcm and pylibjpeg-libjpeg:
python -I jpeg12_expected.py FOLDER

A made-up picture of 33 x 19 pixels in 12-bit colour is encoded with the
libjpeg-turbo of imagecodecs. For each subsampling there is
  NAME.jpg  the stream (YCbCr, interleaved),
  NAME.ybr  its components as GDCM decodes them (IJG code of 1998), 16-bit
            little-endian by pixel,
  NAME.rgb  these after the equations of PS3.3 C.7.6.3.1.2 in 12 bits, then
            cut to 8 bits.
libjpeg by Thomas Richter, written from the standard, decodes them again; the
differences are printed. With 4:4:4 they are 1 of 4095 at most. With chroma
that has to be enlarged they are larger, because no standard says how to
interpolate it; GDCM, libjpeg-turbo and our 8-bit decoder do it the same way.
"""

import sys
import tempfile
from pathlib import Path

import gdcm
import imagecodecs
import libjpeg
import numpy as np
from pydicom.dataset import Dataset, FileMetaDataset
from pydicom.encaps import encapsulate

WIDTH, HEIGHT = 33, 19


def picture():
    y, x = np.mgrid[0:HEIGHT, 0:WIDTH]
    r = 0.5 + 0.45 * np.sin(x / 5) * np.cos(y / 7)
    g = (x * 3 + y * 5) / (WIDTH * 3 + HEIGHT * 5)
    b = 0.5 + 0.4 * np.cos((x + y) / 9)
    return (4095 * np.stack([r, g, b], -1)).round().astype("<u2")


def with_gdcm(stream, photometric):
    ds = Dataset()
    ds.file_meta = FileMetaDataset()
    ds.file_meta.TransferSyntaxUID = "1.2.840.10008.1.2.4.51"
    ds.SOPClassUID = ds.file_meta.MediaStorageSOPClassUID = "1.2.840.10008.5.1.4.1.1.7"
    ds.SOPInstanceUID = ds.file_meta.MediaStorageSOPInstanceUID = "1.2.3"
    ds.SamplesPerPixel, ds.PlanarConfiguration = 3, 0
    ds.PhotometricInterpretation = photometric
    ds.Rows, ds.Columns = HEIGHT, WIDTH
    ds.BitsAllocated, ds.BitsStored, ds.HighBit, ds.PixelRepresentation = 16, 12, 11, 0
    ds.PixelData = encapsulate([stream])
    ds["PixelData"].VR = "OB"
    with tempfile.TemporaryDirectory() as folder:
        name = str(Path(folder) / "a.dcm")
        ds.save_as(name, enforce_file_format=True)
        reader = gdcm.ImageReader()
        reader.SetFileName(name)
        assert reader.Read()
        data = reader.GetImage().GetBuffer().encode("utf-8", "surrogateescape")
    return np.frombuffer(data, "<u2").reshape(HEIGHT, WIDTH, 3)


def rgb(ybr):
    y, cb, cr = (ybr.astype(float) - [0, 2048, 2048]).transpose(2, 0, 1)
    out = [y + 1.402 * cr, y - 0.344136 * cb - 0.714136 * cr, y + 1.772 * cb]
    return (np.stack(out, -1).round().clip(0, 4095).astype(int) >> 4).astype("u1")


folder = Path(sys.argv[1])
print("imagecodecs", imagecodecs.__version__, "GDCM", gdcm.Version.GetVersion())
for name in ["444", "422", "420"]:
    stream = imagecodecs.jpeg8_encode(
        picture(), level=95, subsampling=name, bitspersample=12
    )
    ybr = with_gdcm(stream, "YBR_FULL" if name == "444" else "YBR_FULL_422")
    other = libjpeg.decode(stream).astype(int)
    difference = abs(other - ybr)
    print(name, "largest", difference.max(), "mean", round(difference.mean(), 2))
    (folder / f"{name}.jpg").write_bytes(stream)
    (folder / f"{name}.ybr").write_bytes(ybr.astype("<u2").tobytes())
    (folder / f"{name}.rgb").write_bytes(rgb(ybr).tobytes())
