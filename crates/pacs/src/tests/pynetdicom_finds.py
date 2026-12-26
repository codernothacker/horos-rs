"""An archive of pynetdicom with two studies. It knows the physician and the comments and ignores
the institution, as the standard allows. Reads the port, and ends after one search."""

import fnmatch
import threading

from pydicom.dataset import Dataset
from pydicom.uid import ImplicitVRLittleEndian
from pynetdicom import AE, evt
from pynetdicom.sop_class import StudyRootQueryRetrieveInformationModelFind as Find

STUDIES = [
    ("2.25.1", "Kumar^Asha", "19700131", "seen by Dr. X", "Clinic A"),
    ("2.25.2", "Weber^Uwe", "19700131", "seen by nobody", "Clinic B"),
]
done = threading.Event()


def fits(wanted, value):
    return not wanted or fnmatch.fnmatchcase(value.lower(), str(wanted).lower())


def find(event):
    asked = event.identifier
    names = ("ReferringPhysicianName", "PatientBirthDate", "StudyComments", "InstitutionName")
    print(*(f"{name}={asked.get(name, '-')}" for name in names), sep="|", flush=True)
    for uid, physician, born, comments, institution in STUDIES:
        start, _, end = str(asked.get("PatientBirthDate", "")).partition("-")
        if (
            fits(asked.get("ReferringPhysicianName"), physician)
            and fits(asked.get("StudyComments"), comments)
            and (not end or start <= born <= end)
        ):
            answer = Dataset()
            answer.QueryRetrieveLevel = "STUDY"
            answer.StudyInstanceUID = uid
            answer.ReferringPhysicianName = physician
            answer.PatientBirthDate = born
            answer.StudyComments = comments
            yield 0xFF00, answer
    done.set()


node = AE("FINDER")
node.add_supported_context(Find, ImplicitVRLittleEndian)
server = node.start_server(
    ("127.0.0.1", int(input())), block=False, evt_handlers=[(evt.EVT_C_FIND, find)]
)
print("ready", flush=True)
done.wait(60)
server.shutdown()
