# Writing a plug-in

Horos can be extended with plug-ins. Those are bundles for macOS, written in Objective-C, and
**cannot run in this program**, which is made for Windows. Here a plug-in is a
[WebAssembly](https://webassembly.org) module in a closed room: it computes with what the program
gives it, and it has no files, no network, no clock and no other programs. The kinds are those of
Horos: Image Filters, ROI Tools, Database and Others.

This folder has three examples. None of them is part of the installed program.

| Folder          | Kind          | What it shows                                                    |
|-----------------|---------------|------------------------------------------------------------------|
| `median-filter` | Image Filters | Changes images; works on several of them at once; a preview      |
| `roi-threshold` | ROI Tools     | Reads the pixels of an ROI; gives a table and a brush            |
| `series-table`  | Database      | Goes through a whole study; gives a table                        |

## Making and installing one

You need [Rust](https://rustup.rs) and this repository. From its main folder:

    cargo run -p viewer-plugin --example pack_plugin -- plugins/median-filter median-filter.vplug

This builds the module, checks it exactly as the program does at installation, and writes the file.
In the program: Plugins > Plugins Manager > Install from a file. The program never downloads
plug-ins, and nobody but their authors has checked them.

The file is a zip file with `plugin.json`, `module.wasm`, and if you like `LICENSE.txt` and
`README.txt`. Anything else in it is refused. The module may have 4 MB and the file 5 MB.

The file is kept in the folder of the library. What the user has agreed to, such as switching it on
or letting it see names, is kept on the computer: on another one with the same library the plug-in
does nothing until somebody agrees there.

To begin your own, copy one of the folders, change the name in `Cargo.toml` and everything in
`plugin.json`, and add the folder to `members` in `plugins/Cargo.toml`. In another language that
makes WebAssembly, put `module.wasm` beside `plugin.json`, without a `Cargo.toml`.

## plugin.json

| Name          | Meaning                                                                             |
|---------------|-------------------------------------------------------------------------------------|
| `interface`   | 1. The program refuses other versions.                                              |
| `id`          | Letters, digits, points and hyphens. A plug-in with the same id is replaced.        |
| `name`, `version`, `author`, `description` | For the user. Name and version are written on every result. |
| `kind`        | `imageFilter`, `roiTool`, `database` or `other`: the menu it is in                  |
| `works_on`    | `image` (the one that is shown), `series` or `study`                                |
| `gives`       | Any of `images`, `rois`, `table`, `message`. Other results are refused.             |
| `patient`     | `true` if it needs the name, ID, birth date and sex. The user is asked.             |
| `memory_mb`   | The most memory it may use, up to 1024; 256 if it is missing                        |
| `seconds`     | The longest it may run, up to 3600, all parts together; 120 if it is missing        |
| `parallel`    | `true` if each image is computed on its own. Several instances then share the work. |
| `parameters`  | What the user can set. The program makes the controls.                              |

A parameter has an `id`, a `name`, if you like a `hint`, and a `kind`:

    { "number": { "default": 1, "min": 0, "max": 9, "decimals": 1, "unit": "mm" } }
    { "choice": { "default": "a", "options": [{ "id": "a", "name": "First" }] } }
    { "switch": { "default": true } }
    { "text": { "default": "", "longest": 40 } }

## In the module

The crate `guest` has everything for Rust. In short:

    use viewer_plugin_guest::{Input, plugin, write_frame};

    plugin!(start);

    fn start(input: Input) {
        for n in input.write[0]..input.write[1] {
            let values = input.frame(n);
            write_frame(n, &values);
        }
    }

- Values are numbers of 32 bits in the unit that the program shows, such as HU, row by row.
- `input.images` says for each image its size, spacing, position in the patient, unit and window.
  `input.volume` is there when the images are parallel and evenly apart, with their order.
- `size_by_hand` of an image is true when the user has calibrated its spacing, and
  `values_by_hand` when the user has changed its pixel values. The program writes both beside every
  result by itself.
- `sides_unknown` of an image is true when nobody knows which side of the body is which, as with
  images made of raw data. The position and the directions are then right between the images, for
  distances and volumes, but left, right, front, back, head and feet are guessed: do not name them.
- A program from before these three were there does not give them, and then they count as false.
- The images are those before a filter or a subtraction of the view. With studies of several
  patients merged into one, a plug-in gets the images, and if it may, the patient, of one study.
- **Write exactly the images from `write[0]` up to but without `write[1]`**, each once, in the size
  of the original, without NaN and infinity. For a preview that is one image. With `parallel` each
  instance gets a part. You may read any image.
- `input.mask(n)` has a 1 for each pixel inside an ROI, by the same rule as the program itself.
- Tables, ROIs and a message go into an `Output`, which is given once, as JSON of at most 8 MB. A
  table has at most 40 columns and 200 000 cells. An image can have 200 ROIs, with those that are
  there, and a run can give 5000.
- `progress(0.5)` moves the bar. `fail("...")` ends with a sentence for the user, for example when
  there is no ROI.

Images in colour have no single values, so they cannot be read or written in this version.
SIMD instructions and threads are refused.

### Without Rust

The module exports its `memory` and a function `run` without parameters, and imports only these
from the module `viewer_v1`. All numbers are `i32`, places are in its own memory.

| Function                               |                                                          |
|----------------------------------------|----------------------------------------------------------|
| `input_length() -> length`             | Bytes of the input                                       |
| `input_read(to)`                       | The input as JSON                                        |
| `frame_read(image, to, count)`         | `count` = columns x rows values of 32-bit floating point |
| `mask_read(roi, to, count)`            | `count` bytes, 1 inside                                  |
| `frame_write(image, from, count)`      |                                                          |
| `output(from, length)`                 | JSON with `rois`, `table` and `message`                  |
| `progress(done)`                       | An `f64` from 0 to 1                                     |
| `fail(from, length)`                   | UTF-8. Ends the run.                                     |

`guest/src/lib.rs` has the names in both JSON texts.

## What the program does with it

- Changed images become a **new series** in the study, marked as derived, with the name and version
  of the plug-in. Originals are never changed. Values are stored in 16 bits: whole numbers exactly,
  others as finely as 16 bits allow for each image.
- ROIs are added to those on the images, with name and version of the plug-in in their comment, and
  can be undone.
- It ends a plug-in that needs more memory or time than it may, that reads or writes outside its
  memory, or that gives a result with a wrong size or a number that is not finite. The user sees why,
  and nothing of the result is kept.
- Names of series and ROIs are given without the patient's name, ID and accession number, and
  without the day of birth in numbers, unless the user has allowed the plug-in to see them. Names
  are also found with one wrong letter. This is not complete: a nickname, a name with two mistakes
  or a birth date with a written month stays, and so does a report in the pixels of an image.

It is not for diagnostic use, and neither are the results of plug-ins.

## How fast

The module is interpreted, which is several times slower than a program of its own. In exchange it
is the same on every computer, and there is no way out of it by way of generated machine code. The
example `median-filter` needs 7 to 14 s for 300 images of 512 x 512 with a radius of 1, and 38 to
57 s with a radius of 2, measured with four threads on small Windows machines in December 2026.
Work with whole rows instead of asking for each pixel whether it is at the edge, and set
`parallel` where it is right.
