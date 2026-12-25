"""A DICOM printer of pynetdicom on this computer, for the test `another_printer_takes_a_film`.

It says its port, and after each film what pydicom reads of it. It takes only what the standard
wants to be there (PS3.4 H.4).
"""

import sys

import numpy as np
from pydicom.dataset import Dataset
from pydicom.uid import generate_uid
from pynetdicom import AE, evt
from pynetdicom.sop_class import (
    BasicColorPrintManagementMeta,
    BasicGrayscaleImageBox,
    BasicGrayscalePrintManagementMeta,
    PresentationLUT,
    PrintJob,
)

boxes, luts, films = {}, {}, {}


def create(event):
    asked, uid = event.attribute_list, event.request.AffectedSOPInstanceUID or generate_uid()
    kind = event.request.AffectedSOPClassUID.name
    if kind == "Presentation LUT SOP Class":
        luts[uid] = asked.PresentationLUTShape
    if kind == "Basic Film Box SOP Class":
        if asked.ImageDisplayFormat != "STANDARD\\1,1":
            return 0x0106, None
        # Must name the session it belongs to.
        assert asked.ReferencedFilmSessionSequence[0].ReferencedSOPInstanceUID
        box = Dataset()
        box.ReferencedSOPClassUID = BasicGrayscaleImageBox
        box.ReferencedSOPInstanceUID = generate_uid()
        films[uid] = (asked, box.ReferencedSOPInstanceUID)
        asked.ReferencedImageBoxSequence = [box]
    # pynetdicom takes the new UID from here.
    asked.AffectedSOPInstanceUID = uid
    return 0x0000, asked


def change(event):
    boxes[event.request.RequestedSOPInstanceUID] = event.modification_list
    return 0x0000, event.modification_list


def act(event):
    asked, box = films[event.request.RequestedSOPInstanceUID]
    given = boxes[box]
    image = given.BasicGrayscaleImageSequence[0]
    dots = np.frombuffer(image.PixelData, np.uint8)[: image.Rows * image.Columns]
    dots = dots.reshape(image.Rows, image.Columns)
    print(
        image.Columns,
        image.Rows,
        image.PhotometricInterpretation,
        given.get("RequestedImageSize"),
        luts[asked.ReferencedPresentationLUTSequence[0].ReferencedSOPInstanceUID],
        bool((dots == np.arange(image.Columns, dtype=np.uint8)).all()),
        flush=True,
    )
    job, answer = Dataset(), Dataset()
    job.ReferencedSOPClassUID = PrintJob
    job.ReferencedSOPInstanceUID = generate_uid()
    # pydicom has this name for (2120,0070). The standard wants (2100,0500) here.
    answer.ReferencedPrintJobSequence = [job]
    return 0x0000, answer


def get(event):
    known = Dataset()
    if event.request.RequestedSOPClassUID == PrintJob:
        known.ExecutionStatus = "DONE"
        known.ExecutionStatusInfo = "NORMAL"
    else:
        known.PrinterStatus = "NORMAL"
        known.PrinterStatusInfo = "NORMAL"
        known.Manufacturer = "pynetdicom"
    return 0x0000, known


ae = AE("PRINTER")
for uid in (BasicGrayscalePrintManagementMeta, BasicColorPrintManagementMeta, PresentationLUT, PrintJob):
    ae.add_supported_context(uid)
handlers = [
    (evt.EVT_N_CREATE, create),
    (evt.EVT_N_SET, change),
    (evt.EVT_N_ACTION, act),
    (evt.EVT_N_GET, get),
    (evt.EVT_N_DELETE, lambda event: 0x0000),
]
server = ae.start_server(("127.0.0.1", 0), block=False, evt_handlers=handlers)
print(server.server_address[1], flush=True)
# Until the test closes it.
sys.stdin.read()
server.shutdown()
