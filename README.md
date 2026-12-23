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

Based on Horos (LGPL-3.0). See COPYING.LESSER.
Never commit patient data. Local-only files go in `testdata/local` (ignored).
