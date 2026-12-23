#!/usr/bin/env python3
"""Check de-identified copies with pydicom.

Usage: check_deid.py SOURCE_FOLDER COPY_FOLDER [chapter_E.html]

The copies come from `VIEWER_CORPUS=... VIEWER_DEID_OUT=COPY_FOLDER cargo test
-p viewer-deid --test corpus`, made with the default profile. With the page of
PS3.15 Annex E the attributes are also checked against Table E.1-1.
"""

import html
import re
import sys
import warnings
from pathlib import Path

import pydicom
from pydicom.datadict import dictionary_has_tag
from pydicom.uid import UID

warnings.simplefilter("ignore")
TEXT = {"AE", "LO", "LT", "PN", "SH", "ST", "UC", "UR", "UT"}
CODES = {0x00080100, 0x00080102, 0x00080103, 0x00080104, 0x00080119}
DUMMIES = {"", "REMOVED", "about:blank", "99DEID"}
UNITS = {("RescaleType", "HU"), ("RescaleType", "US"), ("ModalityLUTType", "US"), ("ImagedNucleus", "1H")}
PIXELS = {0x7FE00008, 0x7FE00009, 0x7FE00010}


def read_table(path):
    page = Path(path).read_text(encoding="utf-8")
    actions = {}
    for row in re.findall(r"<tr[^>]*>(.*?)</tr>", page, re.S):
        cells = [
            re.sub(r"\s+", " ", html.unescape(re.sub(r"<[^>]+>", " ", c))).replace("\u200b", "").strip()
            for c in re.findall(r"<td[^>]*>(.*?)</td>", row, re.S)
        ]
        if len(cells) == 15 and (m := re.fullmatch(r"\((\w{4}),(\w{4})\)", cells[1])):
            if "x" not in m[1]:
                actions[int(m[1] + m[2], 16)] = cells[4]
    assert len(actions) > 600
    return actions


def values(element):
    v = element.value
    if v is None:
        return []
    return [str(x) for x in v] if element.VM > 1 else [str(v)]


def check(source, copy, actions):
    new = pydicom.dcmread(copy)
    old = pydicom.dcmread(source, force=True)
    problems = []
    meta = new.file_meta
    if copy.read_bytes()[:128] != bytes(128):
        problems.append("preamble")
    if meta.MediaStorageSOPInstanceUID != new.SOPInstanceUID or meta.MediaStorageSOPClassUID != new.SOPClassUID:
        problems.append("file meta does not match")
    if set(meta.keys()) != {0x00020000 + e for e in (0, 1, 2, 3, 0x10, 0x12, 0x13)}:
        problems.append("file meta elements")
    if "TransferSyntaxUID" in getattr(old, "file_meta", {}) and meta.TransferSyntaxUID != old.file_meta.TransferSyntaxUID:
        problems.append("transfer syntax")
    if new.PatientIdentityRemoved != "YES" or new.DeidentificationMethodCodeSequence[0].CodeValue != "113100":
        problems.append("de-identification method")
    own = {"DeidentificationMethod", "DeidentificationMethodCodeSequence"}
    for element in new.iterall():
        tag = int(element.tag)
        if element.tag.is_private or not dictionary_has_tag(element.tag):
            problems.append(f"{element.tag} is private or unknown")
        if element.keyword in own or tag in CODES:
            continue
        found = values(element)
        if element.VR in TEXT:
            for v in found:
                safe = v in DUMMIES or v.startswith("DEID-") or re.fullmatch(r"\d{1,3}", v) or (element.keyword, v) in UNITS
                if not safe:
                    problems.append(f"{element.tag} {element.keyword} text of length {len(v)}: {v!r}")
        if element.VR in {"DA", "DT", "TM"}:
            if any(v and not re.fullmatch(r"19000101(000000)?|000000", v) for v in found):
                problems.append(f"{element.tag} {element.keyword} has a date or time")
        action = actions.get(tag)
        if action == "X":
            problems.append(f"{element.tag} {element.keyword} must be removed")
        if action == "U" and any(v and not v.startswith(("2.25.", "1.2.840.10008.")) for v in found):
            problems.append(f"{element.tag} {element.keyword} has an old UID")
        if element.VR == "UI" and any(v and not UID(v).is_valid for v in found):
            problems.append(f"{element.tag} {element.keyword} is not a valid UID")
    for tag in PIXELS:
        if tag in old:
            a, b = old[tag].value, (new[tag].value if tag in new else None)
            if b is None or a != b and a + b"\0" != b:
                problems.append("pixel data differs")
    # Names and IDs of the source, in the encoded bytes of the copy.
    raw = copy.read_bytes()
    for tag in PIXELS:
        if tag in new and new[tag].value:
            raw = raw.replace(new[tag].value, b"")
    for element in old.iterall():
        if element.VR == "PN" or element.keyword in {"PatientID", "AccessionNumber", "InstitutionName"}:
            for v in values(element):
                for encoding in ("utf-8", "latin-1"):
                    needle = v.encode(encoding, "ignore")
                    if len(needle) > 4 and needle in raw:
                        problems.append(f"value of {element.tag} is still in the file")
    for element in old.iterall():
        if element.VR == "UI" and actions.get(int(element.tag)) == "U":
            for v in values(element):
                if len(v) > 8 and not v.startswith("1.2.840.10008.") and v.encode() in raw:
                    problems.append(f"UID of {element.tag} is still in the file")
    return sorted(set(problems))


def main():
    source, copies = Path(sys.argv[1]), Path(sys.argv[2])
    actions = read_table(sys.argv[3]) if len(sys.argv) > 3 else {}
    count = bad = 0
    for copy in sorted(p for p in copies.rglob("*") if p.is_file()):
        name = copy.relative_to(copies)
        try:
            problems = check(source / name, copy, actions)
        except Exception as e:  # noqa: BLE001: report and go on
            problems = [f"{type(e).__name__}: {e}"]
        count += 1
        if problems:
            bad += 1
            print(name, *problems[:12], sep="\n    ")
    print(f"{count} copies checked, {bad} with problems, {len(actions)} table rows used")
    return 1 if bad or not count else 0


if __name__ == "__main__":
    sys.exit(main())
