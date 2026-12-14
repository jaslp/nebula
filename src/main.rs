//! Nebula - GPU-accelerated astrophotography stacking & develop.
//!
//! Workflow: import frames -> GPU stack -> develop (WB, levels, tone and color)
//! -> histogram/display -> export PNG.

mod gpu;
mod icons;
mod image;
mod masks;
mod project;
mod stacking;
mod theme;
#[allow(dead_code)] // Reference LUT helpers are covered by tests and the grid API.
mod tone;
#[allow(dead_code)] // public WB API; some helpers are exercised by tests only
mod wb;
mod wb_gains;
mod widgets;

use anyhow::Context;
use eframe::egui;
use gpu::{
    FlyingResult, FlyingSettings, Frame, GpuContext, LpSettings, StackTimings, TrailSettings,
};
use icons::Icon;
use masks::{BrushSettings, BrushTool, MaskKind, MaskLayer};
use project::ProjectFile;
use stacking::{GroundMask, StackMode};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};
use widgets::{ButtonKind, Track};

struct PendingStack {
    receiver: Receiver<anyhow::Result<(Frame, StackTimings, FlyingResult, Option<Frame>)>>,
    started_at: Instant,
}

struct PendingDevelop {
    receiver: Receiver<anyhow::Result<(Frame, Vec<u32>)>>,
    source_revision: u64,
}

struct PendingSkyDetection {
    receiver: Receiver<anyhow::Result<Vec<u8>>>,
    source_revision: u64,
    width: u32,
    height: u32,
}

#[derive(Clone, Copy)]
struct DevelopSettings {
    black: f32,
    white: f32,
    gamma: f32,
    vignette: f32,
    wb_temp: f32,
    wb_tint: f32,
    lp: LpSettings,
    tone: tone::DevelopAdjustments,
}

const LIVE_PREVIEW_MAX_DIMENSION: u32 = 1024;

/// Sampled mean luminance of a frame (subsampled for speed). Used by the
/// inferred Nebulb AutoTwilight gate to reject frames with an over-bright sky.
fn sampled_mean_luminance(frame: &Frame) -> f32 {
    let pixel_count = (frame.width as usize) * (frame.height as usize);
    if pixel_count == 0 {
        return 0.0;
    }
    let target = 4096.min(pixel_count);
    let stride = (pixel_count / target).max(1);
    let mut sum = 0.0;
    let mut count = 0usize;
    let mut idx = 0usize;
    while idx < pixel_count {
        let base = idx * 4;
        sum += 0.2126 * frame.pixels[base]
            + 0.7152 * frame.pixels[base + 1]
            + 0.0722 * frame.pixels[base + 2];
        count += 1;
        idx += stride;
    }
    if count == 0 {
        return 0.0;
    }
    sum / count as f32
}

struct NebulaApp {
    gpu: Option<Arc<GpuContext>>,
    gpu_error: Option<String>,
    frames: Arc<Vec<Frame>>,
    frame_paths: Vec<PathBuf>,
    stacked: Option<Frame>,
    mask_preview_source: Option<Arc<Frame>>,
    preview_source: Option<Arc<Frame>>,
    developed: Option<Frame>,
    preview_developed: Option<Frame>,
    pending_stack: Option<PendingStack>,
    pending_develop: Option<PendingDevelop>,
    pending_sky_detection: Option<PendingSkyDetection>,
    deferred_imports: Vec<PathBuf>,
    stack_mode: StackMode,
    master_index: Option<usize>,
    stacked_trails: Option<Frame>,
    stacked_raw: Option<Frame>,
    view_output: u32,
    freeze_ground: bool,
    ground_horizon: f32,
    ground_feather: f32,
    sigma: f32,
    flying_objects: bool,
    flying_sensitivity: f32,
    fill_gaps: bool,
    gap_size: f32,
    fading: bool,
    fading_method: u32,
    twilight: bool,
    twilight_threshold: f32,
    stray_light: bool,
    stray_factor: f32,
    trail_glow: f32,
    black: f32,
    white: f32,
    gamma: f32,
    vignette: f32,
    wb_temp: f32,
    wb_tint: f32,
    lp: LpSettings,
    tone: tone::DevelopAdjustments,
    status: String,
    texture: Option<egui::TextureHandle>,
    texture_dirty: bool,
    develop_due: Option<std::time::Instant>,
    preview_source_revision: u64,
    histogram: Vec<u32>,
    last_stack_ms: f32,
    last_stack_timings: Option<StackTimings>,
    brush_settings: BrushSettings,
    brush_settings_path: Option<PathBuf>,
    settings_error: Option<String>,
    active_mask: MaskKind,
    brush_tool: BrushTool,
    sky_mask: MaskLayer,
    horizon_mask: MaskLayer,
    flying_mask: Option<Vec<u32>>,
    mask_overlay_texture: Option<egui::TextureHandle>,
    mask_overlay_dirty: bool,
    mask_refinement_sensitivity: f32,
    mask_refine_due: Option<std::time::Instant>,
    sky_mask_dirty: bool,
    show_highlight_clipping: bool,
    show_shadow_clipping: bool,
    last_brush_position: Option<(u32, u32)>,
    last_overlay_update: Option<std::time::Instant>,
    horizon_dragging: bool,
    project_path: Option<PathBuf>,
    recent_projects: Vec<PathBuf>,
    export_settings: image::ExportSettings,
    source_exif: Option<Vec<u8>>,
    export_dialog_open: bool,
}

impl NebulaApp {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        theme::apply(&cc.egui_ctx);

