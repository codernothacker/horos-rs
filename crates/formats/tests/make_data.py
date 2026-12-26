"""Writes the files in data/ and what other programs read from them (expected.json):
nibabel for NIfTI, Pillow and tifffile for pictures. Nothing of this program is used.

    python3 make_data.py      (nibabel 5.3, Pillow 10.4, tifffile 2026.3, numpy 2.4)
"""
import io, json, pathlib, sys
import numpy as np, nibabel as nib, tifffile
from PIL import Image, ImageOps
from nibabel import affines, eulerangles

here = pathlib.Path(__file__).parent / "data"
here.mkdir(exist_ok=True)
expected = {"volumes": {}, "pictures": {}}
SHAPE = (5, 4, 3)


def numbers(dtype, shape=SHAPE, start=1, step=1):
    n = int(np.prod(shape))
    return (np.arange(n) * step + start).astype(dtype).reshape(shape, order="F")


def turned(degrees, zooms, shift, flip=1):
    x, y, z = np.radians(degrees)
    m = np.eye(4)
    m[:3, :3] = eulerangles.euler2mat(z, y, x) @ np.diag([zooms[0], zooms[1], zooms[2] * flip])
    m[:3, 3] = shift
    return m


def volume(name, data, q=None, s=None, codes=(1, 1), cls=nib.Nifti1Image, units=("mm", "sec"),
           endian="<", scale=None, tr=None, zooms=None):
    header = cls.header_class(endianness=endian)
    header.set_data_dtype(data.dtype.newbyteorder(endian))
    img = cls(data, None, header)
    h = img.header
    if zooms is not None:
        h.set_zooms(zooms)
    if q is not None:
        img.set_qform(q, codes[0])
    if s is not None:
        img.set_sform(s, codes[1])
    if tr is not None:
        h.set_zooms(h.get_zooms()[:3] + (tr,))
    h.set_xyzt_units(*units)
    raw = data
    if scale:
        h.set_slope_inter(*scale)
    nib.save(img, here / name)
    # Read again, and every voxel with its place in DICOM's millimetres.
    back = nib.load(here / name)
    unit = {"meter": 1000.0, "mm": 1.0, "micron": 0.001, "unknown": 1.0}[units[0]]
    values = back.get_fdata() if data.dtype.names is None else None
    if values is None:
        rgb = np.asarray(back.dataobj)
        values = rgb["R"].astype(float) * 65536 + rgb["G"].astype(float) * 256 + rgb["B"]
    else:
        # get_fdata scales by itself.
        pass
    out = {}
    for form, code in (("qform", h["qform_code"]), ("sform", h["sform_code"])):
        if int(code) <= 0:
            continue
        a = back.header.get_qform() if form == "qform" else back.header.get_sform()
        ijk = np.array([[i, j, k] for k in range(data.shape[2]) for j in range(data.shape[1])
                        for i in range(data.shape[0])])
        out[form] = (affines.apply_affine(a, ijk) * unit * [-1, -1, 1]).tolist()
    expected["volumes"][name] = {
        "size": list(values.shape),
        "values": values.flatten(order="F").tolist(),
        "places": out,
    }


usual = turned((0, 0, 0), (0.9, 1.1, 2.5), (-30, -40, -20))
volume("axial.nii", numbers("<i2", start=-20, step=3), usual, usual, scale=(0.0123, -7.5))
volume("oblique.nii.gz", numbers("f4", step=0.37), turned((12, -25, 40), (0.7, 0.8, 3.0), (11, -22, 33)),
       endian=">")
volume("left-handed.nii", numbers("u1"), turned((170, 8, -95), (1.5, 0.75, 4.0), (5, 6, 7), flip=-1))
sagittal = np.array([[0, 0, 1.2, -60], [-0.5, 0, 0, 80], [0, 0.6, 0, -90], [0, 0, 0, 1.0]])
volume("sagittal.nii", numbers("<u2", start=65000), None, sagittal, codes=(0, 2))
coronal = np.array([[-0.5, 0, 0, 60], [0, 0, 2.0, -80], [0, 0.6, 0, -90], [0, 0, 0, 1.0]])
volume("coronal.nii.gz", numbers("i1", start=-30), coronal, coronal)
metres = turned((5, 5, 5), (0.001, 0.002, 0.003), (0.01, 0.02, 0.03))
volume("second.nii", numbers("f8", step=1e-3), metres, metres, cls=nib.Nifti2Image, units=("meter", "msec"))
volume("second-swapped.nii", numbers("i4", start=-70000, step=1000), usual, usual, cls=nib.Nifti2Image,
       endian=">", scale=(2.5e-7, 1.25))
volume("times.nii.gz", numbers("<i2", SHAPE + (4,)), usual, usual, tr=2.25)
volume("pair.hdr", numbers("<u4", start=3000000000), usual, None, cls=nib.Nifti1Pair)
volume("long.nii", numbers("i8", start=-5, step=10**9), usual, usual)
other = turned((3, 0, 0), (0.9, 1.1, 2.5), (-31, -44, -25))
volume("two-places.nii", numbers("<i2"), usual, other, codes=(1, 4))
leaning = usual.copy()
leaning[1, 2] = 0.8
volume("leaning.nii", numbers("<i2"), None, leaning, codes=(0, 2))
sheared = usual.copy()
sheared[0, 1] = 0.2
volume("sheared.nii", numbers("<i2"), None, sheared, codes=(0, 2))
rgb = np.zeros(SHAPE, dtype=[("R", "u1"), ("G", "u1"), ("B", "u1")])
for i, c in enumerate("RGB"):
    rgb[c] = numbers("u1", start=1 + 60 * i)
volume("colours.nii", rgb, usual, usual)
volume("nothing.nii", numbers("<i2"), zooms=(0.9, 1.1, 2.5), units=("unknown", "unknown"))
# What another program says about no position is of no use: the file has none.


