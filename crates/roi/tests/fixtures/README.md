# Synthetic ROI archives

These files are an **emulation, not output of Horos or OsiriX**. `generate.m`
declares its own `ROI` and `MyPoint` classes with the class names, class versions
and encode order found in the Horos source, and archives invented values with
Apple's `NSArchiver` (arm64, macOS 26). They contain no patient data.

So they prove that the reader understands `NSArchiver` and the field order in
`ROI.m`. They do not prove that it reads every file written by past Horos or OsiriX
releases on older systems. The fields of versions 12 to 15 follow what Horos reads.

Regenerate from `crates/roi` on a Mac:

    clang -fno-objc-arc -Wno-deprecated-declarations -framework AppKit \
          tests/fixtures/generate.m -o /tmp/genroi && /tmp/genroi tests/fixtures

`plain_v11.bin` and `series_v11.bin` hold ROIs exactly as Horos archives them, so what
`viewer_roi::horos` writes for the same ROIs must have the same bytes (`tests/written.rs`).

`read.m` goes the other way: it reads files of ours with `NSUnarchiver`, by the steps of
`-[ROI initWithCoder:]`, and prints them.

    cargo run -p viewer-roi --example write_horos_files -- /tmp
    clang -fno-objc-arc -Wno-deprecated-declarations -framework AppKit \
          tests/fixtures/read.m -o /tmp/readroi && /tmp/readroi /tmp/selected.roi