        let (gpu, gpu_error) = match GpuContext::new() {
            Ok(Some(g)) => (Some(Arc::new(g)), None),
            Ok(None) => (None, Some("No GPU adapter found".to_string())),
            Err(e) => (None, Some(format!("GPU init failed: {e:#}"))),
        };
        let (brush_settings_path, brush_settings, settings_error) = match brush_settings_path() {
            Ok(path) => match BrushSettings::load(&path) {
                Ok(settings) => (Some(path), settings, None),
                Err(error) => (
                    Some(path),
                    BrushSettings::default(),
                    Some(format!("{error:#}")),
                ),
            },
            Err(error) => (None, BrushSettings::default(), Some(format!("{error:#}"))),
        };
        let recent_projects = project::load_recent();
        Self {
            gpu,
            gpu_error,
            frames: Arc::new(Vec::new()),
            frame_paths: Vec::new(),
            stacked: None,
            mask_preview_source: None,
            preview_source: None,
            developed: None,
            preview_developed: None,
            pending_stack: None,
            pending_develop: None,
            pending_sky_detection: None,
            deferred_imports: Vec::new(),
            stack_mode: StackMode::Sky,
            master_index: None,
            stacked_trails: None,
            stacked_raw: None,
            view_output: 0,
            freeze_ground: false,
            ground_horizon: 0.65,
            ground_feather: 0.02,
            sigma: 2.5,
            flying_objects: false,
            flying_sensitivity: 2.0,
            fill_gaps: false,
            gap_size: 4.0,
            fading: false,
            fading_method: 0,
            twilight: false,
            twilight_threshold: 0.35,
            stray_light: false,
            stray_factor: 2.0,
            trail_glow: 0.0,
            black: 0.0,
            white: 1.0,
            gamma: 1.0,
            vignette: 0.0,
            wb_temp: 0.0,
            wb_tint: 0.0,
            lp: LpSettings::default(),
            tone: tone::DevelopAdjustments::default(),
            status: "Listo para importar".to_string(),
            texture: None,
            texture_dirty: false,
            develop_due: None,
            preview_source_revision: 0,
            histogram: Vec::new(),
            last_stack_ms: 0.0,
            last_stack_timings: None,
            brush_settings,
            brush_settings_path,
            settings_error,
            active_mask: MaskKind::Sky,
            brush_tool: BrushTool::Add,
            sky_mask: MaskLayer::new([60, 190, 255]),
            horizon_mask: MaskLayer::new([255, 170, 55]),
            flying_mask: None,
            mask_overlay_texture: None,
            mask_overlay_dirty: true,
            mask_refinement_sensitivity: 0.5,
            mask_refine_due: None,
            sky_mask_dirty: false,
            show_highlight_clipping: false,
            show_shadow_clipping: false,
            last_brush_position: None,
            last_overlay_update: None,
            horizon_dragging: false,
            project_path: None,
            recent_projects,
            export_settings: image::ExportSettings::default(),
            source_exif: None,
            export_dialog_open: false,
        }
    }

    fn active_mask_mut(&mut self) -> &mut MaskLayer {
        match self.active_mask {
            MaskKind::Sky => &mut self.sky_mask,
            MaskKind::Horizon => &mut self.horizon_mask,
        }
    }

    fn ensure_mask_dimensions(&mut self, width: u32, height: u32) -> anyhow::Result<()> {
        let changed = self.sky_mask.width != width
            || self.sky_mask.height != height
            || self.horizon_mask.width != width
            || self.horizon_mask.height != height;
        self.sky_mask.ensure_dimensions(width, height)?;
        self.horizon_mask.ensure_dimensions(width, height)?;
        if changed {
            self.mask_overlay_dirty = true;
        }
        Ok(())
    }

    fn save_brush_settings(&mut self) {
        let Some(path) = self.brush_settings_path.as_ref() else {
            return;
        };
        match self.brush_settings.save(path) {
            Ok(()) => self.settings_error = None,
            Err(error) => self.settings_error = Some(format!("{error:#}")),
        }
    }

    fn develop_settings(&self) -> DevelopSettings {
        DevelopSettings {
            black: self.black,
            white: self.white,
            gamma: self.gamma,
            vignette: self.vignette,
            wb_temp: self.wb_temp,
            wb_tint: self.wb_tint,
            lp: self.lp,
            tone: self.tone,
        }
    }

    fn refine_sky_mask_and_restack(&mut self) {
        self.mask_refine_due = None;
        let Some(source) = self
            .stacked
            .as_ref()
            .or_else(|| self.frames.first())
            .cloned()
        else {
            self.status = "Importa imágenes antes de refinar la máscara de cielo".to_string();
            return;
        };
        if let Err(error) = self
            .sky_mask
            .refine(&source, self.mask_refinement_sensitivity)
        {
            self.status = format!("Error al refinar la máscara de cielo: {error:#}");
            return;
        }
        self.sky_mask_dirty = true;
        self.mask_overlay_dirty = true;
        self.stack();
    }

    fn clear_active_mask(&mut self) {
        if self.pending_sky_detection.is_some() {
            self.status =
                "Espera a que termine la detección antes de editar la máscara".to_string();
            return;
        }
        self.active_mask_mut().clear();
        self.mask_overlay_dirty = true;
        self.last_brush_position = None;
        if self.active_mask == MaskKind::Sky {
            self.sky_mask_dirty = true;
            if !self.frames.is_empty() {
                self.stack();
            }
        }
    }

    fn import_files(&mut self) {
        let paths = rfd::FileDialog::new()
            .add_filter("Imagenes y RAW", &image::supported_extensions())
            .pick_files();
        if let Some(paths) = paths {
            self.import_paths(paths);
        }
    }

    fn import_folder(&mut self) {
        if let Some(path) = rfd::FileDialog::new().pick_folder() {
            self.import_paths(vec![path]);
        }
    }

    fn import_paths(&mut self, paths: Vec<PathBuf>) {
        let paths = match image::collect_supported_files(&paths) {
            Ok(paths) => paths,
            Err(error) => {
                self.status = format!("No se pudo leer la selección: {error:#}");
                return;
            }
        };
        if paths.is_empty() {
            self.status = "No se encontraron imágenes compatibles".to_string();
            return;
        }

        let mut loaded = 0usize;
        let mut errors = Vec::new();
        for p in paths {
            if self.frame_paths.contains(&p) {
                continue;
            }
            match image::load_frame(&p) {
                Ok(f) => {
                    Arc::make_mut(&mut self.frames).push(f);
                    self.frame_paths.push(p.clone());
                    loaded += 1;
                    if self.source_exif.is_none() {
                        self.source_exif = image::capture_exif(&p);
                    }
                }
                Err(e) => errors.push(format!("{:?}: {e:#}", p)),
            }
        }
        self.status = if loaded == 0 && errors.is_empty() {
            "Las imágenes seleccionadas ya están en la sesión".to_string()
        } else if errors.is_empty() {
            format!("Se agregaron {loaded} imagen(es)")
        } else {
            let detail = errors
                .iter()
                .take(3)
                .cloned()
                .collect::<Vec<_>>()
                .join("; ");
            let more = if errors.len() > 3 {
                format!("; y {} más", errors.len() - 3)
            } else {
                String::new()
            };
            format!(
                "Se agregaron {loaded}; {} error(es): {detail}{more}",
                errors.len()
            )
        };
        if loaded > 0 {
            self.stacked = None;
            self.mask_preview_source = None;
            self.preview_source = None;
            self.developed = None;
            self.preview_developed = None;
            self.pending_sky_detection = None;
            self.preview_source_revision = self.preview_source_revision.wrapping_add(1);
            self.texture_dirty = true;
            self.develop_due = None;
            if let Err(error) = self.refresh_preview_source() {
                self.status = format!("Error al preparar vista previa: {error:#}");
            }
        }
    }

    fn refresh_preview_source(&mut self) -> anyhow::Result<()> {
        let source = self.active_stacked().or_else(|| self.frames.first());
        let mask_preview = source
            .map(|source| {
                image::frame_to_linear_preview(source, LIVE_PREVIEW_MAX_DIMENSION).map(Arc::new)
            })
            .transpose()?;
        self.preview_source = development_source(self.active_stacked(), &self.frames)
            .and(mask_preview.as_ref().map(Arc::clone));
        self.mask_preview_source = mask_preview;
        Ok(())
    }

    fn start_sky_detection(&mut self) {
        if self.pending_stack.is_some()
            || self.pending_develop.is_some()
            || self.pending_sky_detection.is_some()
            || self.mask_refine_due.is_some()
        {
            self.status =
                "Espera a que termine el cálculo actual antes de detectar el cielo".to_string();
            return;
        }
        let Some(preview) = self.mask_preview_source.as_ref().map(Arc::clone) else {
            self.status = "Importa una imagen antes de detectar el cielo".to_string();
            return;
        };
        let Some(source) = self.active_stacked().or_else(|| self.frames.first()) else {
            self.status = "Importa una imagen antes de detectar el cielo".to_string();
            return;
        };
        let (width, height) = (source.width, source.height);
        if let Err(error) = self.sky_mask.ensure_dimensions(width, height) {
            self.status = format!("Dimensiones de máscara no válidas: {error:#}");
            return;
        }

        let (sender, receiver) = mpsc::channel();
        let source_revision = self.preview_source_revision;
        let worker = std::thread::Builder::new()
            .name("nebula-sky-detection".to_string())
            .spawn(move || {
                let result = masks::detect_sky_mask(&preview, width, height)
                    .context("no se pudo detectar el contorno del cielo");
                let _ = sender.send(result);
            });
        match worker {
            Ok(_) => {
                self.pending_sky_detection = Some(PendingSkyDetection {
                    receiver,
                    source_revision,
                    width,
                    height,
                });
                self.status = "Detectando automáticamente el cielo…".to_string();
            }
            Err(error) => {
                self.status = format!("No se pudo iniciar la detección del cielo: {error}");
            }
        }
    }

    fn schedule_develop(&mut self) {
        if self.preview_source.is_some() {
            self.developed = None;
            self.texture_dirty = true;
            if self.develop_due.is_none() {
                self.develop_due = Some(Instant::now() + Duration::from_millis(32));
            }
        }
    }

    /// Active output frame: for Complete mode the view toggle picks between
    /// the aligned sky stack and the trail composition.
    fn active_stacked(&self) -> Option<&Frame> {
        if self.stack_mode == StackMode::Complete && self.view_output == 1 {
            if let Some(trails) = self.stacked_trails.as_ref() {
                return Some(trails);
            }
        }
        self.stacked.as_ref()
    }

    /// Re-fuse the master image from the raw stack (horizon/feather changed
    /// after stacking).
    fn refuse_master(&mut self) {
        let Some(gpu) = self.gpu.as_ref() else {
            return;
        };
        let Some(idx) = self.master_index else {
            return;
        };
        let Some(raw) = self.stacked_raw.as_ref() else {
            return;
        };
        if idx >= self.frames.len() {
            return;
        }
        let master = &self.frames[idx];
        match gpu.composite_master(raw, master, self.ground_horizon, self.ground_feather) {
            Ok(fused) => {
                self.stacked = Some(fused);
                self.texture_dirty = true;
                self.mask_overlay_dirty = true;
                self.preview_source_revision = self.preview_source_revision.wrapping_add(1);
                self.schedule_develop();
            }
            Err(error) => {
                self.status = format!("Error al re-fusionar imagen maestra: {error:#}");
            }
        }
    }

    fn clear_frames(&mut self) {
        self.frames = Arc::new(Vec::new());
        self.frame_paths.clear();
        self.master_index = None;
        self.stacked = None;
        self.stacked_trails = None;
        self.stacked_raw = None;
        self.view_output = 0;
        self.mask_preview_source = None;
        self.preview_source = None;
        self.developed = None;
        self.preview_developed = None;
        self.preview_source_revision = self.preview_source_revision.wrapping_add(1);
        self.pending_sky_detection = None;
        self.texture_dirty = true;
        self.mask_overlay_dirty = true;
        self.develop_due = None;
        self.mask_refine_due = None;
        self.sky_mask.clear();
        self.horizon_mask.clear();
        self.sky_mask_dirty = false;
        self.histogram.clear();
        self.status = "Sesión vaciada".to_string();
    }

    fn stack(&mut self) {
        if self.pending_sky_detection.is_some() {
            self.status =
                "Espera a que termine la detección del cielo antes de procesar".to_string();
            return;
        }
        if self.pending_stack.is_some() {
            return;
        }
        if self.pending_develop.is_some() {
            self.status = "Espera a que termine la vista previa antes de apilar".to_string();
            return;
        }
        if self.frames.is_empty() {
            self.status = "Importa imágenes primero".to_string();
            return;
        }
        if let Err(error) = self.ensure_mask_dimensions(self.frames[0].width, self.frames[0].height)
        {
            self.status = format!("Dimensiones de máscara no válidas: {error:#}");
            return;
        }
        let Some(gpu) = self.gpu.as_ref() else {
            self.status = "No hay una GPU disponible".to_string();
            return;
        };
        let gpu = Arc::clone(gpu);
        let frames = Arc::clone(&self.frames);
        let frame_count = frames.len();
        let sigma = self.sigma;
        let mode = self.stack_mode;
        let flying = FlyingSettings {
            enabled: self.flying_objects,
            sensitivity: self.flying_sensitivity,
        };
        let trails = TrailSettings {
            fading: self.fading,
            fading_method: self.fading_method,
        };
        // Nebulb AutoTwilightDetection (inferred): drop frames whose sky is too
        // bright (twilight). Sampled mean luminance gate; if all frames would be
        // dropped, keep all to avoid an empty stack.
        let filtered: Option<Vec<Frame>> = if self.twilight {
            let threshold = self.twilight_threshold;
            let mut kept = Vec::new();
            for frame in frames.iter() {
                if sampled_mean_luminance(frame) <= threshold {
                    kept.push(frame.clone());
                }
            }
            if kept.is_empty() { None } else { Some(kept) }
        } else {
            None
        };
        let ground_mask = self.freeze_ground.then_some(GroundMask {
            horizon: self.ground_horizon,
            feather: self.ground_feather,
        });
        let sky_mask = self
            .sky_mask
            .pixels
            .iter()
            .any(|value| *value > 0)
            .then(|| self.sky_mask.pixels.clone());
        let (sender, receiver) = mpsc::channel();
        let started_at = Instant::now();
        let worker = std::thread::Builder::new()
            .name("nebula-stack".to_string())
            .spawn(move || {
                let src: &[Frame] = filtered.as_deref().unwrap_or(frames.as_slice());
                let result = (|| -> anyhow::Result<(Frame, StackTimings, FlyingResult, Option<Frame>)> {
                    let primary_mode =
                        if mode == StackMode::Complete { StackMode::Sky } else { mode };
                    let (mut frame, timings, flying) =
                        gpu.stack(src, sigma, primary_mode, ground_mask, &flying, &trails)?;
                    if let Some(mask) = sky_mask {
                        stacking::apply_sky_mask(&mut frame, &frames[0], &mask)?;
                    }
                    let secondary = if mode == StackMode::Complete {
                        let (trail_frame, _, _) = gpu.stack(
                            src,
                            sigma,
                            StackMode::Trails,
                            None,
                            &FlyingSettings::default(),
                            &trails,
                        )?;
                        Some(trail_frame)
                    } else {
                        None
                    };
                    Ok((frame, timings, flying, secondary))
                })();
                let _ = sender.send(result);
            });
        match worker {
            Ok(_) => {
                self.develop_due = None;
                self.preview_source_revision = self.preview_source_revision.wrapping_add(1);
                self.mask_refine_due = None;
                self.pending_stack = Some(PendingStack {
                    receiver,
                    started_at,
                });
                self.status = format!("Apilando {frame_count} imágenes…");
            }
            Err(error) => {
                self.status = format!("No se pudo iniciar el apilado: {error}");
            }
        }
    }

    fn finish_stack(
        &mut self,
        result: anyhow::Result<(Frame, StackTimings, FlyingResult, Option<Frame>)>,
        elapsed_ms: f32,
    ) {
        match result {
            Ok((f, timings, flying, secondary)) => {
                self.last_stack_ms = elapsed_ms;
                self.last_stack_timings = Some(timings);
                self.stacked_raw = Some(f.clone());
                self.stacked = Some(f);
                self.stacked_trails = secondary;
                self.flying_mask = if flying.mask.is_empty() {
                    None
                } else {
                    Some(flying.mask)
                };
                if self.stray_light {
                    if let Some(gpu) = self.gpu.as_ref() {
                        if let Some(base) = self.stacked.as_ref() {
                            match gpu.suppress_stray_light(base, self.stray_factor) {
                                Ok(cleaned) => self.stacked = Some(cleaned),
                                Err(error) => {
                                    self.status =
                                        format!("Error al suprimir luz parásita: {error:#}")
                                }
                            }
                        }
                    }
                }
                if self.stack_mode == StackMode::Trails && self.fill_gaps {
                    if let (Some(gpu), Some(mask)) = (self.gpu.as_ref(), self.flying_mask.as_ref())
                    {
                        if let Some(base) = self.stacked.as_ref() {
                            match gpu.fill_gaps(base, mask, self.gap_size as u32) {
                                Ok(filled) => self.stacked = Some(filled),
                                Err(error) => {
                                    self.status = format!("Error al rellenar huecos: {error:#}")
                                }
                            }
                        }
                    }
                }
                if self.stack_mode == StackMode::Trails && self.trail_glow > 0.0 {
                    if let (Some(gpu), Some(base)) = (self.gpu.as_ref(), self.stacked.as_ref()) {
                        match gpu.trail_glow(base, self.trail_glow, 4) {
                            Ok(glowed) => self.stacked = Some(glowed),
                            Err(error) => {
                                self.status = format!("Error al aplicar resplandor: {error:#}")
                            }
                        }
                    }
                }
                if self.stack_mode == StackMode::Sky {
                    if let (Some(gpu), Some(idx), Some(base)) =
                        (self.gpu.as_ref(), self.master_index, self.stacked.as_ref())
                    {
                        if idx < self.frames.len() {
                            match gpu.composite_master(
                                base,
                                &self.frames[idx],
                                self.ground_horizon,
                                self.ground_feather,
                            ) {
                                Ok(fused) => self.stacked = Some(fused),
                                Err(error) => {
                                    self.status =
                                        format!("Error al fusionar imagen maestra: {error:#}")
                                }
                            }
                        }
                    }
                }
                self.preview_source = None;
                self.developed = None;
                self.preview_developed = None;
                self.texture_dirty = true;
                self.mask_overlay_dirty = true;
                self.sky_mask_dirty = false;
                if let Err(error) = self.refresh_preview_source() {
                    self.status = format!("Error al preparar vista previa: {error:#}");
                    return;
                }
                self.schedule_develop();
                let operation = match self.stack_mode {
                    StackMode::Sky => "Alineadas y apiladas",
                    StackMode::Trails => "Compuestas para trazas",
                    StackMode::Complete => "Completo: puntuales + trazas",
                };
                if self.flying_objects && flying.counts.total > 0 {
                    self.status = format!(
                        "{operation} {} imágenes en {:.0} ms — voladores: {} meteoros, {} satélites, {} fantasmas",
                        self.frames.len(),
                        self.last_stack_ms,
                        flying.counts.meteor,
                        flying.counts.satellite,
                        flying.counts.ghost
                    );
                } else {
                    self.status = format!(
                        "{operation} {} imágenes en {:.0} ms",
                        self.frames.len(),
                        self.last_stack_ms
                    );
                }
            }
            Err(error) => self.status = format!("Error al apilar: {error:#}"),
        }
    }

    fn develop(&mut self) {
        self.develop_due = None;
        if self.pending_develop.is_some() {
            self.status =
                "Espera a que termine la vista previa antes del revelado completo".to_string();
            return;
        }
        let Some(gpu) = self.gpu.as_ref() else {
            self.status = "No hay una GPU disponible".to_string();
            return;
        };
        let Some(source) = development_source(self.active_stacked(), &self.frames) else {
            self.status = "Importa una imagen o apila varias antes de revelar".to_string();
            return;
        };
        match develop_frame(
            gpu,
            source,
            self.develop_settings(),
            Some(&self.sky_mask.pixels),
        ) {
            Ok(f) => {
                self.histogram = image::luminance_histogram(&f, 256);
                self.developed = Some(f);
                self.preview_developed = None;
                self.texture_dirty = true;
                self.mask_overlay_dirty = true;
                self.status = "Revelado completo listo para exportar".to_string();
            }
            Err(e) => self.status = format!("Error al revelar: {e:#}"),
        }
    }

    fn start_preview_develop(&mut self) {
        self.develop_due = None;
        let Some(gpu) = self.gpu.as_ref().map(Arc::clone) else {
            self.status = "No hay una GPU disponible".to_string();
            return;
        };
        let Some(source) = self.preview_source.as_ref().map(Arc::clone) else {
            return;
        };
        let (sender, receiver) = mpsc::channel();
        let source_revision = self.preview_source_revision;
        let settings = self.develop_settings();
        // The preview source is a downscaled frame (<=1024px) while the sky mask
        // is full-resolution. Passing the full-res mask to a preview-sized frame
        // would hit the mask-length fallback (all pixels = 1) and darken the whole
        // image, so resample the mask to the preview dimensions first.
        let sky: Option<Vec<u8>> = if self.sky_mask.pixels.iter().any(|value| *value > 0) {
            Some(masks::downsample_mask(
                &self.sky_mask.pixels,
                self.sky_mask.width,
                self.sky_mask.height,
                source.width,
                source.height,
            ))
        } else {
            None
        };
        let worker = std::thread::Builder::new()
            .name("nebula-preview-develop".to_string())
            .spawn(move || {
                let result =
                    develop_preview_frame(&gpu, &source, settings, sky.as_deref()).map(|frame| {
                        let histogram = image::luminance_histogram(&frame, 256);
                        (frame, histogram)
                    });
                let _ = sender.send(result);
            });
        match worker {
            Ok(_) => {
                self.pending_develop = Some(PendingDevelop {
                    receiver,
                    source_revision,
                });
            }
            Err(error) => {
                self.status = format!("No se pudo iniciar la vista previa: {error}");
            }
        }
    }

    // ---- Sesión de proyecto ----

    fn window_title(&self) -> String {
        match &self.project_path {
            Some(path) => match path.file_name() {
                Some(name) => format!("Nebula — {}", name.to_string_lossy()),
                None => "Nebula".to_string(),
            },
            None => "Nebula".to_string(),
        }
    }

    fn update_window_title(&self, ctx: &egui::Context) {
        ctx.send_viewport_cmd(egui::ViewportCommand::Title(self.window_title()));
    }

    fn new_project(&mut self, ctx: &egui::Context) {
        self.frames = Arc::new(Vec::new());
        self.frame_paths = Vec::new();
        self.stacked = None;
        self.mask_preview_source = None;
        self.preview_source = None;
        self.developed = None;
        self.preview_developed = None;
        self.pending_stack = None;
        self.pending_develop = None;
        self.pending_sky_detection = None;
        self.deferred_imports = Vec::new();
        self.stack_mode = StackMode::Sky;
        self.master_index = None;
        self.stacked_trails = None;
        self.stacked_raw = None;
        self.view_output = 0;
        self.freeze_ground = false;
        self.ground_horizon = 0.65;
        self.ground_feather = 0.02;
        self.sigma = 2.5;
        self.flying_objects = false;
        self.flying_sensitivity = 2.0;
        self.fill_gaps = false;
        self.gap_size = 4.0;
        self.fading = false;
        self.fading_method = 0;
        self.twilight = false;
        self.twilight_threshold = 0.35;
        self.stray_light = false;
        self.stray_factor = 2.0;
        self.trail_glow = 0.0;
        self.black = 0.0;
        self.white = 1.0;
        self.gamma = 1.0;
        self.vignette = 0.0;
        self.wb_temp = 0.0;
        self.wb_tint = 0.0;
        self.lp = LpSettings::default();
        self.tone = tone::DevelopAdjustments::default();
        self.status = "Listo para importar".to_string();
        self.texture_dirty = true;
        self.develop_due = None;
        self.preview_source_revision = self.preview_source_revision.wrapping_add(1);
        self.histogram = Vec::new();
        self.last_stack_ms = 0.0;
        self.last_stack_timings = None;
        self.sky_mask = MaskLayer::new([60, 190, 255]);
        self.horizon_mask = MaskLayer::new([255, 170, 55]);
        self.mask_overlay_dirty = true;
        self.mask_refinement_sensitivity = 0.5;
        self.mask_refine_due = None;
        self.sky_mask_dirty = false;
        self.active_mask = MaskKind::Sky;
        self.brush_tool = BrushTool::Add;
        self.project_path = None;
        self.update_window_title(ctx);
    }

    fn open_project_dialog(&mut self, ctx: &egui::Context) {
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("Proyecto Nebula", &["nebula"])
            .pick_file()
        {
            self.load_project(ctx, &path);
        }
    }

    fn load_project(&mut self, ctx: &egui::Context, path: &Path) {
        let file = match project::ProjectFile::read_from(path) {
            Ok(file) => file,
            Err(e) => {
                self.status = format!("Error al abrir el proyecto: {e:#}");
                return;
            }
        };
        let count = file.frames.len();
        match self.apply_project(file) {
            Ok(()) => {
                self.project_path = Some(path.to_path_buf());
                self.remember_project(path);
                self.update_window_title(ctx);
                self.status = format!("Proyecto abierto: {count} imagen(es)");
            }
            Err(e) => self.status = format!("Error al cargar las imágenes del proyecto: {e:#}"),
        }
    }

    fn apply_project(&mut self, file: project::ProjectFile) -> anyhow::Result<()> {
        let mut frames = Vec::with_capacity(file.frames.len());
        let mut paths = Vec::new();
        for p in &file.frames {
            frames.push(image::load_frame(p)?);
            paths.push(p.clone());
        }
        self.frames = Arc::new(frames);
        self.frame_paths = paths;
        self.stack_mode = file.stack_mode;
        self.master_index = file.master_index.filter(|i| *i < self.frames.len());
        self.freeze_ground = file.freeze_ground;
        self.ground_horizon = file.ground_horizon;
        self.ground_feather = file.ground_feather;
        self.sigma = file.sigma;
        self.flying_objects = file.flying_objects;
        self.flying_sensitivity = file.flying_sensitivity;
        self.fill_gaps = file.fill_gaps;
        self.gap_size = file.gap_size;
        self.fading = file.fading;
        self.fading_method = file.fading_method;
        self.twilight = file.twilight;
        self.twilight_threshold = file.twilight_threshold;
        self.stray_light = file.stray_light;
        self.stray_factor = file.stray_factor;
        self.trail_glow = file.trail_glow;
        self.black = file.black;
        self.white = file.white;
        self.gamma = file.gamma;
        self.vignette = file.vignette;
        self.wb_temp = file.wb_temp;
        self.wb_tint = file.wb_tint;
        self.lp = file.lp;
        self.tone = file.tone;
        if let Some(save) = file.sky_mask.as_ref().filter(|m| {
            self.frames
                .first()
                .is_some_and(|f| f.width == m.width && f.height == m.height)
        }) {
            save.apply(&mut self.sky_mask);
        }
        if let Some(save) = file.horizon_mask.as_ref().filter(|m| {
            self.frames
                .first()
                .is_some_and(|f| f.width == m.width && f.height == m.height)
        }) {
            save.apply(&mut self.horizon_mask);
        }
        self.stacked = None;
        self.mask_preview_source = None;
        self.preview_source = None;
        self.developed = None;
        self.preview_developed = None;
        self.pending_stack = None;
        self.pending_develop = None;
        self.pending_sky_detection = None;
        self.preview_source_revision = self.preview_source_revision.wrapping_add(1);
        self.texture_dirty = true;
        self.develop_due = None;
        self.mask_overlay_dirty = true;
        self.sky_mask_dirty = false;
        if let Err(error) = self.refresh_preview_source() {
            self.status = format!("Error al preparar vista previa: {error:#}");
        }
        Ok(())
    }

    fn save_project(&mut self, ctx: &egui::Context) {
        let path = match self.project_path.clone() {
            Some(path) => Some(path),
            None => rfd::FileDialog::new()
                .add_filter("Proyecto Nebula", &["nebula"])
                .set_file_name("proyecto.nebula")
                .save_file(),
        };
        if let Some(path) = path {
            self.write_project(ctx, &path);
        }
    }

    fn save_project_as(&mut self, ctx: &egui::Context) {
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("Proyecto Nebula", &["nebula"])
            .set_file_name("proyecto.nebula")
            .save_file()
        {
            self.write_project(ctx, &path);
        }
    }

    fn write_project(&mut self, ctx: &egui::Context, path: &Path) {
        let project = ProjectFile {
            frames: self.frame_paths.clone(),
            stack_mode: self.stack_mode,
            master_index: self.master_index,
            freeze_ground: self.freeze_ground,
            ground_horizon: self.ground_horizon,
            ground_feather: self.ground_feather,
            sigma: self.sigma,
            flying_objects: self.flying_objects,
            flying_sensitivity: self.flying_sensitivity,
            fill_gaps: self.fill_gaps,
            gap_size: self.gap_size,
            fading: self.fading,
            fading_method: self.fading_method,
            twilight: self.twilight,
            twilight_threshold: self.twilight_threshold,
            stray_light: self.stray_light,
            stray_factor: self.stray_factor,
            trail_glow: self.trail_glow,
            black: self.black,
            white: self.white,
            gamma: self.gamma,
            vignette: self.vignette,
            wb_temp: self.wb_temp,
            wb_tint: self.wb_tint,
            lp: self.lp,
            tone: self.tone,
            sky_mask: project::MaskSave::from_layer(Some(&self.sky_mask)),
            horizon_mask: project::MaskSave::from_layer(Some(&self.horizon_mask)),
        };
        match project.write_to(path) {
            Ok(()) => {
                self.project_path = Some(path.to_path_buf());
                self.remember_project(path);
                self.update_window_title(ctx);
                self.status = format!("Proyecto guardado: {}", path.display());
            }
            Err(e) => self.status = format!("Error al guardar el proyecto: {e:#}"),
        }
    }

    fn remember_project(&mut self, path: &Path) {
        let mut list = std::mem::take(&mut self.recent_projects);
        list.retain(|p| p != path);
        list.insert(0, path.to_path_buf());
        list.truncate(project::RECENT_MAX);
        self.recent_projects = list;
        project::save_recent(&self.recent_projects);
    }

    fn clear_recent_projects(&mut self) {
        self.recent_projects.clear();
        project::save_recent(&[]);
    }

    fn export(&mut self) {
        if self.developed.is_none() {
            self.develop();
        }
        let Some(frame) = self.developed.clone() else {
            return;
        };
        let settings = self.export_settings;
        let exif = if settings.metadata == image::Metadata::All {
            self.source_exif.as_deref()
        } else {
            None
        };
        let Some(path) = rfd::FileDialog::new()
            .add_filter(
                settings.format.description(),
                &[settings.format.extension()],
            )
            .set_file_name(format!("nebula_export.{}", settings.format.extension()))
            .save_file()
        else {
            return;
        };
        match image::save_frame(&frame, &path, &settings, exif) {
            Ok(()) => {
                self.status = format!(
                    "Exported {:?} · {} · {} · {}",
                    path,
                    settings.format.description(),
                    settings.color_space.description(),
                    if settings.format == image::ExportFormat::Jpeg {
                        8
                    } else {
                        settings.bit_depth.bits()
                    }
                )
            }
            Err(e) => self.status = format!("Export failed: {e:#}"),
        }
    }
    fn export_controls_ui(&mut self, ui: &mut egui::Ui) {
        let format_selected = match self.export_settings.format {
            image::ExportFormat::Png => 0,
            image::ExportFormat::Tiff => 1,
            image::ExportFormat::Jpeg => 2,
        };
        if let Some(i) = widgets::segmented(
            ui,
            &[
                (Some(Icon::Image), "PNG"),
                (Some(Icon::Image), "TIFF"),
                (Some(Icon::Image), "JPG"),
            ],
            format_selected,
        ) {
            self.export_settings.format = match i {
                0 => image::ExportFormat::Png,
                1 => image::ExportFormat::Tiff,
                _ => image::ExportFormat::Jpeg,
            };
        }
        if self.export_settings.format == image::ExportFormat::Jpeg {
            let mut quality = self.export_settings.jpeg_quality as f32;
            widgets::slider(
                ui,
                "Calidad",
                &mut quality,
                1.0..=100.0,
                100.0,
                0,
                Track::Plain,
            );
            self.export_settings.jpeg_quality = quality.round() as u8;
        }
        if self.export_settings.format != image::ExportFormat::Jpeg {
            let depth_selected = match self.export_settings.bit_depth {
                image::BitDepth::Bits8 => 0,
                image::BitDepth::Bits16 => 1,
            };
            if let Some(i) = widgets::segmented(
                ui,
                &[
                    (Some(Icon::Sliders), "8 bits"),
                    (Some(Icon::Sliders), "16 bits"),
                ],
                depth_selected,
            ) {
                self.export_settings.bit_depth = if i == 0 {
                    image::BitDepth::Bits8
                } else {
                    image::BitDepth::Bits16
                };
            }
        }
        let space_selected = match self.export_settings.color_space {
            image::ColorSpace::Srgb => 0,
            image::ColorSpace::AdobeRgb => 1,
        };
        if let Some(i) = widgets::segmented(
            ui,
            &[
                (Some(Icon::Palette), "sRGB"),
                (Some(Icon::Palette), "Adobe RGB"),
            ],
            space_selected,
        ) {
            self.export_settings.color_space = if i == 0 {
                image::ColorSpace::Srgb
            } else {
                image::ColorSpace::AdobeRgb
            };
        }
        let meta_selected = match self.export_settings.metadata {
            image::Metadata::None => 0,
            image::Metadata::All => 1,
        };
        if let Some(i) = widgets::segmented(
            ui,
            &[
                (Some(Icon::Trash), "Sin metadatos"),
                (Some(Icon::Eye), "Exportar todo"),
            ],
            meta_selected,
        ) {
            self.export_settings.metadata = if i == 0 {
                image::Metadata::None
            } else {
                image::Metadata::All
            };
        }
        let mut scale = self.export_settings.scale * 100.0;
        widgets::slider(
            ui,
            "Escala",
            &mut scale,
            10.0..=100.0,
            100.0,
            0,
            Track::Plain,
        );
        self.export_settings.scale = scale / 100.0;
        let resample_selected = match self.export_settings.resample {
            image::Resample::Auto => 0,
            image::Resample::Nearest => 1,
            image::Resample::Smooth => 2,
        };
        if let Some(i) = widgets::segmented(
            ui,
            &[
                (Some(Icon::Sliders), "Automático"),
                (Some(Icon::Sliders), "Próximo"),
                (Some(Icon::Sliders), "Suave"),
            ],
            resample_selected,
        ) {
            self.export_settings.resample = match i {
                1 => image::Resample::Nearest,
                2 => image::Resample::Smooth,
                _ => image::Resample::Auto,
            };
        }
        let (out_w, out_h) = if let Some(f) = &self.developed {
            image::scaled_dimensions(f.width, f.height, self.export_settings.scale)
        } else {
            (0, 0)
        };
        widgets::hint(
            ui,
            if out_w > 0 {
                format!(
                    "{} × {} px · {} · {} · {} bits",
                    out_w,
                    out_h,
                    self.export_settings.format.description(),
                    self.export_settings.color_space.description(),
                    if self.export_settings.format == image::ExportFormat::Jpeg {
                        8
                    } else {
                        self.export_settings.bit_depth.bits()
                    }
                )
            } else if self.developed.is_some() {
                format!("Listo: {}", self.export_settings.format.description())
            } else {
                "Se revelará a resolución completa al exportar.".to_string()
            },
        );
    }
}

