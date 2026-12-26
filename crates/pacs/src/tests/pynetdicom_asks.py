"""Searches and fetches with pynetdicom, for the test in answer.rs."""

import sys

from pydicom.dataset import Dataset
from pynetdicom import AE, evt, build_role
from pynetdicom import sop_class as sop

port, target, base = sys.stdin.readline().split()
CLASSES = [sop.CTImageStorage, sop.MRImageStorage, sop.BasicTextSRStorage]


def short(uid):
    return str(uid).removeprefix(base + ".")


def keys(level, **more):
    ds = Dataset()
    ds.SpecificCharacterSet = "ISO_IR 192"
    ds.QueryRetrieveLevel = level
    for name, value in more.items():
        setattr(ds, name, value)
    return ds


def uid(end):
    return f"{base}.{end}"


got, origin, refuse = [], set(), set()


def on_store(event):
    ds = event.dataset
    ds.file_meta = event.file_meta
    if ds.SOPClassUID != sop.BasicTextSRStorage:
        assert len(ds.PixelData) == 128
    if short(ds.SOPInstanceUID) in refuse:
        return 0xA900
    got.append(short(ds.SOPInstanceUID))
    origin.add(event.request.MoveOriginatorApplicationEntityTitle)
    return 0


def associate(title, contexts, store=False):
    ae = AE(ae_title=title)
    for context in contexts:
        ae.add_requested_context(context)
    roles = []
    if store:
        for context in CLASSES:
            ae.add_requested_context(context)
            roles.append(build_role(context, scp_role=True))
    handlers = [(evt.EVT_C_STORE, on_store)]
    return ae.associate("127.0.0.1", int(port), ae_title="OURS", ext_neg=roles, evt_handlers=handlers)


ROOTS = {
    "study root": (
        sop.StudyRootQueryRetrieveInformationModelFind,
        sop.StudyRootQueryRetrieveInformationModelMove,
        sop.StudyRootQueryRetrieveInformationModelGet,
    ),
    "patient root": (
        sop.PatientRootQueryRetrieveInformationModelFind,
        sop.PatientRootQueryRetrieveInformationModelMove,
        sop.PatientRootQueryRetrieveInformationModelGet,
    ),
}
FIND, MOVE, GET = 0, 1, 2

assoc = associate("ASKER", [sop.Verification] + [r[i] for r in ROOTS.values() for i in (FIND, MOVE)])
assert assoc.is_established
print(f"echo {assoc.send_c_echo().Status:04X}")


def find(name, root, ds, tag):
    found, last = [], None
    for status, match in assoc.send_c_find(ds, ROOTS[root][FIND]):
        last = status.Status
        if match is not None:
            assert last == 0xFF00, hex(last)
            assert match.QueryRetrieveLevel == ds.QueryRetrieveLevel
            assert match.RetrieveAETitle == "OURS"
            found.append(short(match[tag].value))
    print(f"{name}: {' '.join(sorted(found))}, {last:04X}")


STUDY, SERIES, IMAGE = "StudyInstanceUID", "SeriesInstanceUID", "SOPInstanceUID"
one = {STUDY: uid(1)}
first = {**one, SERIES: uid("1.1")}
find("study root STUDY", "study root", keys("STUDY", StudyInstanceUID=""), STUDY)
find("study root STUDY Müller^Jörg", "study root", keys("STUDY", PatientName="Müller^Jörg", StudyInstanceUID=""), STUDY)
find("study root SERIES", "study root", keys("SERIES", **one, SeriesInstanceUID=""), SERIES)
find("study root IMAGE", "study root", keys("IMAGE", **first, SOPInstanceUID=""), IMAGE)
find("patient root PATIENT", "patient root", keys("PATIENT", PatientID=""), "PatientID")
find("patient root STUDY", "patient root", keys("STUDY", PatientID="ID1", StudyInstanceUID=""), STUDY)
find("patient root SERIES", "patient root", keys("SERIES", PatientID="ID1", **one, SeriesInstanceUID=""), SERIES)
find("patient root IMAGE", "patient root", keys("IMAGE", PatientID="ID1", **first, SOPInstanceUID=""), IMAGE)
find("series without a study", "study root", keys("SERIES", SeriesInstanceUID=""), SERIES)


