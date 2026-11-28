//! Nebula - GPU-accelerated astrophotography stacking & develop.
//!
//! Workflow (mirrors Nebulb's observed feature areas):
//!   import frames -> GPU sigma-clipping stack -> develop (levels/gamma)
//!   -> histogram/display -> export PNG.

mod gpu;
mod image;

use eframe::egui;
use gpu::{Frame, GpuContext};
use std::path::PathBuf;

struct NebulaApp {
    gpu: Option<GpuContext>,
    gpu_error: Option<String>,
    frames: Vec<Frame>,
    frame_paths: Vec<PathBuf>,
    stacked: Option<Frame>,
    developed: Option<Frame>,
    sigma: f32,
    black: f32,
    white: f32,
    gamma: f32,
    status: String,
    texture: Option<egui::TextureHandle>,
    texture_dirty: bool,
    histogram: Vec<u32>,
    last_stack_ms: f32,
}

impl NebulaApp {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let _ = cc;
        let (gpu, gpu_error) = match GpuContext::new() {
            Ok(Some(g)) => (Some(g), None),
            Ok(None) => (None, Some("No GPU adapter found".to_string())),
            Err(e) => (None, Some(format!("GPU init failed: {e:#}"))),
        };
        Self {
            gpu,
            gpu_error,
            frames: Vec::new(),
            frame_paths: Vec::new(),
            stacked: None,
            developed: None,
            sigma: 2.5,
            black: 0.0,
            white: 1.0,
            gamma: 1.0,
            status: "Import frames to begin".to_string(),
            texture: None,
            texture_dirty: false,
            histogram: Vec::new(),
            last_stack_ms: 0.0,
        }
    }

    fn import_frames(&mut self) {
        let paths = rfd::FileDialog::new()
            .add_filter("Images", &["png", "jpg", "jpeg", "tif", "tiff", "bmp", "exr", "hdr"])
            .pick_files();
        let Some(paths) = paths else { return };
        let mut loaded = 0usize;
        let mut errors = Vec::new();
        for p in paths {
            match image::load_frame(&p) {
                Ok(f) => {
                    self.frames.push(f);
                    self.frame_paths.push(p);
                    loaded += 1;
                }
                Err(e) => errors.push(format!("{:?}: {e:#}", p)),
            }
        }
        self.status = if errors.is_empty() {
            format!("Imported {loaded} frame(s)")
        } else {
            format!("Imported {loaded} frame(s); {} error(s): {}", errors.len(), errors.join("; "))
        };
        self.stacked = None;
        self.developed = None;
        self.texture_dirty = true;
    }

    fn clear_frames(&mut self) {
        self.frames.clear();
        self.frame_paths.clear();
        self.stacked = None;
        self.developed = None;
        self.texture_dirty = true;
        self.histogram.clear();
        self.status = "Cleared".to_string();
    }

    fn stack(&mut self) {
        let Some(gpu) = self.gpu.as_ref() else {
            self.status = "No GPU available".to_string();
            return;
        };
        if self.frames.is_empty() {
            self.status = "Import frames first".to_string();
            return;
        }
        let t0 = std::time::Instant::now();
        match gpu.stack_sigma_clip(&self.frames, self.sigma) {
            Ok(f) => {
                self.last_stack_ms = t0.elapsed().as_secs_f32() * 1000.0;
                self.stacked = Some(f);
                self.developed = None;
                self.texture_dirty = true;
                self.status = format!("Stacked {} frame(s) in {:.0} ms", self.frames.len(), self.last_stack_ms);
            }
            Err(e) => self.status = format!("Stack failed: {e:#}"),
        }
    }

    fn develop(&mut self) {
        let Some(gpu) = self.gpu.as_ref() else {
            self.status = "No GPU available".to_string();
            return;
        };
        let Some(stacked) = self.stacked.clone() else {
            self.status = "Stack first".to_string();
            return;
        };
        match gpu.develop(&stacked, self.black, self.white, self.gamma) {
            Ok(f) => {
                self.histogram = image::luminance_histogram(&f, 256);
                self.developed = Some(f);
                self.texture_dirty = true;
                self.status = "Developed".to_string();
            }
            Err(e) => self.status = format!("Develop failed: {e:#}"),
        }
    }

    fn export(&mut self) {
        let Some(frame) = self.developed.clone() else {
            self.status = "Develop first".to_string();
            return;
        };
        let Some(path) = rfd::FileDialog::new()
            .add_filter("PNG", &["png"])
            .set_file_name("nebula_export.png")
            .save_file()
        else {
            return;
        };
        match image::save_frame_png(&frame, &path) {
            Ok(()) => self.status = format!("Exported: {:?}", path),
            Err(e) => self.status = format!("Export failed: {e:#}"),
        }
    }
}