impl eframe::App for NebulaApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let dropped_paths = ctx.input(|input| {
            input
                .raw
                .dropped_files
                .iter()
                .map(|file| file.path().to_path_buf())
                .collect::<Vec<_>>()
        });
        if !dropped_paths.is_empty() {
            if self.pending_stack.is_some() {
                self.deferred_imports.extend(dropped_paths);
            } else {
                self.import_paths(dropped_paths);
            }
        }
        if let Some(pending) = self.pending_stack.take() {
            match pending.receiver.try_recv() {
                Ok(result) => {
                    self.finish_stack(result, pending.started_at.elapsed().as_secs_f32() * 1000.0)
                }
                Err(TryRecvError::Empty) => {
                    self.pending_stack = Some(pending);
                    ctx.request_repaint_after(Duration::from_millis(100));
                }
                Err(TryRecvError::Disconnected) => {
                    self.status =
                        "El proceso de apilado terminó sin devolver un resultado".to_string();
                }
            }
        }
        if self.pending_stack.is_none() && !self.deferred_imports.is_empty() {
            let deferred_imports = std::mem::take(&mut self.deferred_imports);
            self.import_paths(deferred_imports);
        }
        if let Some(pending) = self.pending_sky_detection.take() {
            match pending.receiver.try_recv() {
                Ok(result) => {
                    if pending.source_revision == self.preview_source_revision {
                        match result {
                            Ok(pixels) => {
                                let update = self
                                    .sky_mask
                                    .ensure_dimensions(pending.width, pending.height)
                                    .and_then(|()| self.sky_mask.replace_selection(&pixels));
                                match update {
                                    Ok(()) => {
                                        self.active_mask = MaskKind::Sky;
                                        self.sky_mask_dirty = true;
                                        self.mask_overlay_dirty = true;
                                        self.status = "Cielo detectado. Corrige con los pinceles Añadir y Borrar."
                                            .to_string();
                                    }
                                    Err(error) => {
                                        self.status = format!(
                                            "No se pudo aplicar la máscara automática: {error:#}"
                                        );
                                    }
                                }
                            }
                            Err(error) => {
                                self.status = format!("Error al detectar el cielo: {error:#}");
                            }
                        }
                    }
                }
                Err(TryRecvError::Empty) => {
                    self.pending_sky_detection = Some(pending);
                    ctx.request_repaint_after(Duration::from_millis(16));
                }
                Err(TryRecvError::Disconnected) => {
                    if pending.source_revision == self.preview_source_revision {
                        self.status =
                            "La detección del cielo terminó sin devolver un resultado".to_string();
                    }
                }
            }
        }
        if let Some(pending) = self.pending_develop.take() {
            match pending.receiver.try_recv() {
                Ok(result) => {
                    if pending.source_revision == self.preview_source_revision {
                        match result {
                            Ok((frame, histogram)) => {
                                self.preview_developed = Some(frame);
                                self.histogram = histogram;
                                self.texture_dirty = true;
                                self.mask_overlay_dirty = true;
                            }
                            Err(error) => {
                                self.status =
                                    format!("Error al actualizar vista previa: {error:#}");
                            }
                        }
                    }
                }
                Err(TryRecvError::Empty) => {
                    self.pending_develop = Some(pending);
                    ctx.request_repaint_after(Duration::from_millis(16));
                }
                Err(TryRecvError::Disconnected) => {
                    if pending.source_revision == self.preview_source_revision {
                        self.status =
                            "El revelado de vista previa terminó sin devolver un resultado"
                                .to_string();
                    }
                }
            }
        }
        if self.pending_stack.is_none()
            && self.pending_develop.is_none()
            && self.pending_sky_detection.is_none()
            && self
                .develop_due
                .is_some_and(|due| std::time::Instant::now() >= due)
        {
            self.start_preview_develop();
        }
        if self.pending_stack.is_none()
            && self.pending_develop.is_none()
            && self.pending_sky_detection.is_none()
            && self
                .mask_refine_due
                .is_some_and(|due| std::time::Instant::now() >= due)
        {
            self.refine_sky_mask_and_restack();
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        if self.pending_stack.is_some() {
            egui::CentralPanel::default().show(ui, |ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space(ui.available_height() * 0.35);
                    ui.add(egui::Spinner::new().size(32.0).color(theme::TEXT_DIM));
                    ui.heading("Apilando imágenes");
                    ui.label(&self.status);
                    ui.label("La vista se actualizará al terminar el cálculo.");
                });
            });
            return;
        }

        let ctx = ui.ctx().clone();
        let sky_blocker = if self.mask_preview_source.is_none() {
            Some("No hay imagen importada para detectar el cielo")
        } else if self.pending_stack.is_some() {
            Some("Apilado en curso")
        } else if self.pending_develop.is_some() {
            Some("Revelado en curso")
        } else if self.pending_sky_detection.is_some() {
            Some("Detección de cielo en curso")
        } else if self.mask_refine_due.is_some() {
            Some("Refinamiento de máscara pendiente")
        } else {
            None
        };
        let can_detect_sky = sky_blocker.is_none();
        let sky_tooltip = match &sky_blocker {
            Some(reason) => format!("Varita mágica · detectar cielo — deshabilitada: {reason}"),
            None => "Varita mágica · detectar cielo".to_string(),
        };
        let can_process = self.pending_develop.is_none();

        // ---- Barra de menú ----
        egui::Panel::top("menu-bar")
            .exact_size(24.0)
            .show(ui, |ui| {
                egui::MenuBar::new().ui(ui, |ui| {
                    ui.menu_button("Archivo", |ui| {
                        if ui.button("Nuevo proyecto").clicked() {
                            self.new_project(&ctx);
                            egui::Popup::close_all(&ctx);
                        }
                        if ui.button("Abrir proyecto...").clicked() {
                            self.open_project_dialog(&ctx);
                            egui::Popup::close_all(&ctx);
                        }
                        ui.add_space(4.0);
                        ui.separator();
                        ui.add_space(4.0);
                        let recent = self.recent_projects.clone();
                        ui.menu_button("Proyectos recientes", |ui| {
                            if recent.is_empty() {
                                ui.add_enabled(
                                    false,
                                    egui::Label::new("(sin proyectos recientes)"),
                                );
                            }
                            for path in &recent {
                                let name = path
                                    .file_name()
                                    .map(|name| name.to_string_lossy().to_string())
                                    .unwrap_or_else(|| path.display().to_string());
                                if ui.button(name).clicked() {
                                    self.load_project(&ctx, path);
                                    egui::Popup::close_all(&ctx);
                                }
                            }
                            ui.add_space(4.0);
                            ui.separator();
                            ui.add_space(4.0);
                            if ui.button("Limpiar recientes").clicked() {
                                self.clear_recent_projects();
                                egui::Popup::close_all(&ctx);
                            }
                        });
                        ui.add_space(4.0);
                        ui.separator();
                        ui.add_space(4.0);
                        if ui.button("Guardar proyecto").clicked() {
                            self.save_project(&ctx);
                            egui::Popup::close_all(&ctx);
                        }
                        if ui.button("Guardar proyecto como...").clicked() {
                            self.save_project_as(&ctx);
                            egui::Popup::close_all(&ctx);
                        }
                        ui.add_space(4.0);
                        ui.separator();
                        ui.add_space(4.0);
                        if ui.button("Exportar imagen como...").clicked() {
                            self.export_dialog_open = true;
                            egui::Popup::close_all(&ctx);
                        }
                        ui.add_space(4.0);
                        ui.separator();
                        ui.add_space(4.0);
                        if ui.button("Cerrar Nebula").clicked() {
                            egui::Popup::close_all(&ctx);
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                    });
                });
            });

        // ---- Barra de herramientas ----
        egui::Panel::top("toolbar")
            .default_size(48.0)
            .resizable(false)
            .show(ui, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.add_space(6.0);
                    ui.label(
                        egui::RichText::new("NEBULA")
                            .size(16.0)
                            .strong()
                            .color(theme::TEXT_DIM),
                    );
                    ui.add_space(10.0);
                    widgets::vsep(ui);
                    if widgets::tool_button(ui, Icon::Plus, "Añadir imágenes", false, true)
                        .clicked()
                    {
                        self.import_files();
                    }
                    if widgets::tool_button(ui, Icon::Folder, "Importar carpeta", false, true)
                        .clicked()
                    {
                        self.import_folder();
                    }
                    widgets::vsep(ui);
                    if widgets::tool_button(ui, Icon::Play, "Procesar", false, can_process)
                        .clicked()
                    {
                        self.stack();
                    }
                    widgets::vsep(ui);
                    if widgets::tool_button(
                        ui,
                        Icon::Wand,
                        &sky_tooltip,
                        false,
                        can_detect_sky,
                    )
                    .clicked()
                    {
                        self.start_sky_detection();
                    }
                    if widgets::tool_button(
                        ui,
                        Icon::Brush,
                        "Pincel · añadir a la máscara",
                        self.brush_tool == BrushTool::Add,
                        true,
                    )
                    .clicked()
                    {
                        self.brush_tool = BrushTool::Add;
                    }
                    if widgets::tool_button(
                        ui,
                        Icon::Eraser,
                        "Borrador · quitar de la máscara",
                        self.brush_tool == BrushTool::Erase,
                        true,
                    )
                    .clicked()
                    {
                        self.brush_tool = BrushTool::Erase;
                    }
                    widgets::vsep(ui);
                    if widgets::tool_button(
                        ui,
                        Icon::Export,
                        &format!("Exportar {}", self.export_settings.format.description()),
                        false,
                        true,
                    )
                    .clicked()
                    {
                        self.export();
                    }
                });
            });

        // ---- Barra de estado ----
        egui::Panel::bottom("status")
            .default_size(26.0)
            .resizable(false)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    if self.pending_develop.is_some() || self.develop_due.is_some() {
                        ui.spinner();
                    }
                    ui.label(
                        egui::RichText::new(&self.status)
                            .size(12.0)
                            .color(theme::TEXT_DIM),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if let Some(g) = &self.gpu {
                            ui.label(
                                egui::RichText::new(format!("GPU · {}", g.adapter_info))
                                    .size(12.0)
                                    .color(theme::TEXT_DIM),
                            );
                        } else if let Some(e) = &self.gpu_error {
                            ui.colored_label(theme::ERROR, e);
                        }
                    });
                });
            });

        // ---- Panel izquierdo ----
        egui::Panel::left("controls")
            .default_size(300.0)
            .resizable(true)
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("controls-scroll")
                    .show(ui, |ui| {
                        ui.add_space(8.0);

                        let images_title = format!("Imágenes · {}", self.frames.len());
                        widgets::section(ui, "images", Icon::Image, &images_title, true, |ui| {
                            widgets::hint(
                                ui,
                                "Importa desde la barra de herramientas o arrastra archivos a la ventana.",
                            );
                            egui::ScrollArea::vertical()
                                .max_height(160.0)
                                .show(ui, |ui| {
                                    for (i, path) in self.frame_paths.iter().enumerate() {
                                        ui.horizontal(|ui| {
                                            ui.label(
                                                egui::RichText::new(
                                                    path.file_name().unwrap_or_default().to_string_lossy(),
                                                )
                                                .size(12.0)
                                                .color(theme::TEXT_DIM),
                                            );
                                            let is_master = self.master_index == Some(i);
                                            if widgets::button(
                                                ui,
                                                Some(Icon::Image),
                                                if is_master { "Maestra ✓" } else { "Maestra" },
                                                if is_master { ButtonKind::Primary } else { ButtonKind::Secondary },
                                                false,
                                            )
                                            .clicked()
                                            {
                                                self.master_index =
                                                    if is_master { None } else { Some(i) };
                                            }
                                        });
                                    }
                                });
                            if !self.frames.is_empty()
                                && widgets::button(ui, Some(Icon::Trash), "Vaciar sesión", ButtonKind::Secondary, true)
                                    .clicked()
                            {
                                self.clear_frames();
                            }
                        });

                        widgets::section(ui, "stack", Icon::Layers, "Apilado", true, |ui| {
                            let selected = match self.stack_mode {
                                StackMode::Sky => 0,
                                StackMode::Trails => 1,
                                StackMode::Complete => 2,
                            };
                            if let Some(i) = widgets::segmented(
                                ui,
                                &[
                                    (Some(Icon::Sky), "Cielo"),
                                    (Some(Icon::Trails), "Trazas"),
                                    (None, "Completo"),
                                ],
                                selected,
                            ) {
                                self.stack_mode = match i {
                                    0 => StackMode::Sky,
                                    1 => StackMode::Trails,
                                    _ => StackMode::Complete,
                                };
                                self.view_output = 0;
                            }
                            if self.stack_mode == StackMode::Complete && self.stacked_trails.is_some()
                            {
                                if let Some(i) = widgets::segmented(
                                    ui,
                                    &[(None, "Puntuales"), (None, "Trazas")],
                                    self.view_output as usize,
                                ) {
                                    self.view_output = i as u32;
                                }
                            }
                            widgets::hint(
                                ui,
                                match self.stack_mode {
                                    StackMode::Sky => {
                                        "Registra rotación, escala y traslación; rechazo robusto con ≥6 tomas."
                                    }
                                    StackMode::Trails => "Combina sin alinear mediante máximo por canal.",
                                    StackMode::Complete => {
                                        "Apilado alineado (puntuales) + composición de trazas del mismo conjunto."
                                    }
                                },
                            );
                            widgets::slider(ui, "Sigma", &mut self.sigma, 0.5..=5.0, 2.5, 1, Track::Plain);
                            ui.checkbox(&mut self.flying_objects, "Rechazar objetos voladores (cielo)");
                            if self.flying_objects {
                                widgets::slider(
                                    ui,
                                    "Sensibilidad voladores",
                                    &mut self.flying_sensitivity,
                                    0.5..=5.0,
                                    2.0,
                                    1,
                                    Track::Plain,
                                );
                                widgets::hint(
                                    ui,
                                    "Descarta transientes brillantes (meteoros, satélites, aviones) que no están alineados con las estrellas.",
                                );
                            }
                            if self.stack_mode == StackMode::Trails {
                                ui.checkbox(&mut self.fill_gaps, "Rellenar huecos de voladores (trazas)");
                                if self.fill_gaps {
                                    widgets::slider(
                                        ui,
                                        "Tamaño de hueco",
                                        &mut self.gap_size,
                                        1.0..=8.0,
                                        4.0,
                                        0,
                                        Track::Plain,
                                    );
                                    widgets::hint(
                                        ui,
                                        "Copia el vecino brillante más cercano dentro del radio para cerrar huecos dejados por voladores rechazados.",
                                    );
                                }
                                widgets::slider(
                                    ui,
                                    "Resplandor",
                                    &mut self.trail_glow,
                                    0.0..=1.0,
                                    0.0,
                                    2,
                                    Track::Plain,
                                );
                                widgets::hint(
                                    ui,
                                    "Halo proporcional a la intensidad de las trazas; recupera la naturalidad perdida al segmentar.",
                                );
                                ui.checkbox(&mut self.fading, "Desvanecer trazas (fading)");
                                if self.fading {
                                    let method = if self.fading_method == 1 { 1 } else { 0 };
                                    if let Some(i) = widgets::segmented(
                                        ui,
                                        &[(None, "Lineal"), (None, "Coseno")],
                                        method,
                                    ) {
                                        self.fading_method = i as u32;
                                    }
                                    widgets::hint(
                                        ui,
                                        "Reduce la contribución de las tomas tempranas para que la traza aparezca gradualmente.",
                                    );
                                }
                            }
                            ui.checkbox(&mut self.twilight, "Detectar crepúsculo automáticamente");
                            if self.twilight {
                                widgets::slider(
                                    ui,
                                    "Umbral crepúsculo",
                                    &mut self.twilight_threshold,
                                    0.05..=0.9,
                                    0.35,
                                    2,
                                    Track::Plain,
                                );
                                widgets::hint(
                                    ui,
                                    "Descarta tomas con cielo demasiado brillante (crepúsculo) antes de apilar.",
                                );
                            }
                            ui.checkbox(&mut self.stray_light, "Suprimir luz parásita");
                            if self.stray_light {
                                widgets::slider(
                                    ui,
                                    "Factor luz parásita",
                                    &mut self.stray_factor,
                                    1.2..=5.0,
                                    2.0,
                                    1,
                                    Track::Plain,
                                );
                                widgets::hint(
                                    ui,
                                    "Atenúa puntos brillantes aislados respecto al fondo local, conservando estrellas en cielo oscuro.",
                                );
                            }
                            ui.checkbox(&mut self.freeze_ground, "Congelar suelo desde la primera toma");
                            if self.freeze_ground {
                                let horizon_changed = widgets::slider(
                                    ui,
                                    "Línea de horizonte",
                                    &mut self.ground_horizon,
                                    0.1..=0.95,
                                    0.5,
                                    2,
                                    Track::Plain,
                                )
                                .changed();
                                let feather_changed = widgets::slider(
                                    ui,
                                    "Suavizado",
                                    &mut self.ground_feather,
                                    0.0..=0.1,
                                    0.0,
                                    3,
                                    Track::Plain,
                                )
                                .changed();
                                if horizon_changed || feather_changed {
                                    self.refuse_master();
                                }
                                widgets::hint(
                                    ui,
                                    "Máscara horizontal manual; ajusta la línea sobre la vista previa.",
                                );
                            }
                            if widgets::button(ui, Some(Icon::Play), "Procesar", ButtonKind::Primary, can_process)
                                .clicked()
                            {
                                self.stack();
                            }
                            if self.last_stack_ms > 0.0 {
                                widgets::hint(ui, format!("Último apilado · {:.0} ms", self.last_stack_ms));
                            }
                            if let Some(timings) = self.last_stack_timings {
                                widgets::hint(
                                    ui,
                                    format!(
                                        "Registro {:.0} ms · CPU/cola {:.0} ms · espera GPU/lectura {:.0} ms",
                                        timings.alignment_ms,
                                        timings.cpu_pack_queue_ms,
                                        timings.gpu_wait_readback_ms,
                                    ),
                                );
                            }
                        });

                        widgets::section(ui, "masks", Icon::Brush, "Máscaras", true, |ui| {
                            let kind_selected = if self.active_mask == MaskKind::Sky { 0 } else { 1 };
                            if let Some(i) = widgets::segmented(
                                ui,
                                &[(Some(Icon::Sky), "Cielo"), (Some(Icon::Mountain), "Sobre horizonte")],
                                kind_selected,
                            ) {
                                self.active_mask = if i == 0 { MaskKind::Sky } else { MaskKind::Horizon };
                            }
                            let tool_selected = if self.brush_tool == BrushTool::Add { 0 } else { 1 };
                            if let Some(i) = widgets::segmented(
                                ui,
                                &[(Some(Icon::Brush), "Añadir"), (Some(Icon::Eraser), "Borrar")],
                                tool_selected,
                            ) {
                                self.brush_tool = if i == 0 { BrushTool::Add } else { BrushTool::Erase };
                            }
                            if widgets::button(
                                ui,
                                Some(Icon::Wand),
                                "Varita mágica · detectar cielo",
                                ButtonKind::Secondary,
                                can_detect_sky,
                            )
                            .on_hover_text(&sky_tooltip)
                            .clicked()
                            {
                                self.start_sky_detection();
                            }
                            widgets::hint(
                                ui,
                                if self.pending_sky_detection.is_some() {
                                    "Analizando la línea del horizonte en segundo plano…"
                                } else {
                                    "Después puedes corregir la selección con Añadir o Borrar."
                                },
                            );
                            let mut brush_settings_changed = false;
                            let add = widgets::slider_u32(
                                ui,
                                "Radio añadir",
                                &mut self.brush_settings.add_radius,
                                1..=2048,
                                24,
                            );
                            brush_settings_changed |= add.drag_stopped() || (add.changed() && !add.dragged());
                            let erase = widgets::slider_u32(
                                ui,
                                "Radio borrar",
                                &mut self.brush_settings.erase_radius,
                                1..=2048,
                                24,
                            );
                            brush_settings_changed |=
                                erase.drag_stopped() || (erase.changed() && !erase.dragged());
                            if brush_settings_changed {
                                self.save_brush_settings();
                            }
                            let mut mask_style_changed =
                                mask_layer_controls(ui, "Máscara de cielo", &mut self.sky_mask);
                            mask_style_changed |= mask_layer_controls(
                                ui,
                                "Máscara sobre horizonte",
                                &mut self.horizon_mask,
                            );
                            if mask_style_changed {
                                self.mask_overlay_dirty = true;
                            }
                            let half = (ui.available_width() - 6.0) / 2.0;
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                if widgets::button_w(ui, Some(Icon::Trash), "Cielo", ButtonKind::Secondary, true, half)
                                    .on_hover_text("Limpiar máscara de cielo")
                                    .clicked()
                                {
                                    self.active_mask = MaskKind::Sky;
                                    self.clear_active_mask();
                                }
                                if widgets::button_w(ui, Some(Icon::Trash), "Horizonte", ButtonKind::Secondary, true, half)
                                    .on_hover_text("Limpiar máscara sobre horizonte")
                                    .clicked()
                                {
                                    self.active_mask = MaskKind::Horizon;
                                    self.clear_active_mask();
                                }
                            });
                            let refinement = widgets::slider(
                                ui,
                                "Sensibilidad refinar cielo",
                                &mut self.mask_refinement_sensitivity,
                                0.0..=1.0,
                                0.5,
                                2,
                                Track::Plain,
                            );
                            if (refinement.drag_stopped() || (refinement.changed() && !refinement.dragged()))
                                && !self.frames.is_empty()
                            {
                                self.sky_mask_dirty = true;
                                self.mask_refine_due = Some(
                                    std::time::Instant::now() + std::time::Duration::from_millis(250),
                                );
                            }
                            widgets::hint(
                                ui,
                                if self.mask_refine_due.is_some() {
                                    "Refinado pendiente; se recalculará el apilado"
                                } else if self.sky_mask_dirty {
                                    "Máscara de cielo modificada"
                                } else {
                                    "Máscara de cielo sincronizada"
                                },
                            );
                            let clipping_changed = ui
                                .checkbox(&mut self.show_highlight_clipping, "Ver recorte de luces")
                                .changed()
                                | ui.checkbox(&mut self.show_shadow_clipping, "Ver recorte de sombras")
                                    .changed();
                            if clipping_changed {
                                self.mask_overlay_dirty = true;
                            }
                            if let Some(error) = &self.settings_error {
                                ui.colored_label(
                                    theme::ERROR,
                                    format!("No se guardaron los radios: {error}"),
                                );
                            }
                        });

                        widgets::section(
                            ui,
                            "export",
                            Icon::Export,
                            "Exportar imágenes",
                            false,
                            |ui| {
                                self.export_controls_ui(ui);
                            });

                        ui.add_space(8.0);
                    });
            });

        // ---- Panel derecho: revelado ----
        egui::Panel::right("reveal")
            .default_size(320.0)
            .resizable(true)
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("reveal-scroll")
                    .show(ui, |ui| {
                        ui.add_space(8.0);
                        let mut reveal_changed = false;

                        widgets::section(ui, "wb", Icon::Thermo, "Balance de blancos", true, |ui| {
                            reveal_changed |= widgets::slider(
                                ui,
                                "Temperatura",
                                &mut self.wb_temp,
                                -100.0..=100.0,
                                0.0,
                                0,
                                Track::Gradient(theme::COOL, theme::WARM),
                            )
                            .changed();
                            reveal_changed |= widgets::slider(
                                ui,
                                "Matiz",
                                &mut self.wb_tint,
                                -100.0..=100.0,
                                0.0,
                                0,
                                Track::Gradient(theme::GREEN, theme::MAGENTA),
                            )
                            .changed();
                            widgets::hint(ui, "Balance de blancos relativo al WB incluido en el RAW.");
                        });

                        widgets::section(ui, "tone", Icon::Sun, "Tono", true, |ui| {
                            let rows: [(&str, &mut f64, std::ops::RangeInclusive<f64>, usize); 6] = [
                                ("Exposición (EV)", &mut self.tone.exposure_ev, -5.0..=5.0, 1),
                                ("Blancos", &mut self.tone.whites, -100.0..=100.0, 0),
                                ("Altas luces", &mut self.tone.highlights, -100.0..=100.0, 0),
                                ("Negros", &mut self.tone.blacks, -100.0..=100.0, 0),
                                ("Sombras", &mut self.tone.shadows, -100.0..=100.0, 0),
                                ("Contraste", &mut self.tone.contrast, -100.0..=100.0, 0),
                            ];
                            for (label, value, range, decimals) in rows {
                                reveal_changed |=
                                    widgets::slider_f64(ui, label, value, range, 0.0, decimals, Track::Plain)
                                        .changed();
                            }
                        });

                        widgets::section(ui, "color", Icon::Palette, "Color", true, |ui| {
                            reveal_changed |= widgets::slider_f64(
                                ui,
                                "Intensidad",
                                &mut self.tone.intensity,
                                -100.0..=100.0,
                                0.0,
                                0,
                                Track::Gradient(theme::MUTED, theme::ACCENT),
                            )
                            .changed();
                            reveal_changed |= widgets::slider_f64(
                                ui,
                                "Saturación",
                                &mut self.tone.saturation,
                                -100.0..=100.0,
                                0.0,
                                0,
                                Track::Gradient(theme::MUTED, theme::SAND),
                            )
                            .changed();
                        });

                        widgets::section(ui, "levels", Icon::Sliders, "Niveles", true, |ui| {
                            reveal_changed |= widgets::slider(
                                ui,
                                "Punto negro",
                                &mut self.black,
                                0.0..=0.5,
                                0.0,
                                2,
                                Track::Plain,
                            )
                            .changed();
                            reveal_changed |= widgets::slider(
                                ui,
                                "Punto blanco",
                                &mut self.white,
                                0.5..=1.0,
                                1.0,
                                2,
                                Track::Plain,
                            )
                            .changed();
                            reveal_changed |= widgets::slider(
                                ui,
                                "Gamma",
                                &mut self.gamma,
                                0.2..=3.0,
                                1.0,
                                2,
                                Track::Plain,
                            )
                            .changed();
                            reveal_changed |= widgets::slider(
                                ui,
                                "Viñeteo",
                                &mut self.vignette,
                                0.0..=1.0,
                                0.0,
                                2,
                                Track::Plain,
                            )
                            .changed();
                            reveal_changed |= widgets::slider_step(
                                ui,
                                "Reducción LP",
                                &mut self.lp.reduction,
                                0.0..=5.0,
                                0.0,
                                0.02,
                                2,
                                Track::Plain,
                            )
                            .changed();
                            reveal_changed |= widgets::slider_step(
                                ui,
                                "Ganancia LP",
                                &mut self.lp.gain,
                                -100.0..=100.0,
                                0.0,
                                1.0,
                                0,
                                Track::Plain,
                            )
                            .changed();
                            reveal_changed |= widgets::slider_step(
                                ui,
                                "Uniformidad LP",
                                &mut self.lp.uniformity,
                                0.0..=100.0,
                                0.0,
                                1.0,
                                0,
                                Track::Plain,
                            )
                            .changed();
                            let est_selected = if self.lp.advanced { 1 } else { 0 };
                            if let Some(i) = widgets::segmented(
                                ui,
                                &[(None, "Óptimo"), (None, "Avanzado")],
                                est_selected,
                            ) {
                                self.lp.advanced = i == 1;
                                reveal_changed = true;
                            }
                            if self.lp.advanced {
                                reveal_changed |= widgets::slider_step(
                                    ui,
                                    "Densidad",
                                    &mut self.lp.density,
                                    0.0..=100.0,
                                    0.0,
                                    25.0,
                                    0,
                                    Track::Plain,
                                )
                                .changed();
                                reveal_changed |= widgets::slider_step(
                                    ui,
                                    "Adaptabilidad",
                                    &mut self.lp.adaptability,
                                    1.0..=5.0,
                                    1.0,
                                    1.0,
                                    0,
                                    Track::Plain,
                                )
                                .changed();
                            }
                            widgets::hint(
                                ui,
                                "Superficie de contaminación lumínica (Nebulb). Óptimo/Avanzado; Avanzado añade densidad y adaptabilidad.",
                            );
                        });

                        if reveal_changed && self.preview_source.is_some() {
                            self.schedule_develop();
                        }
                        if self.pending_develop.is_some() || self.develop_due.is_some() {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                widgets::hint(ui, "Actualizando vista previa…");
                            });
                        }
                        ui.add_space(8.0);
                    });
            });

        // ---- Histograma ----
        egui::Panel::bottom("histogram")
            .default_size(120.0)
            .show(ui, |ui| {
                widgets::icon_label(ui, Icon::Histogram, "HISTOGRAMA · LUMINANCIA");
                if self.histogram.is_empty() {
                    widgets::hint(
                        ui,
                        "Revela una imagen o apila varias para ver el histograma.",
                    );
                    return;
                }
                let max = self.histogram.iter().copied().max().unwrap_or(1) as f32;
                let (rect, _) = ui.allocate_exact_size(ui.available_size(), egui::Sense::hover());
                let painter = ui.painter();
                painter.rect_filled(rect, 6.0, theme::BG_DEEP);
                let n = self.histogram.len();
                let bar_w = rect.width() / n as f32;
                for (i, &v) in self.histogram.iter().enumerate() {
                    let h = (v as f32 / max) * rect.height();
                    let x = rect.left() + i as f32 * bar_w;
                    let y = rect.bottom() - h;
                    painter.rect_filled(
                        egui::Rect::from_min_max(
                            egui::pos2(x, y),
                            egui::pos2(x + bar_w - 1.0, rect.bottom()),
                        ),
                        0.0,
                        theme::ACCENT.gamma_multiply(0.85),
                    );
                }
            });

        egui::CentralPanel::default_margins().show(ui, |ui| {
            let preview_dimensions = self
                .stacked
                .as_ref()
                .or_else(|| self.frames.first())
                .map(|frame| (frame.width, frame.height));
            if let Some((width, height)) = preview_dimensions
                && let Err(error) = self.ensure_mask_dimensions(width, height)
            {
                self.status = format!("Error al preparar máscaras: {error:#}");
            }
            let active_trails = if self.stack_mode == StackMode::Complete && self.view_output == 1 {
                self.stacked_trails.as_ref()
            } else {
                None
            };
            let source_frame = active_trails
                .or_else(|| self.stacked.as_ref())
                .or_else(|| self.frames.first());
            let display_frame = self
                .developed
                .as_ref()
                .or(self.preview_developed.as_ref())
                .or(source_frame);
            if let (Some(f), Some(source)) = (display_frame, source_frame) {
                let preview_limit = self
                    .gpu
                    .as_ref()
                    .map(|gpu| gpu.device.limits().max_texture_dimension_2d.min(4096))
                    .unwrap_or(4096);
                if self.texture_dirty || self.texture.is_none() {
                    let color_image = image::frame_to_egui_preview(f, preview_limit);
                    let texture = ui.ctx().load_texture("result", color_image, egui::TextureOptions::default());
                    self.texture = Some(texture);
                    self.texture_dirty = false;
                }
                // The mask overlay is drawn over a panel-bounded preview, so
                // compositing it at full 4096 resolution is wasted work. Cap it
                // lower to cut the per-recompose CPU cost (the real brush bottleneck).
                let overlay_limit = preview_limit.min(1600);
                let now = std::time::Instant::now();
                let throttled = self.last_brush_position.is_some()
                    && self
                        .last_overlay_update
                        .is_some_and(|t| now.duration_since(t) < std::time::Duration::from_millis(20));
                if !throttled && (self.mask_overlay_dirty || self.mask_overlay_texture.is_none()) {
                    let overlay = masks::overlay_image_preview(
                        f,
                        &self.sky_mask,
                        &self.horizon_mask,
                        self.flying_mask.as_deref(),
                        self.show_highlight_clipping,
                        self.show_shadow_clipping,
                        overlay_limit,
                    );
                    match overlay {
                        Ok(overlay) => {
                            self.mask_overlay_texture = Some(ui.ctx().load_texture(
                                "mask-overlay",
                                overlay,
                                egui::TextureOptions::LINEAR,
                            ));
                            self.mask_overlay_dirty = false;
                            self.last_overlay_update = Some(now);
                        }
                        Err(error) => {
                            self.status = format!("Error al actualizar máscaras: {error:#}");
                        }
                    }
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
                    let response = ui
                        .centered_and_justified(|ui| ui.add(egui::Image::new(tex).fit_to_exact_size(display)))
                        .inner;
                    if let Some(mask_texture) = &self.mask_overlay_texture {
                        ui.put(
                            response.rect,
                            egui::Image::new(mask_texture).fit_to_exact_size(display),
                        );
                    }
                    let mask_response = ui.interact(
                        response.rect,
                        ui.scope_id().with("mask-editor"),
                        egui::Sense::click_and_drag(),
                    );
                    if self.pending_sky_detection.is_none() {
                        let pointer_result = process_mask_pointer(
                            &mask_response,
                            source,
                            self.active_mask,
                            self.brush_tool,
                            self.brush_settings,
                            &mut self.sky_mask,
                            &mut self.horizon_mask,
                            &mut self.sky_mask_dirty,
                            &mut self.mask_overlay_dirty,
                            &mut self.last_brush_position,
                            self.freeze_ground,
                            &mut self.ground_horizon,
                            &mut self.horizon_dragging,
                        );
                        if let Err(error) = pointer_result {
                            self.status = format!("Error al editar máscara: {error:#}");
                        }
                    }
                    if self.freeze_ground {
                        let y = response.rect.top() + response.rect.height() * self.ground_horizon;
                        ui.painter().line_segment(
                            [
                                egui::pos2(response.rect.left(), y),
                                egui::pos2(response.rect.right(), y),
                            ],
                            egui::Stroke::new(1.5, theme::SAND),
                        );
                    }
                }
            } else {
                ui.centered_and_justified(|ui| {
                    ui.vertical_centered(|ui| {
                        ui.add_space(28.0);
                        let (rect, _) =
                            ui.allocate_exact_size(egui::vec2(56.0, 56.0), egui::Sense::hover());
                        icons::paint(ui.painter(), rect, Icon::Image, theme::TEXT_FAINT);
                        ui.add_space(10.0);
                        ui.label(
                            egui::RichText::new("Edita tus astrofotografías")
                                .size(24.0)
                                .strong()
                                .color(theme::TEXT_DIM),
                        );
                        ui.add_space(6.0);
                        ui.label(
                            egui::RichText::new(
                                "Selecciona varios archivos, importa una carpeta o arrástralos aquí.",
                            )
                            .color(theme::TEXT_DIM),
                        )
                    });
                });
            }
        });

        if self.export_dialog_open {
            egui::Window::new("Exportar imagen")
                .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
                .resizable(false)
                .collapsible(false)
                .show(&ctx, |ui| {
                    self.export_controls_ui(ui);
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        if ui.button("Guardar…").clicked() {
                            self.export();
                            self.export_dialog_open = false;
                        }
                        if ui.button("Cancelar").clicked() {
                            self.export_dialog_open = false;
                        }
                    });
                });
        }

        ctx.request_repaint_after(std::time::Duration::from_millis(16));
    }
}

