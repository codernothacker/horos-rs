# horos-rs (working title)

A native Windows DICOM viewer in Rust. It follows Horos in what it does and in its numbers, with
a design of its own. **Not for diagnostic use.** Early version, unsigned installers for x64 and
Arm64 are attached to the runs of `installer.yml`.

## What it does

- Study list with patients, a table, albums, smart albums, history and comments; import from
  folders and discs; takes over a Horos database
- 2D viewer: several studies side by side, linked scrolling, reference lines, thick slabs, colour
  tables, key images, cine, measurements and ROIs, region growing, brush
- MPR, curved MPR, PET over CT with SUV, 3D (MIP, volume rendering, surfaces, bone removal,
  scissors), saving of results as DICOM
- PACS: find, retrieve, send, receive, routing rules, TLS; the listener is off by default
- Plug-ins as WebAssembly in a sandbox, see `plugins/README.md`; those of Horos cannot run on Windows
- Anonymising, export and discs, films as MP4, printing, reports as OpenDocument and PDF

## What Horos has and this does not

Endoscopy and fly-through, stereo, image filters (convolution) and subtraction,
calibration of the pixel size, merging of studies, raw data import, import from a web address,
sorting or turning round a series by hand, conversion between colour and grey, generating missing
ROIs, groups of ROIs, changing pixels inside ROIs, navigator and 3D position panels, automatic
queries and PACS on demand, saving albums to a file, web server, e-mail.

## Known limits

- Text written from right to left is not shaped.
- Without a graphics card 3D works, but full pictures take many seconds.
- Finishing a report needs LibreOffice, or a PDF made with another word processor.
- Not tested: paper from a real printer, several monitors with different scaling, films of real
  devices in MPEG-2 and HEVC.

## Crates

- `types`, `dicom-core`: shared types; parsing, codecs, pixel values, SUV
- `library`, `migrate`: SQLite database and import; taking over a Horos database
- `engine`, `render`, `volume-edit`, `surface`: loading, cache and sync; wgpu; 3D cuts; meshes
- `mpr`, `cpr`: planes and curved planes
- `roi`, `roi-tools`, `roi-store`: ROI model, tools and storage
- `net`, `pacs`: DICOM networking, nodes and rules
- `deid`, `media`, `film`, `video`, `report`: anonymising, discs, printing, films, reports
- `plugin`: sandbox and packages for plug-ins, with examples in `plugins/`
- `app`: egui desktop application
- `vendor/`: a changed copy of wgpu-hal, see `vendor/README.md`

## Installer

`packaging/windows/build.ps1 -Arch x64` (or `arm64`) makes an unsigned installer from the
release build, on a machine of that kind; `test.ps1` beside it tests one, and
`test-standard-user.ps1` does so as a new user without administrator rights. In CI all run in
`installer.yml`. The name, the publisher and the ids are in `packaging/windows/product.json`.
Never change `app_guid`: Windows finds an older version by it.

It is made with [Inno Setup](https://jrsoftware.org/isinfo.php), because it installs for one
user without administrator rights, supports Arm64, is free for any use, and lets setup refuse
while the program runs instead of closing it. The library, settings and logs in
`%LOCALAPPDATA%\Viewer` are never touched. The licence texts of all libraries are collected
with [cargo-about](https://github.com/EmbarkStudios/cargo-about); a licence that is not in
`about.toml` stops the build.

Based on Horos (LGPL-3.0). See COPYING.LESSER.
Never commit patient data. Local-only files go in `testdata/local` (ignored).
