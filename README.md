# horos-rs (working title)

A native Windows DICOM viewer in Rust. It follows Horos in what it does and in its numbers, with
a design of its own. **Not for diagnostic use.** Early version, unsigned installers for x64 and
Arm64 are attached to the runs of `installer.yml`.

## What it does

- Study list with patients, a table, albums, smart albums, history, comments and recent studies;
  import from folders and discs, of raw pixel data and from a web address; JPEG, PNG, TIFF, PDF and
  NIfTI files become new DICOM files of a patient that you state; albums saved to a file and read
  from one, also those of Horos; merging of studies, which can be undone; compressing and
  decompressing of files without loss; takes over a Horos database; saves the list as text for a
  spreadsheet
- 2D viewer: several studies side by side, linked scrolling, reference lines, thick slabs, colour
  tables, key images, cine, measurements and ROIs, region growing, brush; convolution filters, also
  your own; subtraction of a mask image, with its shift found or set by hand, or of another series;
  conversion between colour and grey; sorting and turning round a series; navigator and 3D position
  panels; changed images saved as derived DICOM series; magnifying glass
- How it looks is up to you: hanging protocols, workspaces that bring back what was open for a
  patient, keys, colour and opacity tables, windows, and the places of the texts on the images
- ROIs: groups, locking, filling in those that are missing between slices, volumes; calibration of
  the pixel size by hand; changing pixel values inside or outside ROIs, and erasing their content.
  The files keep their values and sizes, and the images say what was changed. Histogram, values
  along a line, layers, the repulsor, merging of brush ROIs; ROI files (`.roi`, `.rois_series`) are
  read and written
- MPR, curved MPR, PET over CT with SUV, 3D (MIP, volume rendering, surfaces, bone removal,
  scissors, another series on top), curved paths as files, endoscopy with a search for the way
  through a hollow organ, flights along key positions as MP4 or as a series, stereo side by side or
  in red and cyan, saving of results as DICOM
- PACS: find, retrieve, send, receive, routing rules, TLS, searches that repeat by themselves,
  earlier studies of a patient from other nodes on demand; the listener is off by default. Nodes
  can also be asked over the web (WADO, QIDO-RS), with a login only over https
- Sharing a library with other computers that run this program, and control by links
  (`dicom-viewer://`) and by other programs (XML-RPC) on the same computer. All of it is off by
  default
- Web server for browsers, and for other programs over DICOMweb, with accounts that can be kept to
  some albums. It is off by default, and other computers get in only when you allow it, with TLS
- E-mail: opens a draft in your mail program and sends nothing itself. The DICOM files in it are
  de-identified unless you choose otherwise; text that is part of the pictures stays
- Plug-ins: WebAssembly modules in a sandbox, see `plugins/README.md`
- Anonymising, export and discs, export as raw data, films as MP4, printing on paper and on DICOM
  printers, reports as OpenDocument and PDF
- Several databases, each with its own nodes and accounts. A folder on another computer cannot be
  one of them
- One window for the settings (Ctrl ,) with a search. They can be saved to a file and loaded from
  one, which shows what would change before it does. Nodes, accounts and passwords are never in it
- Studies of one patient under several names or IDs can be treated as one patient, and separated
  again. The search can find names that sound alike, and comments can be made of DICOM fields

Alt shows the menus, and Ctrl K searches them. What belongs to MPR and 3D is in the bars of these
windows.

## Different from Horos

- The plug-ins of Horos and OsiriX do not run: they are programs for macOS. The program brings no
  plug-ins and downloads none; you install them from a file. They cannot read colour images yet.
- Filters, subtraction and changed pixel values never replace an original. They become a new series
  when you save them.
- Merged studies are shown as one, but sent and exported as the original ones, each with its own
  patient. When the patients seem to differ, you have to confirm that they belong together.
- Patients with different names or IDs are never joined by the program. It proposes those that may
  be the same, and you compare and confirm. The files keep their names, and a search by another
  node finds a study by the name in its files only.
- Images made of raw data do not say which side of the body is which, so the sides are a guess.
  Without the distance of the slices there is no MPR and no 3D.
- Pictures, PDF and NIfTI files say nothing reliable about the patient, so you state or choose the
  patient and the study; Horos takes the name of the file. Volumes keep the position in the patient
  that the file gives, and pictures get no size in mm.
- The import from a web address takes one DICOM file or one zip file, and asks before it uses an
  address without https.
- Nothing can be stored over the web server: STOW-RS is left out.

## What Horos has and this does not

- Viewer: true size in mm on the monitor, series in time, shutters, merging and splitting of series
- ROIs: contours of RTSTRUCT, the tools for axes and perpendicular lines, brush to polygon
- 3D: lengths and named points, volumes of ROIs, volumes in time, a second surface
- Import of GIF, JPEG 2000, PICT and Analyze files; automatic cleaning
- Answering the searches and retrieves of other DICOM nodes; upload over the web server
- Changing the metadata of files; other languages than English
- Sharing with Horos over Bonjour: libraries are shared between copies of this program only
- Plug-ins of Horos, see above

## Known limits

- Text written from right to left is not shaped.
- Without a graphics card 3D works, but full pictures take many seconds.
- Finishing a report needs LibreOffice, or a PDF made with another word processor.
- Not tested: paper from a real printer, a real DICOM printer, several monitors with different scaling, films of real
  devices in MPEG-2 and HEVC.

## Crates

- `types`, `dicom-core`: shared types; parsing, codecs, pixel values, SUV
- `library`, `migrate`: SQLite database and import; taking over a Horos database
- `engine`, `render`, `volume-edit`, `surface`: loading, cache and sync; wgpu; 3D cuts; meshes
- `mpr`, `cpr`, `flight`: planes, curved planes, paths through hollow organs
- `roi`, `roi-tools`, `roi-store`: ROI model, tools and storage
- `net`, `pacs`: DICOM networking, nodes and rules
- `formats`: DICOM files made of JPEG, PNG, TIFF, PDF and NIfTI
- `databases`: several databases, and the way from one to another
- `web`, `fetch`: web server; import from a web address
- `nearby`, `control`: finding shared libraries on the local network; links and calls of other
  programs
- `deid`, `media`, `film`, `dicom-print`, `video`, `report`: anonymising, discs, printing, DICOM
  printers, films, reports
- `plugin`: sandbox and packages for plug-ins, with examples in `plugins/`
- `app`: egui desktop application
- `vendor/`: changed copies of wgpu-hal and egui-wgpu, see `vendor/README.md`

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