fn develop_frame(
    gpu: &GpuContext,
    source: &Frame,
    settings: DevelopSettings,
    sky_mask: Option<&[u8]>,
) -> anyhow::Result<Frame> {
    let mut frame = develop_base(gpu, source, settings, sky_mask)?;
    tone::apply_develop_adjustments(&mut frame, settings.tone);
    Ok(frame)
}

fn develop_preview_frame(
    gpu: &GpuContext,
    source: &Frame,
    settings: DevelopSettings,
    sky_mask: Option<&[u8]>,
) -> anyhow::Result<Frame> {
    let mut frame = develop_base(gpu, source, settings, sky_mask)?;
    tone::apply_develop_preview_adjustments(&mut frame, settings.tone);
    Ok(frame)
}

fn develop_base(
    gpu: &GpuContext,
    source: &Frame,
    settings: DevelopSettings,
    sky_mask: Option<&[u8]>,
) -> anyhow::Result<Frame> {
    let gains = wb_gains::wb_gains(
        &wb_gains::SRGB_D65_MATRIX,
        settings.wb_temp as f64,
        settings.wb_tint as f64,
        0.0,
        0.0,
    )
    .map(|g| [g[0], g[1], g[2]])
    .unwrap_or([1.0, 1.0, 1.0]);
    let lp_frame;
    let input = if settings.lp.reduction > 0.0 {
        lp_frame = gpu.reduce_light_pollution(source, &settings.lp, sky_mask)?;
        &lp_frame
    } else {
        source
    };
    gpu.develop(input, settings.black, settings.white, settings.gamma, gains, settings.vignette)
}

