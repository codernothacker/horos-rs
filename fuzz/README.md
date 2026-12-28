# Fuzz tests

They give damaged and strange data to everything that reads files or answers from the
network, and look for panics, memory errors, hangs and too much memory. All of it is our own
code, in one process or over loopback. `.github/workflows/security.yml` is to run each target
for five minutes a week, with `cargo deny` (`../deny.toml`) and `privacy/` beside it.

    ./run.sh build                      # all but `settings`, which needs the whole program
    ./run.sh build settings
    ./run.sh seeds                      # made-up files to start from
    ./run.sh fuzz codecs 300
    ./run.sh repeat codecs FILE         # a file that was found

It takes the normal, pinned compiler and clang. Not `cargo fuzz`: that needs a nightly
compiler, only for the address sanitizer in Rust code. libFuzzer itself and the counters of
what was reached work with the stable one. The address sanitizer watches the C and C++ code
(libjpeg-turbo, CharLS, SQLite) and all memory that is allocated, but no accesses by Rust
code. We have next to no `unsafe` Rust, so little is lost.

This folder is a workspace of its own, so the normal build knows nothing of it. Its
`Cargo.lock` has the versions of the main one; after a change there, `./run.sh sync`.

## Targets

| Target | What it reads |
| --- | --- |
| `bounded` | data sets of all encodings, and deflated ones |
| `dicom_file` | files: header, frames, all codecs |
| `codecs` | compressed frames, with a header that fits them |
| `attributes` | overlays, tables, text, values of all kinds |
| `documents` | structured reports of other programs as text |
| `transcode` | images that are converted before they are sent |
| `net_server` | an association with the SCP, from the first byte |
| `net_answers` | searches and retrieves of other nodes, and what is searched for |
| `net_client` | answers of an archive to echo, find, get, move and store |
| `web` | requests to the web server: names, headers, cookies, conditions, bodies |
| `library_import` | import into a library, thumbnails, received files |
| `deid` | de-identification; no name may be left in the result |
| `roi_archive` | ROIs of Horos and OsiriX (`typedstream`, property lists) |
| `roi_read` | stored ROIs: SR, presentation states, segmentations |
| `nodes` | files with a list of nodes |
| `structures` | contours of RT Structure Sets, and which images they go onto |
| `albums` | files with albums: property lists in both forms, and the rules of smart albums |
| `roi_xml` | ROIs as XML, as Horos exports them |
| `fetch_http`, `fetch_zip` | the import from a web address: what is typed, the answers of servers, zip files |
| `settings` | session, settings, filters and the other files of the program |
| `plugin` | plug-ins: the package, its manifest, the module while it runs, its result |
| `video_ts`, `video_ps`, `video_bare` | films: the pictures in transport streams, program streams and without a container, and the MP4 file that Windows gets. Films that are MP4 files go to Windows as they are, so there is no reader of ours |
| `nifti` | NIfTI volumes: both versions, both byte orders, also in gzip, and the DICOM files made of them |
| `pictures` | JPEG, PNG, TIFF and PDF files, and the DICOM files made of them |
| `media` | DICOMDIR; no file outside of the disc may come back |

An input has 2 GB of memory, a stack of 2 MB and 10 seconds. A panic counts even where the
program would catch it. `KNOWN` in `src/lib.rs` has the panics that are reported and not
repaired yet; `FUZZ_KNOWN=1` counts them all the same.

## Findings

`findings/` has the smallest input for each fault, `NUMBER-TARGET-WHAT`. They are made from
the seeds. **Never put a file there that comes from a real image**, also not a part of one:
what is found with `SEED_CORPUS` stays in `target/`.

| | Fault | State |
| --- | --- | --- |
| 1 | JPEG-LS data that ends without a marker keeps CharLS busy for ten seconds a frame (`read_high_bits` in `decoder_strategy.h`) | repaired in `jpeg_ls` in `crates/dicom-core/src/codec.rs`; 3 ms now |
| 2 | A damaged length that puts the patient's name into the value of an element before it, and the name stays in the de-identified copy: in a number, or with Retain Device Identity in the text about the device. | repaired in `crates/deid/src/known.rs` |
| 3 | A deflated file of 1 MB becomes 1 GB in memory, for a moment twice, and the import reads four files at once. Made by hand, no file here | repaired in `crates/dicom-core/src/bounded.rs`: this file is refused, and small ones end at 256 MB |
| 4 | When the database of the library cannot be opened, the error holds the whole path. `privacy.ps1` shows it | repaired: `Error::Database` has only the code |
| 5 | A damaged `library.sqlite-wal` is taken for an empty one, so the library opens without its studies and says nothing. The main file stays nearly empty, as `db` is closed before `reader`, which may only read. By hand | repaired in `crates/library`: a damaged log is noticed |
| 6 | A sequence header of MPEG-2 that is too short ends in an index out of range. The program catches it on the thread of the film and says that the decoder failed, but the reason is wrong | repaired in `crates/video/src/units.rs`: refused as damaged |
| 7 | A TIFF file of 207 bytes with 4 294 967 278 rows and three planes: the library `tiff` 0.11.3 counts the strips in 32 bits and panics, or without overflow checks has a wrong number | caught by `guarded` in `crates/formats`, and a wrong number ends at the limit for the size: the file is refused as damaged or too large. In `KNOWN` until there is a newer library |
| 8 | A TIFF file of 236 bytes whose second page has a field of 67 108 864 bytes: the library `tiff` makes 2 GB of them, as it uses the limit for pictures for the fields | repaired in `crates/formats/src/tiffs.rs`: fields have a limit of their own, 64 MB in memory |

When one is repaired: remove it from `KNOWN`, and say so here.

## Runs

On 24 December 2026 on GitHub (Linux), 20 minutes each, from the made-up files only. No
target found a fault.

| Target | Inputs | Coverage at the start, at the end |
| --- | --- | --- |
| `bounded` | 15 089 011 | 747, 1951 |
| `attributes` | 19 332 223 | 1784, 3992 |
| `settings` | 7 357 241 | 959, 2846 |
| `dicom_file` | 5 801 548 | 4977, 9315 |
| `roi_read` | 5 793 638 | 3347, 7081 |
| `roi_archive` | 3 965 430 | 801, 1278 |
| `media` | 3 784 442 | 1427, 3276 |
| `net_client` | 3 675 452 | 3554, 4956 |
| `codecs` | 2 444 129 | 4410, 7956 |
| `transcode` | 1 883 842 | 4865, 8602 |
| `deid` | 1 525 134 | 3060, 5260 |
| `library_import` | 471 174 | 7340, 12009 |
| `net_server` | 447 302 | 3967, 6123 |

With real images as well, which are not here, on an M4 the same day: `dicom_file` 22 261
inputs in 18 minutes with JPEG-LS files; `transcode` 8 410 and `library_import` 2 796 in two
minutes without them.

## Patient data in logs

`privacy/privacy.ps1` runs the viewer on Windows with patients, folders and UIDs that are
unusual words. `privacy/privacy.sh` does the
same on macOS, but cannot see the titles. Then `privacy/check.py` looks for the words in the output, the report, the
titles of the windows, the notes of Windows about crashes, and all files that were written
meanwhile to the temporary folder and the folders for the data of programs. Left out are the
library, `pacs.sqlite`, and pictures.
