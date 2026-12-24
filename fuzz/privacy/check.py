"""Looks for patient data where the viewer must not leave any.

    check.py mark FOLDER...                   puts unusual words in made-up DICOM files
    check.py search START --library L PLACE...  looks for them in all that was written
                                              since the file START was made

Used by privacy.ps1. The words are as long as those that they replace, so the files stay
valid. Needs only Python."""

import argparse
import pathlib
import re
import sys

# Of crates/app/examples/make_test_data. The ids of the parts "pacs" and "mpr" stay, as the first are fixed in
# crates/app/src/flow/pacs.rs. They are looked for as they are.
CHANGES = [
    (b"Example^", b"Qzwname^"),
    (b"EX-0", b"QZI0"),
    (b"Chest", b"Qzwde"),
    (b"Head", b"Qzwd"),
]
# Without regard to capitals, in UTF-8 and UTF-16.
WORDS = {
    "name": r"qzwname",
    "id": r"qzi0\d\d\d|ex-[23]0\d\d",
    "description": r"qzwd",
    # The root of all identifiers of the made-up images.
    "uid": r"301794261948172",
    "folder": r"qzwfolder",
}
# These are for patient data. The pictures of the flow are not text.
EXEMPT = re.compile(r"\.png$|^dcmqrscp|^storescu|^pacs\.sqlite", re.IGNORECASE)


def mark(folders):
    count = 0
    for folder in folders:
        for file in pathlib.Path(folder).rglob("*"):
            if file.is_file():
                old = data = file.read_bytes()
                for before, after in CHANGES:
                    assert len(before) == len(after)
                    data = data.replace(before, after)
                if data != old:
                    file.write_bytes(data)
                    count += 1
    print(f"{count} files marked")
    return count > 0


def find(data):
    """What kinds of words are in there, each with the text around the first."""
    texts = [data.decode("latin-1")]
    texts += [data[start:].decode("utf-16-le", "ignore") for start in (0, 1)]
    found = {}
    for kind, word in WORDS.items():
        for text in texts:
            hit = re.search(word, text, re.IGNORECASE)
            if hit:
                around = text[max(0, hit.start() - 80) : hit.end() + 80]
                found[kind] = ascii(around)
                break
    return found


def files(places, since, without):
    for place in places:
        place = pathlib.Path(place)
        for file in [place] if place.is_file() else place.rglob("*"):
            try:
                if file.is_file() and file.stat().st_mtime >= since:
                    path = file.resolve()
                    if not any(path.is_relative_to(w) for w in without):
                        yield file
            except OSError:
                pass  # deleted meanwhile, or not ours


def search(start, library, exempt, places):
    since = pathlib.Path(start).stat().st_mtime
    # If nothing is found where everything has to be, the search is worthless.
    seen = set()
    for file in pathlib.Path(library).rglob("*"):
        if file.is_file():
            seen |= find(file.read_bytes()).keys()
    missing = {"name", "id", "uid"} - seen
    if missing:
        print(f"the library does not hold the words for: {', '.join(sorted(missing))}")
        return False
    without = [pathlib.Path(p).resolve() for p in [library, *exempt]]
    count = faults = unread = 0
    for file in files(places, since, without):
        for kind in find(str(file).encode()):
            if kind != "folder":
                print(f"FOUND {kind} in the name of {file}")
                faults += 1
        if EXEMPT.search(file.name):
            continue
        try:
            data = file.read_bytes()
        except OSError:
            unread += 1
            continue
        count += 1
        for kind, around in find(data).items():
            print(f"FOUND {kind} in {file}: {around}")
            faults += 1
    print(f"{count} files searched, {unread} could not be read, {faults} faults")
    return count > 0 and faults == 0


def main():
    parser = argparse.ArgumentParser()
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("mark").add_argument("folders", nargs="+")
    c = commands.add_parser("search")
    c.add_argument("start")
    c.add_argument("--library", required=True)
    c.add_argument("--exempt", action="append", default=[])
    c.add_argument("places", nargs="+")
    a = parser.parse_args()
    if a.command == "mark":
        return mark(a.folders)
    return search(a.start, a.library, a.exempt, a.places)


if __name__ == "__main__":
    sys.exit(0 if main() else 1)