fn brush_settings_path() -> anyhow::Result<PathBuf> {
    let root = std::env::var_os("APPDATA")
        .or_else(|| std::env::var_os("LOCALAPPDATA"))
        .context("APPDATA and LOCALAPPDATA are not set")?;
    Ok(PathBuf::from(root)
        .join("Nebula")
        .join("brush-settings.ini"))
}

fn mask_layer_controls(ui: &mut egui::Ui, label: &str, layer: &mut MaskLayer) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(label).strong().color(theme::TEXT));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let icon = if layer.visible {
                Icon::Eye
            } else {
                Icon::EyeOff
            };
            if widgets::tool_button(ui, icon, "Mostrar u ocultar", false, true).clicked() {
                layer.visible = !layer.visible;
                changed = true;
            }
            changed |= ui.color_edit_button_srgb(&mut layer.color).changed();
        });
    });
    changed |= widgets::slider(
        ui,
        "Opacidad",
        &mut layer.opacity,
        0.0..=1.0,
        0.45,
        2,
        Track::Plain,
    )
    .changed();
    changed
}

fn image_point(rect: egui::Rect, position: egui::Pos2, frame: &Frame) -> Option<(u32, u32)> {
    if !rect.contains(position) || rect.width() <= 0.0 || rect.height() <= 0.0 {
        return None;
    }
    let x = ((position.x - rect.left()) / rect.width() * frame.width as f32)
        .floor()
        .clamp(0.0, frame.width.saturating_sub(1) as f32) as u32;
    let y = ((position.y - rect.top()) / rect.height() * frame.height as f32)
        .floor()
        .clamp(0.0, frame.height.saturating_sub(1) as f32) as u32;
    Some((x, y))
}