def counts(status):
    done = status.NumberOfCompletedSuboperations
    return (
        f"{status.Status:04X} completed {done} failed {status.NumberOfFailedSuboperations}"
        f" warning {status.NumberOfWarningSuboperations}"
    )


def fetch(responses):
    status = identifier = None
    for status, identifier in responses:
        pass
    return status, identifier


# A node for what is moved.
node = AE(ae_title="ASKER")
for context in CLASSES:
    node.add_supported_context(context)
server = node.start_server(("127.0.0.1", int(target)), block=False, evt_handlers=[(evt.EVT_C_STORE, on_store)])


def move(name, root, ds):
    got.clear()
    origin.clear()
    status, _ = fetch(assoc.send_c_move(ds, "ASKER", ROOTS[root][MOVE]))
    by = " ".join(sorted(origin))
    print(f"{name}: {counts(status)}, by {by}, {' '.join(sorted(got))}")


move("study root move", "study root", keys("STUDY", **one))
move("patient root move", "patient root", keys("PATIENT", PatientID="ID1"))
move("patient root move of a name", "patient root", keys("PATIENT", PatientID="ID1", PatientName="Test^Patient1"))
move("patient root move of another name", "patient root", keys("PATIENT", PatientID="ID1", PatientName="Test"))
status, _ = fetch(assoc.send_c_move(keys("STUDY", **one), "ELSEWHERE", ROOTS["study root"][MOVE]))
print(f"move elsewhere: {status.Status:04X}")
assoc.release()
server.shutdown()


def get(name, root, ds):
    got.clear()
    assoc = associate("ASKER", [ROOTS[root][GET]], store=True)
    assert assoc.is_established
    status, identifier = fetch(assoc.send_c_get(ds, ROOTS[root][GET]))
    text = f"{name}: {counts(status)}"
    if identifier is not None and "FailedSOPInstanceUIDList" in identifier:
        value = identifier.FailedSOPInstanceUIDList
        value = [value] if isinstance(value, str) else value
        text += ", failed " + " ".join(sorted(short(u) for u in value))
    elif got:
        text += f", {' '.join(sorted(got))}"
    print(text)
    assoc.release()


get("study root get", "study root", keys("SERIES", **first))
get("patient root get", "patient root", keys("IMAGE", PatientID="ID1", **first, SOPInstanceUID=uid("1.1.2")))
refuse.add("1.1.2")
get("get with a refusal", "study root", keys("SERIES", **first))
refuse.update(["1.1.1", "1.1.3"])
get("get all refused", "study root", keys("SERIES", **first))
refuse.clear()


def cancel(event):
    """Before the first object is even answered."""
    if not got:
        event.assoc.send_c_cancel(77, query_model=ROOTS["study root"][GET])
    return on_store(event)


assoc = associate("ASKER", [ROOTS["study root"][GET]], store=True)
got.clear()
assoc.unbind(evt.EVT_C_STORE, on_store)
assoc.bind(evt.EVT_C_STORE, cancel)
status, _ = fetch(assoc.send_c_get(keys("SERIES", **first), ROOTS["study root"][GET], msg_id=77))
print(f"cancelled get: {counts(status)}, {status.NumberOfRemainingSuboperations} left")
assoc.release()

assoc = associate("ASKER", [sop.Verification, sop.CTImageStorage])
accepted = [c.abstract_syntax for c in assoc.accepted_contexts]
print("store:", "accepted" if sop.CTImageStorage in accepted else "refused")
assoc.release()
assoc = associate("STRANGER", [sop.Verification, ROOTS["study root"][FIND]])
print("stranger:", "refused" if assoc.is_rejected else "let in")
