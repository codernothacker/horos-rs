//! Main window: a dock with two viewports, and native windows for torn-off ones.

use crate::args::Args;
use crate::gpu_info::{device_descriptor, is_software};
use crate::pane::{Orientation, Pane, Scene, lock};
use crate::synthetic;
use eframe::egui::{self, ViewportBuilder, ViewportCommand, ViewportId};
use eframe::egui_wgpu::{WgpuSetup, WgpuSetupCreateNew};
use egui_dock::{DockArea, DockState, NodeIndex, SurfaceIndex};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use viewer_render::wgpu;
use viewer_render::{Clut, GpuClut, GpuVolume, Renderer, Reslicer, ScalarFormat, Slab, SlabMode};

/// Frames drawn before a capture, so every window has settled.
const CAPTURE_AFTER: u64 = 30;

pub fn run(args: &Args) -> Result<(), String> {
    let mut setup = WgpuSetupCreateNew::without_display_handle();
    setup.instance_descriptor.backends = args.backends;
    // Compared by window-check.yml.
    let wait = wgpu::Dx12UseFrameLatencyWaitableObject::from_env().unwrap_or_default();
    println!("frame latency object: {wait:?}");
    setup
        .instance_descriptor
        .backend_options
        .dx12
        .latency_waitable_object = wait;
    setup.device_descriptor = Arc::new(device_descriptor);
    if args.software {
        setup.native_adapter_selector = Some(Arc::new(|adapters, surface| {
            adapters
                .iter()
                .find(|a| is_software(a) && surface.is_none_or(|s| a.is_surface_supported(s)))
                .cloned()
                .ok_or_else(|| "no software adapter that can present to a window".to_owned())
        }));
    }
    let mut options = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_title("Viewer prototype")
            .with_inner_size([1200.0, 700.0]),
        renderer: eframe::Renderer::Wgpu,
        ..Default::default()
    };
    options.wgpu_options.wgpu_setup = WgpuSetup::CreateNew(setup);
    if !args.vsync {
        options.wgpu_options.surface.present_mode = wgpu::PresentMode::AutoNoVsync;
    }
    if let Some(dir) = &args.capture {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let args = args.clone();
    eframe::run_native(
        "horos-rs-viewer-prototype",
        options,
        Box::new(move |cc| Ok(Box::new(App::new(cc, args)?))),
    )
    .map_err(|e| e.to_string())
}

type SharedPane = Arc<Mutex<Pane>>;

/// Which panes are docked and which have a native window. Every pane is in exactly one place.
struct Layout {
    dock: DockState<usize>,
    torn_off: Vec<usize>,
}

impl Layout {
    /// Gives a native window to the requested panes and to any the user dragged out of the
    /// dock, which egui_dock itself can only float inside the main window.
    fn tear_off(&mut self, requested: &[usize]) {
        let leaving: Vec<usize> = self
            .dock
            .iter_all_tabs()
            .filter(|(path, tab)| path.surface != SurfaceIndex::main() || requested.contains(tab))
            .map(|(_, &tab)| tab)
            .collect();
        for tab in leaving {
            if let Some(path) = self.dock.find_tab(&tab) {
                self.dock.remove_tab(path);
                self.torn_off.push(tab);
            }
        }
    }
}

struct App {
    args: Args,
    adapter: String,
    panes: Vec<SharedPane>,
    layout: Layout,
    note: String,
    captures_left: Option<Arc<AtomicUsize>>,
    finished: bool,
}

impl App {
    fn new(
        cc: &eframe::CreationContext,
        args: Args,
    ) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let state = cc
            .wgpu_render_state
            .as_ref()
            .ok_or("eframe did not start with wgpu")?;
        let (device, queue) = (&state.device, &state.queue);
        let info = state.adapter.get_info();
        let upload = |v| GpuVolume::upload(device, queue, &v, ScalarFormat::R32Float);
        // Fades in, so tissue without uptake keeps its CT brightness.
        let mut hot = Clut::hot();
        for (i, entry) in hot.0.iter_mut().enumerate() {
            entry[3] = (i * 4).min(255) as u8;
        }
        let scene = Arc::new(Scene {
            renderer: Renderer::new(device, queue, state.target_format),
            reslicer: Reslicer::new(device),
            ct: upload(synthetic::ct(args.volume))?,
            pet: upload(synthetic::pet(128))?,
            hot: GpuClut::upload(device, queue, &hot),
        });
        let step = synthetic::FIELD / f64::from(args.volume);
        let mip = Slab {
            mode: SlabMode::Max,
            thickness: 40.0,
            samples: 52,
        };
        let panes = [
            ("Axial", Orientation::Axial, Slab::THIN, true),
            ("Coronal", Orientation::Coronal, Slab::THIN, false),
            ("Oblique MIP", Orientation::Oblique, mip, false),
        ]
        .into_iter()
        .map(|(title, orientation, slab, fusion)| {
            Pane::new(title, orientation, slab, fusion, step, &scene, device)
                .map(|p| Arc::new(Mutex::new(p)))
        })
        .collect::<Result<Vec<_>, _>>()?;