#[allow(clippy::too_many_arguments)]
fn process_mask_pointer(
    response: &egui::Response,
    frame: &Frame,
    active_mask: MaskKind,
    tool: BrushTool,
    settings: BrushSettings,
    sky_mask: &mut MaskLayer,
    horizon_mask: &mut MaskLayer,
    sky_mask_dirty: &mut bool,
    overlay_dirty: &mut bool,
    last_brush_position: &mut Option<(u32, u32)>,
    freeze_ground: bool,
    ground_horizon: &mut f32,
    horizon_dragging: &mut bool,
) -> anyhow::Result<bool> {
    if response.drag_started() {
        *last_brush_position = None;
        if freeze_ground && let Some(position) = response.interact_pointer_pos() {
            let line_y = response.rect.top() + response.rect.height() * *ground_horizon;
            *horizon_dragging = (position.y - line_y).abs() <= 8.0;
        }
    }

    if *horizon_dragging {
        if (response.dragged() || response.drag_stopped())
            && let Some(position) = response.interact_pointer_pos()
        {
            *ground_horizon =
                ((position.y - response.rect.top()) / response.rect.height()).clamp(0.1, 0.95);
        }
        if response.drag_stopped() {
            *horizon_dragging = false;
        }
        return Ok(false);
    }

    if tool == BrushTool::Autofill {
        if response.clicked()
            && let Some(position) = response.interact_pointer_pos()
            && let Some(seed) = image_point(response.rect, position, frame)
        {
            let layer = match active_mask {
                MaskKind::Sky => sky_mask,
                MaskKind::Horizon => horizon_mask,
            };
            layer.autofill(frame, seed, settings.autofill_radius, 0.08)?;
            if active_mask == MaskKind::Sky {
                *sky_mask_dirty = true;
            }
            *overlay_dirty = true;
            return Ok(true);
        }
        return Ok(false);
    }

    if response.dragged() || response.clicked() {
        let Some(position) = response.interact_pointer_pos() else {
            *last_brush_position = None;
            return Ok(false);
        };
        let Some(point) = image_point(response.rect, position, frame) else {
            return Ok(false);
        };
        // Drag paints a continuous stroke; a single click stamps one disk.
        let previous = if response.dragged() {
            last_brush_position.unwrap_or(point)
        } else {
            point
        };
        let (radius, value) = match tool {
            BrushTool::Add => (settings.add_radius, u8::MAX),
            BrushTool::Erase => (settings.erase_radius, 0),
            BrushTool::Autofill => unreachable!(),
        };
        let layer = match active_mask {
            MaskKind::Sky => sky_mask,
            MaskKind::Horizon => horizon_mask,
        };
        layer.paint_stroke(previous, point, radius, value);
        *last_brush_position = Some(point);
        if active_mask == MaskKind::Sky {
            *sky_mask_dirty = true;
        }
        *overlay_dirty = true;
        return Ok(true);
    } else if response.drag_stopped() {
        *last_brush_position = None;
    }
    Ok(false)
}

