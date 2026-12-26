"""Brings files to the web server of the viewer with a real browser, as a guest who may do so.

    upload.py ADDRESS NAME PASSWORD PICTURES

Called by the flow part "serve" while the viewer runs. The files are made here with pydicom.
PICTURES is the beginning of the names of the pictures.
"""

import faulthandler
import os
import sys
import tempfile
from pathlib import Path

import pydicom
from playwright.sync_api import expect, sync_playwright
from pydicom.dataset import FileMetaDataset
from pydicom.uid import CTImageStorage, ExplicitVRLittleEndian

ADDRESS, NAME, PASSWORD, PICTURES = sys.argv[1:]
STUDY = "2.25.301794261948172.9001"


def made(folder):
    """Three slices of a study that the library does not have, and a text."""
    out = []
    for i in range(1, 4):
        d = pydicom.Dataset()
        d.SOPClassUID, d.SOPInstanceUID = CTImageStorage, f"{STUDY}.1.{i}"
        d.StudyInstanceUID, d.SeriesInstanceUID = STUDY, f"{STUDY}.1"
        d.PatientName, d.PatientID, d.StudyDate = "Example^Brought", "EX-9001", "20260703"
        d.StudyDescription, d.Modality, d.SeriesNumber, d.InstanceNumber = "From a guest", "CT", 1, i
        d.ImagePositionPatient, d.ImageOrientationPatient = [0, 0, i], [1, 0, 0, 0, 1, 0]
        d.PixelSpacing, d.RescaleSlope, d.RescaleIntercept = [1, 1], 1, -1024
        d.Rows = d.Columns = 64
        d.SamplesPerPixel, d.PhotometricInterpretation, d.PixelRepresentation = 1, "MONOCHROME2", 0
        d.BitsAllocated, d.BitsStored, d.HighBit = 16, 16, 15
        d.PixelData = b"".join((900 + 20 * ((x + y + i) % 16)).to_bytes(2, "little") for y in range(64) for x in range(64))
        d.file_meta = FileMetaDataset()
        d.file_meta.TransferSyntaxUID = ExplicitVRLittleEndian
        path = folder / f"{i}.dcm"
        d.save_as(path, enforce_file_format=True)
        out.append(path)
    text = folder / "notes.txt"
    text.write_text("no image\n" * 50)
    return [*out, text]


faulthandler.dump_traceback_later(200, exit=True)
with tempfile.TemporaryDirectory() as folder, sync_playwright() as play:
    files = made(Path(folder))
    browser = play.chromium.launch(channel=os.environ.get("VIEWER_WEB_BROWSER", "msedge") or None)
    page = browser.new_context().new_page()
    wrong, elsewhere = [], []
    page.on("pageerror", lambda e: wrong.append(str(e)))
    page.on("console", lambda m: wrong.append(m.text) if m.type == "error" and "422" not in m.text else None)
    page.on("request", lambda r: None if r.url.startswith((ADDRESS, "blob:", "data:")) else elsewhere.append(r.url))

    def shoot(name):
        for width in [1000, 1600]:
            page.set_viewport_size({"width": width, "height": 640 if width < 1500 else 1000})
            page.wait_for_timeout(300)
            page.screenshot(path=f"{PICTURES}-{name}-{width}.png")

    page.goto(ADDRESS)
    page.fill("#name", NAME)
    page.fill("#password", PASSWORD)
    page.click("#login-form button")
    # Nothing but the study that is shared.
    expect(page.locator("#rows tr")).to_have_count(1)
    shoot("shared")
    said = page.locator("#adding-text")
    page.set_input_files("#files", files)
    expect(said).to_contain_text("3 files stored.", timeout=60_000)
    expect(said).to_contain_text("1 file not stored: this is no DICOM file that can be taken.")
    expect(said).to_contain_text("after somebody at the library has shared them")
    expect(page.locator("#adding-stop")).to_be_hidden()
    expect(page.locator("#rows tr")).to_have_count(1)
    shoot("brought")
    # Dropped on the page instead of chosen.
    page.evaluate("""async (bytes) => {
      const all = new DataTransfer();
      all.items.add(new File([new Uint8Array(bytes)], "1.dcm"));
      const send = (kind) => document.dispatchEvent(
        new DragEvent(kind, { dataTransfer: all, bubbles: true, cancelable: true }));
      send("dragover");
      send("drop");
    }""", list(files[0].read_bytes()))
    expect(said).to_contain_text("In the library already: 1 of them.", timeout=60_000)
    page.click("#logout")
    page.wait_for_selector("#login:not([hidden])")
    assert "stored" not in page.inner_text("body") and page.locator("#rows tr").count() == 0
    assert not wrong, wrong
    assert not elsewhere, elsewhere
    browser.close()
print("the guest has seen one study and brought three files")