        let mut dock = DockState::new(vec![0]);
        dock.main_surface_mut()
            .split_right(NodeIndex::root(), 0.5, vec![1]);
        let adapter = format!("{} [{}]", info.name, info.backend);
        println!(
            "adapter: {adapter}, {:?}, surface {:?}",
            info.device_type, state.target_format
        );
        Ok(Self {
            args,
            adapter,
            panes,
            layout: Layout {
                dock,
                torn_off: vec![2],
            },
            note: String::new(),
            captures_left: None,
            finished: false,
        })
    }

    fn redock(&mut self) {
        let mut returning = Vec::new();
        self.layout.torn_off.retain(|&i| {
            let back = std::mem::take(&mut lock(&self.panes[i]).dock_requested);
            if back {
                returning.push(i);
            }
            !back
        });
        for i in returning {
            self.layout.dock.push_to_first_leaf(i);
        }
    }

    fn show_windows(&self, ctx: &egui::Context) {
        for &i in &self.layout.torn_off {
            let pane = self.panes[i].clone();
            let title = lock(&pane).title;
            let animate = self.args.bench.is_some();
            let keep_drawing = animate || self.args.capture.is_some();
            let builder = ViewportBuilder::default()
                .with_title(title)
                .with_inner_size([640.0, 640.0]);
            let show = move |ui: &mut egui::Ui, _: egui::ViewportClass| {
                let mut pane = lock(&pane);
                let close = ui.ctx().input(|i| i.viewport().close_requested());
                if animate {
                    pane.animate();
                }
                egui::CentralPanel::default().show(ui, |ui| {
                    let dock = ui.button("Dock").clicked();
                    if close || dock {
                        pane.dock_requested = true;
                        ui.ctx().request_repaint_of(ViewportId::ROOT);
                    }
                    pane.ui(ui);
                });
                if keep_drawing {
                    ui.ctx().request_repaint();
                }
            };
            if self.args.immediate {
                ctx.show_viewport_immediate(viewport_id(i), builder, show);
            } else {
                ctx.show_viewport_deferred(viewport_id(i), builder, show);
            }
        }
    }

    /// Runs a benchmark or capture requested on the command line, then quits.
    fn automate(&mut self, ctx: &egui::Context) {
        if self.finished || (self.args.bench.is_none() && self.args.capture.is_none()) {
            return;
        }
        ctx.request_repaint();
        let wanted = self.args.bench.map_or(CAPTURE_AFTER, u64::from);
        if self.panes.iter().any(|p| lock(p).frames < wanted) {
            return;
        }
        if let Some(dir) = &self.args.capture {
            match &self.captures_left {
                None => {
                    let left = Arc::new(AtomicUsize::new(1 + self.layout.torn_off.len()));
                    request_capture(ctx, ViewportId::ROOT, dir.join("main.png"), &left);
                    for &i in &self.layout.torn_off {
                        let path = dir.join(format!("window-{i}.png"));
                        request_capture(ctx, viewport_id(i), path, &left);
                    }
                    self.captures_left = Some(left);
                    return;
                }
                Some(left) if left.load(Ordering::Acquire) > 0 => return,
                Some(_) => {}
            }
        }
        if self.args.bench.is_some() {
            for (i, pane) in self.panes.iter().enumerate() {
                let pane = lock(pane);
                let place = if self.layout.torn_off.contains(&i) {
                    "own window"
                } else {
                    "docked"
                };
                println!(
                    "{} ({place}): frame interval {}",
                    pane.title,
                    pane.times.summary()
                );
            }
        }
        self.finished = true;
        ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Close);
    }
}

fn viewport_id(pane: usize) -> ViewportId {
    ViewportId::from_hash_of(("pane", pane))
}