fn development_source<'a>(stacked: Option<&'a Frame>, frames: &'a [Frame]) -> Option<&'a Frame> {
    stacked.or_else(|| (frames.len() == 1).then(|| &frames[0]))
}

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Nebula")
            .with_inner_size([1360.0, 860.0])
            .with_min_inner_size([980.0, 620.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Nebula",
        options,
        Box::new(|cc| Ok(Box::new(NebulaApp::new(cc)))),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn development_uses_the_only_imported_frame_before_stacking() {
        let frame = Frame::new(1, 1, vec![0.1, 0.2, 0.3, 1.0]).unwrap();

        assert!(std::ptr::eq(
            development_source(None, std::slice::from_ref(&frame)).unwrap(),
            &frame,
        ));
        assert!(development_source(None, &[]).is_none());
    }

    #[test]
    fn development_prefers_the_stack_and_requires_one_frame_without_it() {
        let first = Frame::new(1, 1, vec![0.1, 0.2, 0.3, 1.0]).unwrap();
        let second = Frame::new(1, 1, vec![0.4, 0.5, 0.6, 1.0]).unwrap();
        let stacked = Frame::new(1, 1, vec![0.7, 0.8, 0.9, 1.0]).unwrap();

        assert!(development_source(None, &[first.clone(), second.clone()]).is_none());
        assert!(std::ptr::eq(
            development_source(Some(&stacked), &[first, second]).unwrap(),
            &stacked,
        ));
    }
}
