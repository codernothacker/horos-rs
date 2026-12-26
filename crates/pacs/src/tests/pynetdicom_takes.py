"""A node of pynetdicom that is sent to and searched. Reads "port objects" from the input, says
what it was asked and how the objects came, and ends after these objects and one search."""

import threading

from pydicom.dataset import Dataset
from pydicom.uid import ExplicitVRLittleEndian, ImplicitVRLittleEndian, JPEG2000Lossless
from pynetdicom import AE, evt
from pynetdicom.sop_class import (
    BasicTextSRStorage,
    CTImageStorage,
    StudyRootQueryRetrieveInformationModelFind as Find,
)

port, objects = (int(word) for word in input().split())
came = []
searched = threading.Event()
stored = threading.Event()


def store(event):
    data = event.dataset
    came.append(f"{data.SOPInstanceUID} {event.context.transfer_syntax}")
    if len(came) == objects:
        stored.set()
    return 0x0000


def find(event):
    asked = event.identifier
    name = asked.PatientName
    print(asked.get("SpecificCharacterSet"), name.original_string.hex(), name, flush=True)
    searched.set()
    answer = Dataset()
    answer.QueryRetrieveLevel = "STUDY"
    answer.StudyInstanceUID = "2.25.1"
    # As a node that forgets to say how it writes.
    answer.add_new(0x00100010, "UN", "Иванов^Пётр".encode("iso8859_5") + b" ")
    yield 0xFF00, answer


node = AE("TAKER")
node.add_supported_context(CTImageStorage, [JPEG2000Lossless, ExplicitVRLittleEndian])
node.add_supported_context(BasicTextSRStorage, ImplicitVRLittleEndian)
node.add_supported_context(Find, ImplicitVRLittleEndian)
server = node.start_server(
    ("127.0.0.1", port),
    block=False,
    evt_handlers=[(evt.EVT_C_STORE, store), (evt.EVT_C_FIND, find)],
)
print("ready", flush=True)
stored.wait(60)
searched.wait(60)
print("\n".join(sorted(came)), flush=True)
server.shutdown()
