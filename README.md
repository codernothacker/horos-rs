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
  multiplying two series, or one of them as the red, green or blue of the other; conversion
  between colour and grey; sorting and turning round a series; navigator and 3D position
  panels; changed images saved as derived DICOM series; magnifying glass
- Series in time: phases by trigger time, temporal position or repeated places, with a slider, as a
  film, all phases side by side, and with other series that follow the phase
- Series scroll together by position in the patient, by image number, by ratio, or from the images
  that are shown now. The wheel can turn the other way, go round at the end of a series or on into
  the next one; all tiles go to the next series at once
- All, no or all images with ROIs as key images at once; status and comments of a study without going
  back to the list
- Several series opened as one, a part of a series, or a series split by time, place or stack, for
  looking only: files and library stay as they are, images of two patients never come together, and
  images of different frames of reference say so. A matrix of all images of a series
- True size in mm on the monitor, from what Windows knows about it or after you have measured it
  with a ruler. Projections and images without a pixel size say that they have none.
  "100 % (pixel by pixel)" is another size: one pixel of the monitor for each of the image
- Shutters: what a file wants to be covered is covered, on the screen, on paper, on films, in
  pictures and in the web pages, and says so; or you cover what is around a ROI. The values stay.
  MPR, curved MPR and 3D are made of all values, also those below a shutter, and do not say so
- Structured reports of other programs as text with headings, values and units, to copy, and with
  ways to the images that they name, unless those are of another patient
- PDFs of a study page by page inside the program (on Windows), to save, and to open elsewhere
  only after a question
- PET: with which window in SUV, which colours and which opacity it begins, also as in Horos
- How it looks is up to you: hanging protocols, workspaces that bring back what was open for a
  patient, keys, colour and opacity tables, windows, and the places of the texts on the images
- ROIs: groups, locking, filling in those that are missing between slices, volumes; calibration of
  the pixel size by hand; changing pixel values inside or outside ROIs, and erasing their content.
  The files keep their values and sizes, and the images say what was changed. Histogram, values
  along a line, layers, the repulsor, merging of brush ROIs; ROI files (`.roi`, `.rois_series`) are
  read and written, and so is the XML that it exports; bone axes, perpendicular distances,
  brushes to polygons and back, flipping
- Region growing in an image, through a series, and in every phase of a series in time, as ROIs or
  as a new derived series. Pixel values can be changed in all phases as well
- Contours of RT Structure Sets on the images they belong to, with name, colour and area. They
  are read only, and can be copied as ROIs. Contours that fit no image are counted
- MPR, curved MPR, PET over CT with SUV, 3D (MIP, volume rendering, surfaces, bone removal,
  scissors, another series on top), curved paths as files, endoscopy with a search for the way
  through a hollow organ, flights along key positions as MP4 or as a series, stereo side by side or
  in red and cyan, saving of results as DICOM
- PACS: find, retrieve, send, receive, routing rules, TLS, searches that repeat by themselves,
  earlier studies of a patient from other nodes on demand; the listener is off by default. Nodes
  can also be asked over the web (WADO, QIDO-RS), with a login only over https. The nodes in your
  list can search and fetch from here (C-FIND, C-MOVE, C-GET), when you switch that on. You can
  send everything or only the key images, with ROIs or without, apply a routing rule by hand, let
  earlier studies go along with a routed one, and keep the list of nodes as a file. Searches
  can be kept under a name, and a node that ignores one of the conditions is told
- Sharing a library with other computers that run this program, and control by links
  (`dicom-viewer://`) and by other programs (XML-RPC) on the same computer. All of it is off by
  default
- Web server for browsers, and for other programs over DICOMweb, with accounts that can be kept to
  some albums, or to single studies that you share, that can have a last day, and that can be
  allowed to bring files. It is off by default, and other computers get in only when you allow it,
  with TLS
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

### Interactive tour