def picture(name, image=None, arrays=None, near=0, **how):
    """`arrays`: what every page looks like, else what Pillow says."""
    if image is not None:
        image.save(here / name, **how)
    if arrays is None:
        with Image.open(here / name) as back:
            back.load()
            back = ImageOps.exif_transpose(back)
            arrays = [np.asarray(back)]
    expected["pictures"][name] = [
        {"shape": list(np.shape(a)), "near": near, "values": np.asarray(a).flatten().tolist()} for a in arrays
    ]


y, x = np.mgrid[0:18, 0:26]
grey = (x * 9 + y).astype("u1")
colour = np.stack([x * 9, y * 13, 255 - x * 5 - y * 3], axis=-1).astype("u1")
wide = (x * 2500 + y).astype("u2")
exif = Image.Exif()
picture("grey.jpg", Image.fromarray(grey), near=2, quality=95)
picture("colour.jpg", Image.fromarray(colour), near=6, quality=95, subsampling=0)
picture("progressive.jpg", Image.fromarray(colour), near=6, quality=95, subsampling=0, progressive=True)
for way in (2, 3, 4, 5, 6, 7, 8):
    exif[0x0112] = way
    picture(f"way-{way}.jpg", Image.fromarray(grey), near=2, quality=95, exif=exif)
Image.fromarray(colour).convert("CMYK").save(here / "cmyk.jpg", quality=95, subsampling=0)
with Image.open(here / "cmyk.jpg") as back:
    picture("cmyk.jpg", arrays=[np.asarray(back.convert("RGB"))], near=8)
picture("grey.png", Image.fromarray(grey))
picture("wide.png", Image.fromarray(wide))
picture("colour.png", Image.fromarray(colour))
Image.fromarray(grey > 100).save(here / "one-bit.png")
picture("one-bit.png", arrays=[(grey > 100) * 255])
index = Image.fromarray(colour).quantize(16)
index.save(here / "palette.png")
picture("palette.png", arrays=[np.asarray(index.convert("RGB"))])
alpha = np.dstack([colour, (y * 15).astype("u1")])
Image.fromarray(alpha).save(here / "transparent.png")
seen = Image.new("RGBA", (26, 18), (255, 255, 255, 255))
seen.alpha_composite(Image.fromarray(alpha))
picture("transparent.png", arrays=[np.asarray(seen.convert("RGB"))], near=1)


def tiff(name, pages, near=0, **how):
    with tifffile.TiffWriter(here / name, bigtiff=how.pop("bigtiff", False), byteorder=how.pop("order", "<")) as t:
        for page in pages:
            t.write(page, contiguous=False, metadata=None, **how)
    with tifffile.TiffFile(here / name) as t:
        picture(name, arrays=[p.asarray() for p in t.pages], near=near)


tiff("pages.tif", [grey, grey[:7, :9], wide, colour])
tiff("floats.tif", [(wide / 7).astype("f4"), wide.astype("f8") / 3])
tiff("signed.tif", [wide.astype("i4").astype("i2")], order=">")
tiff("big.tif", [wide.astype("u4") * 1000], bigtiff=True)
tiff("tiles.tif", [grey], tile=(16, 16))
tiff("planes.tif", [np.moveaxis(colour, -1, 0)], photometric="rgb", planarconfig="separate")
expected["pictures"]["planes.tif"][0] = {"shape": [18, 26, 3], "near": 0, "values": colour.flatten().tolist()}
for name, how in (("lzw", "tiff_lzw"), ("deflate", "tiff_adobe_deflate"), ("packbits", "packbits")):
    picture(f"{name}.tif", Image.fromarray(colour), compression=how)
picture("jpeg.tif", Image.fromarray(np.repeat(np.repeat(colour, 2, 0), 2, 1)), near=8, compression="jpeg", quality=95)
Image.fromarray(grey > 100).save(here / "fax.tif", compression="group4")
picture("fax.tif", arrays=[(grey > 100) * 255])
Image.fromarray(grey > 100).save(here / "white-is-0.tif", tiffinfo={262: 0})
with Image.open(here / "white-is-0.tif") as back:
    picture("white-is-0.tif", arrays=[np.asarray(back) * 255])
Image.fromarray(colour).convert("CMYK").save(here / "cmyk.tif")
picture("cmyk.tif", arrays=[colour], near=1)
picture("wide-colour.tif", arrays=[])
tifffile.imwrite(here / "wide-colour.tif", colour.astype("u2") * 257, photometric="rgb", metadata=None)
picture("wide-colour.tif", arrays=[colour])
with tifffile.TiffWriter(here / "small-version.tif") as t:
    t.write(grey, metadata=None, contiguous=False)
    t.write(grey[::2, ::2], metadata=None, subfiletype=1, contiguous=False)
picture("small-version.tif", arrays=[grey])
tifffile.imwrite(here / "lying.tif", grey, metadata=None, extratags=[(274, "H", 1, 6, True)])
picture("lying.tif", arrays=[np.rot90(grey, -1)])

for name, extra, seen in (("unassociated", "unassalpha", colour), ("associated", "assocalpha", colour), ("extra", "unspecified", None)):
    a = (y * 15).astype("u1")[..., None]
    stored = colour if seen is None or name == "unassociated" else (colour * (a / 255)).round().astype("u1")
    tifffile.imwrite(here / f"{name}.tif", np.concatenate([stored, a], -1), photometric="rgb", extrasamples=[extra], metadata=None)
    white = colour if seen is None else (colour * (a / 255) + 255 - a).round()
    picture(f"{name}.tif", arrays=[white], near=1)

(here / "expected.json").write_text(json.dumps(expected, separators=(",", ":")))
