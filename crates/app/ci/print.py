"""Measures the lines in PDF files that the part "print" of the flow has made.

A second program opens them, so this does not trust what wrote them. Needs PyMuPDF and numpy.
"""

import sys
import time

import numpy
import pymupdf

DPI = 600
MM = 25.4 / DPI


def pixels(path):
    # The printer may still be writing.
    for attempt in range(60):
        try:
            document = pymupdf.open(path)
            page = document[0]
            break
        except Exception:
            if attempt == 59:
                raise
            time.sleep(1)
    print(f"{path}: {len(document)} page, {page.rect.width * 25.4 / 72:.1f} x "
          f"{page.rect.height * 25.4 / 72:.1f} mm")
    picture = page.get_pixmap(dpi=DPI, colorspace=pymupdf.csGRAY, alpha=False)
    rows = numpy.frombuffer(picture.samples, numpy.uint8)
    return rows.reshape(picture.height, picture.stride)[:, : picture.width]


def longest(line):
    """The longest run of set dots that ends within the line."""
    edges = numpy.flatnonzero(numpy.diff(line.astype(numpy.int8)))
    runs = [b - a for a, b in zip(edges, edges[1:]) if line[a + 1]]
    return max(runs, default=0) * MM


def check(what, mm, expected, tolerance):
    print(f"  {what}: {mm:.2f} mm")
    if abs(mm - expected) > tolerance:
        sys.exit(f"{what} should be {expected} mm")


for path in sys.argv[1:]:
    page = pixels(path)
    dark = page < 128
    # Rows and columns through the image are mostly black.
    rows = numpy.flatnonzero(dark.mean(axis=1) > 0.35)
    # Up to the first gap: the lines below the image are not a part of it.
    gaps = numpy.flatnonzero(numpy.diff(rows) > 1 / MM)
    rows = rows[: gaps[0] + 1] if len(gaps) else rows
    columns = numpy.flatnonzero(dark[rows[0] : rows[-1]].mean(axis=0) > 0.35)
    # Without the thin grey edge around the image.
    edge = round(1 / MM)
    image = ~dark[rows[0] + edge : rows[-1] - edge, columns[0] + edge : columns[-1] - edge]
    check("line across", max(longest(r) for r in image[::4]), 100, 0.2)
    check("line down", max(longest(c) for c in image.T[::4]), 100, 0.2)
    below = dark[rows[-1] + 20 :]
    check("control line", max(longest(r) for r in below), 50, 0.2)
