# horos-rs (working title)

A native Windows DICOM viewer in Rust. It follows Horos in what it does and in its numbers, with
a design of its own. **Not for diagnostic use.** Early version, unsigned installers for x64 and
Arm64 are attached to the runs of `installer.yml`.

## What it does

- Study list with patients, a table, albums, smart albums, history, comments and recent studies;
  import from folders and discs, of raw pixel data and from a web address; albums saved to a file
  and read from one, also those of Horos; merging of studies, which can be undone; compressing and
  decompressing of files without loss; takes over a Horos database
- 2D viewer: several studies side by side, linked scrolling, reference lines, thick slabs, colour
  tables, key images, cine, measurements and ROIs, region growing, brush; convolution filters, also
  your own; subtraction of a mask image, with its shift found or set by hand, or of another series;
  conversion between colour and grey; sorting and turning round a series; navigator and 3D position
  panels; changed images saved as derived DICOM series
- ROIs: groups, locking, filling in those that are missing between slices, volumes; calibration of
  the pixel size by hand; changing pixel values inside or outside ROIs, and erasing their content.
  The files keep their values and sizes, and the images say what was changed
- MPR, curved MPR, PET over CT with SUV, 3D (MIP, volume rendering, surfaces, bone removal,
  scissors), endoscopy with a search for the way through a hollow organ, flights along key
  positions as MP4 or as a series, stereo side by side or in red and cyan, saving of results as
  DICOM
- PACS: find, retrieve, send, receive, routing rules, TLS, searches that repeat by themselves,
  earlier studies of a patient from other nodes on demand; the listener is off by default
- Web server for browsers, and for other programs over DICOMweb, with accounts that can be kept to
  some albums. It is off by default, and other computers get in only when you allow it, with TLS
- E-mail: opens a draft in your mail program and sends nothing itself. The DICOM files in it are
  de-identified unless you choose otherwise; text that is part of the pictures stays
- Plug-ins: WebAssembly modules in a sandbox, see `plugins/README.md`
- Anonymising, export and discs, films as MP4, printing, reports as OpenDocument and PDF

Alt shows the menus, and Ctrl K searches them. What belongs to MPR and 3D is in the bars of these
windows.

## Different from Horos

- The plug-ins of Horos and OsiriX do not run: they are programs for macOS. The program brings no
  plug-ins and downloads none; you install them from a file. They cannot read colour images yet.
- Filters, subtraction and changed pixel values never replace an original. They become a new series
  when you save them.
- Merged studies are shown as one, but sent and exported as the original ones, each with its own
  patient. When the patients seem to differ, you have to confirm that they belong together.
- Images made of raw data do not say which side of the body is which, so the sides are a guess.
  Without the distance of the slices there is no MPR and no 3D.
- The import from a web address takes one DICOM file or one zip file, and asks before it uses an
  address without https.
- Nothing can be stored over the web server: STOW-RS is left out.

## What Horos has and this does not

- Viewer: hanging protocols, saved workspaces, own colour tables and window presets, magnifying
  glass, choosing which texts are on the images
- ROIs: histogram and profile of values, saving ROIs as files of Horos, layers, the repulsor,
  merging of brush ROIs
- 3D: another series on top in volume rendering, saving a curved path to a file
- Printing on DICOM printers, export as raw data, export of the study list as text
- Retrieving with WADO, sharing the database with other computers over Bonjour, control by other
  programs (XML-RPC, `osirix://` addresses), changing the keys
- Plug-ins of Horos, see above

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
- `mpr`, `cpr`, `flight`: planes, curved planes, paths through hollow organs
- `roi`, `roi-tools`, `roi-store`: ROI model, tools and storage
- `net`, `pacs`: DICOM networking, nodes and rules
- `web`, `fetch`: web server; import from a web address
- `nearby`, `control`: finding shared libraries on the local network; links and calls of other
  programs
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
