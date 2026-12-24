# Changed copies of libraries

## wgpu-hal 30.0.2

From crates.io, by the gfx-rs developers, under MIT or Apache-2.0 (`LICENSE.MIT`,
`LICENSE.APACHE`). `[patch.crates-io]` in `Cargo.toml` and `fuzz/Cargo.toml` puts it in the
place of the original.

Changed:

- `src/gles/wgl.rs`: a thread that needs the OpenGL context while another one uses it waits for
  up to two minutes (`src/patient.rs`, new). Then the viewer ends as with a lost device, and
  starts again (`crates/app/src/restart.rs`). The original panics after one second. A single call of a driver can take longer than that: compiling a shader, a large upload, or
  anything on a busy computer.
- `src/lib.rs`: has that module.

To take a new version of wgpu: look whether `CONTEXT_LOCK_TIMEOUT_SECS` in its
`src/gles/wgl.rs` is still short. If it is, copy the new wgpu-hal here and make the same changes.
If not, remove the folder and both `[patch.crates-io]`. The test
`crates/render/tests/vendored.rs` fails until one of them is done.

## Known defects

`cargo deny` looks for them only in packages from crates.io, so not in these copies.
`vendor/advisories.sh` therefore asks for the original of everything in this folder, in the job
`dependencies` of `.github/workflows/security.yml`. A new folder here is found by itself. When a
defect was repaired in the copy, it goes into the list in `deny.toml` with that reason.
