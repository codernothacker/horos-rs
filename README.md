# horos-rs (working title)

A native Windows DICOM viewer in Rust that rebuilds the behaviour of Horos.
Not for diagnostic use.

- `types`: shared geometry, frame, volume and window types (no I/O, no UI)
- `dicom-core`: parsing, codecs, pixel values, SUV
- `library`: SQLite database, import, albums
- `engine`: series loading, cache, sync, reference lines
- `net`: DICOM networking
- `render`: wgpu rendering
- `roi`: ROI model, measurements, storage
- `app`: egui desktop application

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