Menu "Help", or Ctrl K and the word "tour". Eight chapters of 2 to 4 minutes: study list and import,
looking at images, measuring, MPR, 3D and MIP, comparing two studies, key images and export, and one
for people from Horos. Each step names one thing to do in the real windows, with a ring around the
control, and is done when you have done it. Steps can be skipped, "Back" and "Stop" are always there,
and the tour goes on where you stopped. The program offers it once, when it starts for the first time.

The tour is a window of its own, a second start of the program with a library of its own. It holds two
made-up CT studies that are made on your computer when it starts and deleted when it ends. It takes
your keys, your mouse buttons and the look, and changes none of them. It opens no other files and
reaches no nodes, no web server and no e-mail. Your own library is only read, once, for the settings.

## Different from Horos

- The plug-ins of Horos and OsiriX do not run: they are programs for macOS. The program brings no
  plug-ins and downloads none; you install them from a file. They cannot read colour images yet.
- Filters, subtraction and changed pixel values never replace an original. They become a new series
  when you save them.
- Merged studies are shown as one, but sent and exported as the original ones, each with its own
  patient. When the patients seem to differ, you have to confirm that they belong together.
- The phases of a series are found when it is opened, and shown one at a time. "Phases, or all
  images in one row" goes back to one list.
- True size asks for a ruler when the monitor does not say how large it is, does not run at its own
  resolution, or shows the same picture as another one.
- Patients with different names or IDs are never joined by the program. It proposes those that may
  be the same, and you compare and confirm. The files keep their names, and a search by another
  node finds a study by the name in its files only.
- The dialog for sending begins with the node that you sent to last, unless its address has changed.
  Horos remembers a place in the list, also after a dialog that was cancelled.
- Before the nodes get to know a patient ("Query this patient on the PACS"), you say yes once to each
  of them. Results that may be of somebody else are marked, and are not retrieved with others
  without a question.
- Dates are typed as the system writes them, and the day that was understood stands beside the
  field in words. Another order, or a year of two digits, is refused.
- Every album keeps its own order, but all have the same columns.
- De-identified copies can have names and IDs of your choice. One that repeats a name or number of
  the patient is refused. Copies are added to the library and never replace the originals.
- Images made of raw data do not say which side of the body is which, so the sides are a guess.
  Without the distance of the slices there is no MPR and no 3D.
- Pictures, PDF and NIfTI files say nothing reliable about the patient, so you state or choose the
  patient and the study; Horos takes the name of the file. Volumes keep the position in the patient
  that the file gives, and pictures get no size in mm.
- The import from a web address takes one DICOM file or one zip file, and asks before it uses an
  address without https.
- Only nodes in your list are answered when they search here, each from its own address, and images
  are moved only to nodes in the list. Horos answers everybody who reaches it.
- When another node asks for images and names a patient, everything that it says about the patient
  has to fit: name, ID, birth date and sex. Otherwise it gets nothing.
- The file with the list of nodes has no passwords and no paths of certificates in it. Horos writes
  passwords into its own.
- Over the web server only accounts that you allow it bring files, and only with its page: STOW-RS
  is left out. What they bring is in no album until you put it there, and never replaces or changes
  a file that is here. Horos can add it to the account's own studies.
- An account of the web server with a last day stays in the list after it, and nobody can log in
  with it. Horos deletes such accounts.
- A study that you share with an account of the web server is the one of that moment: images that
  come later are not shared until you share it again. There are no links that work without an
  account.

## What Horos has and this does not

- Import of GIF, JPEG 2000, PICT and Analyze files; automatic cleaning
- Changing the metadata of files; other languages than English
- Sharing with Horos over Bonjour: libraries are shared between copies of this program only
- Plug-ins of Horos, see above

## Known limits

- Text written from right to left is not shaped.
- Without a graphics card 3D works, but full pictures take many seconds. A CT begins with the look "Bone" there, because
  "Muscles, vessels, bone" takes much longer.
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
