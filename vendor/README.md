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
- `src/dx12/mod.rs`: when a frame takes longer than a second, the wait for its end times out, and
  the original goes on as if it had ended. From then on it always has one frame too many under
  way, also after the window gets another size. This one waits for three seconds, and once more
  after a frame that took even longer (`src/pace.rs`, new).
- `src/lib.rs`: has both modules.

To take a new version of wgpu: look whether `acquire_texture` in its `src/dx12/mod.rs` still
ignores that `wait` gives `false`. If it does, make that change again. Then look whether `CONTEXT_LOCK_TIMEOUT_SECS` in its
`src/gles/wgl.rs` is still short. If it is, copy the new wgpu-hal here and make the same changes.
If neither is needed any more, remove the folder and both `[patch.crates-io]`. The test
`crates/render/tests/vendored.rs` fails until one of them is done.

## egui-wgpu 0.38.1

From crates.io, by Emil Ernerfeldt and the egui developers, under MIT or Apache-2.0
(`LICENSE.MIT`, `LICENSE.APACHE`). `[patch.crates-io]` in `Cargo.toml` puts it in the place of
the original.

Changed:

- `src/winit.rs`, `configure_surface`: when a window gets another size, wgpu waits until the
  graphics card has nothing to do. When another thread submits work in that moment, wgpu gives
  an error, and the original ends the program. This one tries again (`src/patient.rs`, new).
- `src/winit.rs`, `paint_and_update_textures`: a frame in which nothing is new is not drawn and
  not given to the system (`src/unchanged.rs`, new). egui asks for three frames after each movement
  of the mouse and about seven after each step of the wheel, and the graphics card was still busy
  with the old picture when the next one came. `CallbackTrait::picture` in `src/renderer.rs` says
  which picture a callback draws; without that, every frame is drawn as before.
- `src/renderer.rs`, `update_buffers`: has two halves, so that a frame that is not drawn gives
  nothing to the graphics card. With DX12 in software, some 150 frames for which only the buffers
  were written, and nothing was drawn, held up the next window for eight seconds.
- `src/winit.rs` and `src/under_way.rs` (new): the graphics card never has more than two frames of
  a window at once.
- `src/counts.rs` (new): how many frames were drawn and not drawn, why, and how many the graphics
  card had at once. The flow has limits for them.
- `src/lib.rs`: has these modules.

To take a new version of egui: look first whether it still draws every frame. Then look whether `configure_surface` in its `src/winit.rs` still calls
`configure` of the surface alone, and whether `configure_surface` of the new wgpu-core still
returns `GpuWaitTimeout` after `WaitSucceeded`. If both, copy the new egui-wgpu here and make the
same changes. If not, remove the folder and its line in `[patch.crates-io]`.

## eframe 0.38.1

From crates.io, by Emil Ernerfeldt and the egui developers, under MIT or Apache-2.0
(`LICENSE.MIT`, `LICENSE.APACHE`). `[patch.crates-io]` in `Cargo.toml` puts it in the place of
the original.

Changed, mostly because of the frames that the changed egui-wgpu does not draw:

- `src/native/run.rs`, `src/native/winit_integration.rs`, `src/native/wgpu_integration.rs`: when
  the system asks for a redraw, or after a window was moved, covered, focused or changed in size,
  the next frame is drawn even if nothing in it is new. The system may have lost the last one.
- `src/native/run.rs`: frames that the program asks for by itself begin at least 4 ms after each
  other (`src/pace.rs`, new). A frame that is not drawn waits for nothing, and a program that asks
  again and again would keep the processor busy. Frames for the mouse and the keyboard never wait.
- `src/native/wgpu_integration.rs`: a window is no longer drawn as while its edge is moved, a
  quarter of a second after it got its size. The original waits for another event, and none
  comes when the program itself has changed the size.
- `src/lib.rs`: has that module.

To take a new version of egui: look whether egui-wgpu still needs its change, and whether
`on_window_event` in the new `src/native/wgpu_integration.rs` still ends `resized_viewport` only
with another event. If neither, remove this folder and its line in `[patch.crates-io]`. If not,
copy the new eframe here and make the changes that are still needed.

## Known defects

`cargo deny` looks for them only in packages from crates.io, so not in these copies.
`vendor/advisories.sh` therefore asks for the original of everything in this folder, in the job
`dependencies` of `.github/workflows/security.yml`. A new folder here is found by itself. When a
defect was repaired in the copy, it goes into the list in `deny.toml` with that reason.
