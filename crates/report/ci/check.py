"""Reads the reports that the tests have written with pydicom. Run with: check.py FOLDER"""

import sys
from pathlib import Path

import pydicom

folder = Path(sys.argv[1])
pdf = (folder / "report.pdf").read_bytes()
first = pydicom.dcmread(folder / "report.dcm")
assert first.file_meta.MediaStorageSOPClassUID == pydicom.uid.EncapsulatedPDFStorage
assert first.EncapsulatedDocument[: first.EncapsulatedDocumentLength] == pdf
assert len(first.EncapsulatedDocument) - len(pdf) in (0, 1)
assert first.MIMETypeOfEncapsulatedDocument == "application/pdf"
assert str(first.PatientName) == "Example^Ann=例^安"
assert (first.VerificationFlag, first.BurnedInAnnotation) == ("UNVERIFIED", "YES")
assert first.SourceInstanceSequence[0].ReferencedSOPInstanceUID == "1.2.3"
assert first.Manufacturer == "Example  Maker"

third = pydicom.dcmread(folder / "version-3.dcm")
study = third.PredecessorDocumentsSequence[0]
assert study.StudyInstanceUID == third.StudyInstanceUID == first.StudyInstanceUID
assert len(study.ReferencedSeriesSequence) == 2
print(first)