impl eframe::App for NebulaApp {
    fn logic(&mut self, _ctx: &egui::Context, _frame: &mut eframe::Frame) {}

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();

        // Left controls panel
        egui::Panel::left("controls")
            .default_size(280.0)
            .resizable(true)
            .show(ui, |ui| {
                ui.heading("Nebula");
                ui.label("GPU astrophotography stack");
                ui.separator();

                if let Some(g) = &self.gpu {
                    ui.label(format!("GPU: {}", g.adapter_info));
                } else if let Some(e) = &self.gpu_error {
                    ui.colored_label(egui::Color32::from_rgb(255, 120, 120), e);
                }

                ui.separator();
                ui.label(format!("Frames: {}", self.frames.len()));
                ui.horizontal(|ui| {
                    if ui.button("Import").clicked() {
                        self.import_frames();
                    }
                    if ui.button("Clear").clicked() {
                        self.clear_frames();
                    }
                });

                ui.separator();
                ui.label("Stacking (sigma-clip)");
                ui.add(egui::Slider::new(&mut self.sigma, 0.5..=5.0).text("sigma").step_by(0.1));
                if ui.button("Stack (GPU)").clicked() {
                    self.stack();
                }
                if self.last_stack_ms > 0.0 {
                    ui.label(format!("Last stack: {:.0} ms", self.last_stack_ms));
                }

                ui.separator();
                ui.label("Develop");
                ui.add(egui::Slider::new(&mut self.black, 0.0..=0.5).text("black").step_by(0.01));
                ui.add(egui::Slider::new(&mut self.white, 0.5..=1.0).text("white").step_by(0.01));
                ui.add(egui::Slider::new(&mut self.gamma, 0.2..=3.0).text("gamma").step_by(0.05));
                if ui.button("Develop (GPU)").clicked() {
                    self.develop();
                }

                ui.separator();
                if ui.button("Export PNG").clicked() {
                    self.export();
                }

                ui.separator();
                ui.label(egui::RichText::new(&self.status).small().color(egui::Color32::from_rgb(200, 200, 200)));
            });

        // Bottom histogram panel
        egui::Panel::bottom("histogram")
            .default_size(120.0)
            .show(ui, |ui| {
                ui.label("Histogram (luminance)");
                if self.histogram.is_empty() {
                    ui.label("-");
                    return;
                }
                let max = self.histogram.iter().copied().max().unwrap_or(1) as f32;
                let (rect, _) = ui.allocate_exact_size(ui.available_size(), egui::Sense::hover());
                let painter = ui.painter();
                let n = self.histogram.len();
                let bar_w = rect.width() / n as f32;
                for (i, &v) in self.histogram.iter().enumerate() {
                    let h = (v as f32 / max) * rect.height();
                    let x = rect.left() + i as f32 * bar_w;
                    let y = rect.bottom() - h;
                    painter.rect_filled(
                        egui::Rect::from_min_max(egui::pos2(x, y), egui::pos2(x + bar_w - 1.0, rect.bottom())),
                        0.0,
                        egui::Color32::from_rgb(120, 160, 220),
                    );
                }
            });

        // Center: image
        egui::CentralPanel::default_margins().show(ui, |ui| {
            ui.heading("Result");
            let frame = self.developed.as_ref().or(self.stacked.as_ref());
            if let Some(f) = frame {
                if self.texture_dirty || self.texture.is_none() {
                    let color_image = image::frame_to_egui(f);
                    let texture = ui.ctx().load_texture("result", color_image, egui::TextureOptions::default());
                    self.texture = Some(texture);
                    self.texture_dirty = false;
                }
                if let Some(tex) = &self.texture {
                    let size = egui::vec2(ui.available_width(), ui.available_height());
                    let aspect = f.width as f32 / f.height as f32;
                    let mut display = size;
                    if display.x / display.y > aspect {
                        display.x = display.y * aspect;
                    } else {
                        display.y = display.x / aspect;
                    }
                    ui.add(egui::Image::new(tex).fit_to_exact_size(display));
                }
            } else {
                ui.centered_and_justified(|ui| {
                    ui.label("No image yet - import frames, stack, then develop.");
                });
            }
        });

        ctx.request_repaint_after(std::time::Duration::from_millis(100));
    }
}

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Nebula")
            .with_inner_size([1280.0, 800.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Nebula",
        options,
        Box::new(|cc| Ok(Box::new(NebulaApp::new(cc)))),
    )
}