fn request_capture(ctx: &egui::Context, id: ViewportId, path: PathBuf, left: &Arc<AtomicUsize>) {
    let left = left.clone();
    let done = egui::ScreenshotCallback::new(move |image: Arc<egui::ColorImage>| {
        match save_png(&path, &image) {
            Ok(()) => println!("saved {}", path.display()),
            Err(e) => eprintln!("{}: {e}", path.display()),
        }
        left.fetch_sub(1, Ordering::AcqRel);
    });
    ctx.send_viewport_cmd_to(id, ViewportCommand::Screenshot(done));
}

fn save_png(path: &Path, image: &egui::ColorImage) -> Result<(), png::EncodingError> {
    let file = std::io::BufWriter::new(std::fs::File::create(path)?);
    let [width, height] = image.resolution().map(|n| n as u32);
    let mut encoder = png::Encoder::new(file, width, height);
    encoder.set_color(png::ColorType::Rgba);
    let bytes: Vec<u8> = image.pixels().iter().flat_map(|c| c.to_array()).collect();
    encoder.write_header()?.write_image_data(&bytes)
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        self.redock();
        if self.args.bench.is_some() {
            for i in (0..self.panes.len()).filter(|i| !self.layout.torn_off.contains(i)) {
                lock(&self.panes[i]).animate();
            }
        }
        egui::Panel::top("status").show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(&self.adapter);
                if let Some(cpu) = frame.info().cpu_usage {
                    ui.label(format!("CPU {:.1} ms", cpu * 1e3));
                }
                // Here to try input methods (IME) on Windows.
                ui.add(egui::TextEdit::singleline(&mut self.note).hint_text("Text input test"));
            });
        });
        let mut own_window = Vec::new();
        egui::CentralPanel::no_frame().show(ui, |ui| {
            DockArea::new(&mut self.layout.dock)
                .show_close_buttons(false)
                .show_leaf_close_all_buttons(false)
                .show_leaf_collapse_buttons(false)
                .show_inside(
                    ui,
                    &mut Tabs {
                        panes: &self.panes,
                        own_window: &mut own_window,
                    },
                );
        });
        self.layout.tear_off(&own_window);
        self.show_windows(ui.ctx());
        self.automate(ui.ctx());
    }
}

struct Tabs<'a> {
    panes: &'a [SharedPane],
    /// Panes whose "Own window" button was clicked.
    own_window: &'a mut Vec<usize>,
}

impl egui_dock::TabViewer for Tabs<'_> {
    type Tab = usize;

    fn id(&mut self, tab: &mut usize) -> egui::Id {
        egui::Id::unique(("pane", *tab))
    }

    fn title(&mut self, tab: &mut usize) -> egui::WidgetText {
        lock(&self.panes[*tab]).title.into()
    }

    fn ui(&mut self, ui: &mut egui::Ui, tab: &mut usize) {
        if ui.button("Own window").clicked() {
            self.own_window.push(*tab);
        }
        lock(&self.panes[*tab]).ui(ui);
    }

    /// Scrolling belongs to the slices.
    fn scroll_bars(&self, _: &usize) -> [bool; 2] {
        [false, false]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn docked(layout: &Layout) -> Vec<usize> {
        let mut tabs: Vec<usize> = layout.dock.iter_all_tabs().map(|(_, &t)| t).collect();
        tabs.sort_unstable();
        tabs
    }

    #[test]
    fn panes_leave_and_return_even_when_the_dock_empties() {
        let mut dock = DockState::new(vec![0]);
        dock.main_surface_mut()
            .split_right(NodeIndex::root(), 0.5, vec![1]);
        let mut layout = Layout {
            dock,
            torn_off: vec![2],
        };
        layout.tear_off(&[]);
        assert_eq!((docked(&layout), &layout.torn_off), (vec![0, 1], &vec![2]));

        // What egui_dock does when a tab is dropped outside the dock.
        let path = layout.dock.find_tab(&1).unwrap();
        layout.dock.detach_tab(path, egui::Rect::EVERYTHING);
        layout.tear_off(&[]);
        assert_eq!((docked(&layout), &layout.torn_off), (vec![0], &vec![2, 1]));

        layout.tear_off(&[0]);
        assert_eq!(
            (docked(&layout), &layout.torn_off),
            (vec![], &vec![2, 1, 0])
        );
        for tab in layout.torn_off.drain(..) {
            layout.dock.push_to_first_leaf(tab);
        }
        assert_eq!(docked(&layout), [0, 1, 2]);
    }
}
