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
| `transcode` | images that are converted before they are sent |
| `net_server` | an association with the SCP, from the first byte |
| `net_client` | answers of an archive to echo, find, get, move and store |
| `library_import` | import into a library, thumbnails, received files |
| `deid` | de-identification; no name may be left in the result |
| `roi_archive` | ROIs of Horos and OsiriX (`typedstream`, property lists) |
| `roi_read` | stored ROIs: SR, presentation states, segmentations |
| `settings` | session, settings, filters and the other files of the program |
| `media` | DICOMDIR; no file outside of the disc may come back. Not in the build before `crates/media` is on main, see `targets/media.rs` |

An input has 2 GB of memory, a stack of 2 MB and 10 seconds. A panic counts even where the
program would catch it. `KNOWN` in `src/lib.rs` has the panics that are reported and not
repaired yet, `left_out` the files; `FUZZ_KNOWN=1` tries them all the same.

## Findings

`findings/` has the smallest input for each fault, `NUMBER-TARGET-WHAT`. They are made from
the seeds. **Never put a file there that comes from a real image**, also not a part of one:
what is found with `SEED_CORPUS` stays in `target/`.

| | Fault | State |
| --- | --- | --- |
| 1 | JPEG-LS data that ends without a marker keeps CharLS busy for ten seconds a frame (`read_high_bits` in `decoder_strategy.h`) | open, `jpeg_ls` in `crates/dicom-core/src/codec.rs` |
| 2 | A damaged length that puts the patient's name into the value of an element before it, and the name stays in the de-identified copy: in a number, or with Retain Device Identity in the text about the device. The name is not known then, and nobody checks how long a value may be | open, `check` in `crates/deid/src/clean.rs` |
| 3 | A deflated file of 1 MB becomes 1 GB in memory, for a moment twice, and the import reads four files at once. Made by hand, no file here | open, `MAX_INFLATED` in `crates/dicom-core/src/bounded.rs` and `load` in `file.rs` |
| 4 | When the database of the library cannot be opened, the error holds the whole path. `privacy.ps1` shows it | open, `Error::Database` in `crates/library/src/error.rs` |
| 5 | A damaged `library.sqlite-wal` is taken for an empty one, so the library opens without its studies and says nothing. The main file stays nearly empty, as `db` is closed before `reader`, which may only read. By hand | open, `Inner` in `crates/library/src/inner.rs` |

When one is repaired: remove it from `KNOWN` or `left_out`, and say so here.

## Runs

On 24 December 2026 on an M4, two minutes each. The last three began with real images as
well, which are not here.

| Target | Inputs | Coverage at the start, at the end |
| --- | --- | --- |
| `bounded` | 2 358 304 | 1295, 1778 |
| `codecs` | 297 821 | 4729, 6936 |
| `attributes` | 1 090 449 | 2030, 3218 |
| `net_server` | 6 695 | 4427, 4876 |
| `net_client` | 223 948 | 4040, 4443 |
| `deid` | 274 978 | 4426, 4568 |
| `roi_archive` | 625 561 | 1033, 1221 |
| `roi_read` | 186 659 | 4608, 5462 |
| `settings` | 156 831 | 857, 1927 |
| `media`, with branch med1 | 132 924 | 1427, 2524 |
| `dicom_file` | 5 693 | 7290, 7677 |
| `transcode` | 8 410 | 7191, 7606 |
| `library_import` | 2 796 | 10900, 11366 |

## Patient data in logs

`privacy/privacy.ps1` runs the viewer on Windows with patients, folders and UIDs that are
unusual words. `privacy/privacy.sh` does the
same on macOS, but cannot see the titles. Then `privacy/check.py` looks for the words in the output, the report, the
titles of the windows, the notes of Windows about crashes, and all files that were written
meanwhile to the temporary folder and the folders for the data of programs. Left out are the
library, `pacs.sqlite`, and pictures.
