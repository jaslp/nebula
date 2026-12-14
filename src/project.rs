//! Sesiones de proyecto de Nebula (.nebula).
//!
//! Un archivo `.nebula` guarda la sesión: rutas de los frames y los ajustes de
//! apilado y revelado, en un formato tipo INI (la misma familia que
//! `brush-settings.ini`). También gestiona la lista de proyectos recientes en
//! `%APPDATA%/Nebula`.

use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};

use crate::gpu::LpSettings;
use crate::masks::MaskLayer;
use crate::stacking::StackMode;
use crate::tone::DevelopAdjustments;

pub const VERSION: u32 = 1;
pub const RECENT_MAX: usize = 10;

/// Secciones del archivo .nebula.
#[derive(Clone, Copy, PartialEq)]
enum Section {
    Root,
    Frames,
    Stack,
    Develop,
    Mask(MaskKind),
}

#[derive(Clone, Copy, PartialEq)]
enum MaskKind {
    Sky,
    Horizon,
}

/// Estado de una máscara tal como se guarda en el proyecto.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MaskSave {
    pub width: u32,
    pub height: u32,
    pub color: [u8; 3],
    pub opacity: f32,
    pub visible: bool,
    pub pixels: Vec<u8>,
}

impl MaskSave {
    /// Restaura una capa con los píxeles guardados.
    pub fn apply(&self, layer: &mut MaskLayer) {
        layer.restore(
            self.width,
            self.height,
            self.color,
            self.opacity,
            self.visible,
            self.pixels.clone(),
        );
    }

    pub fn from_layer(layer: Option<&MaskLayer>) -> Option<Self> {
        let layer = layer?;
        if layer.width == 0 || layer.height == 0 || layer.pixels.is_empty() {
            return None;
        }
        Some(Self {
            width: layer.width,
            height: layer.height,
            color: layer.color,
            opacity: layer.opacity,
            visible: layer.visible,
            pixels: layer.pixels.clone(),
        })
    }
}

/// Sesión completa del proyecto (.nebula).
#[derive(Clone, Debug)]
pub struct ProjectFile {
    pub frames: Vec<PathBuf>,
    pub stack_mode: StackMode,
    pub master_index: Option<usize>,
    pub freeze_ground: bool,
    pub ground_horizon: f32,
    pub ground_feather: f32,
    pub sigma: f32,
    pub flying_objects: bool,
    pub flying_sensitivity: f32,
    pub fill_gaps: bool,
    pub gap_size: f32,
    pub fading: bool,
    pub fading_method: u32,
    pub twilight: bool,
    pub twilight_threshold: f32,
    pub stray_light: bool,
    pub stray_factor: f32,
    pub trail_glow: f32,
    pub black: f32,
    pub white: f32,
    pub gamma: f32,
    pub vignette: f32,
    pub wb_temp: f32,
    pub wb_tint: f32,
    pub lp: LpSettings,
    pub tone: DevelopAdjustments,
    pub sky_mask: Option<MaskSave>,
    pub horizon_mask: Option<MaskSave>,
}

impl Default for ProjectFile {
    fn default() -> Self {
        Self {
            frames: Vec::new(),
            stack_mode: StackMode::Sky,
            master_index: None,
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
            tone: DevelopAdjustments::default(),
            sky_mask: None,
            horizon_mask: None,
        }
    }
}

impl ProjectFile {
    /// Lee y parsea un archivo .nebula.
    pub fn read_from(path: &Path) -> Result<Self> {
        let contents = std::fs::read_to_string(path)
            .with_context(|| format!("no se pudo leer el proyecto: {path:?}"))?;
        Self::parse(&contents)
    }

    /// Escribe el proyecto como archivo .nebula.
    pub fn write_to(&self, path: &Path) -> Result<()> {
        let mut out = String::new();
        out.push_str(&format!("version={VERSION}\n\n[frames]\n"));
        for frame in &self.frames {
            out.push_str(&format!("frame={}\n", absolutize(frame)?.display()));
        }
        out.push_str("\n[stack]\n");
        out.push_str(&format!(
            "stack_mode={}\nmaster_index={}\nfreeze_ground={}\nground_horizon={}\nground_feather={}\nsigma={}\nflying_objects={}\nflying_sensitivity={}\nfill_gaps={}\ngap_size={}\nfading={}\nfading_method={}\ntwilight={}\ntwilight_threshold={}\nstray_light={}\nstray_factor={}\ntrail_glow={}\n",
            match self.stack_mode {
                StackMode::Sky => "sky",
                StackMode::Trails => "trails",
                StackMode::Complete => "complete",
            },
            self.master_index.map_or(-1, |v| v as i64),
            self.freeze_ground,
            self.ground_horizon,
            self.ground_feather,
            self.sigma,
            self.flying_objects,
            self.flying_sensitivity,
            self.fill_gaps,
            self.gap_size,
            self.fading,
            self.fading_method,
            self.twilight,
            self.twilight_threshold,
            self.stray_light,
            self.stray_factor,
            self.trail_glow,
        ));
        out.push_str("\n[develop]\n");
        out.push_str(&format!(
            "black={}\nwhite={}\ngamma={}\nvignette={}\nwb_temp={}\nwb_tint={}\nlp_reduction={}\nlp_gain={}\nlp_uniformity={}\nlp_advanced={}\nlp_density={}\nlp_adaptability={}\n",
            self.black, self.white, self.gamma, self.vignette, self.wb_temp, self.wb_tint,
            self.lp.reduction, self.lp.gain, self.lp.uniformity, self.lp.advanced, self.lp.density, self.lp.adaptability,
        ));
        out.push_str(&format!(
            "exposure_ev={}\nwhites={}\nhighlights={}\nblacks={}\nshadows={}\ncontrast={}\nintensity={}\nsaturation={}\n",
            self.tone.exposure_ev,
            self.tone.whites,
            self.tone.highlights,
            self.tone.blacks,
            self.tone.shadows,
            self.tone.contrast,
            self.tone.intensity,
            self.tone.saturation,
        ));
        if let Some(mask) = &self.sky_mask {
            push_mask(&mut out, "mask sky", mask);
        }
        if let Some(mask) = &self.horizon_mask {
            push_mask(&mut out, "mask horizon", mask);
        }
        std::fs::write(path, out)
            .with_context(|| format!("no se pudo escribir el proyecto: {path:?}"))
    }

    fn parse(contents: &str) -> Result<Self> {
        let mut project = Self::default();
        let mut version: Option<u32> = None;
        let mut section = Section::Root;
        let mut mask: Option<MaskSave> = None;
        let mut mask_kind: Option<MaskKind> = None;

        for (index, raw) in contents.lines().enumerate() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let n = index + 1;
            if let Some(rest) = line
                .strip_prefix('[')
                .and_then(|rest| rest.strip_suffix(']'))
            {
                let next = match rest.trim() {
                    "frames" => Section::Frames,
                    "stack" => Section::Stack,
                    "develop" => Section::Develop,
                    "mask sky" => Section::Mask(MaskKind::Sky),
                    "mask horizon" => Section::Mask(MaskKind::Horizon),
                    other => bail!("sección desconocida {other:?} (línea {n})"),
                };
                flush_mask(&mut project, &mut mask, &mut mask_kind);
                if let Section::Mask(kind) = next {
                    mask = Some(MaskSave::default());
                    mask_kind = Some(kind);
                }
                section = next;
                continue;
            }
            let (key, value) = line
                .split_once('=')
                .with_context(|| format!("ajuste sin '=' (línea {n}): {line:?}"))?;
            let (key, value) = (key.trim(), value.trim());
            match section {
                Section::Root => match key {
                    "version" => {
                        version =
                            Some(value.parse::<u32>().with_context(|| {
                                format!("versión inválida (línea {n}): {value:?}")
                            })?);
                    }
                    other => bail!("ajuste raíz desconocido {other:?} (línea {n})"),
                },
                Section::Frames => match key {
                    "frame" => {
                        project.frames.push(absolutize(&PathBuf::from(value))?);
                    }
                    other => bail!("ajuste [frames] desconocido {other:?} (línea {n})"),
                },
                Section::Stack => match key {
                    "stack_mode" => {
                        project.stack_mode = match value {
                            "sky" => StackMode::Sky,
                            "trails" => StackMode::Trails,
                            "complete" => StackMode::Complete,
                            other => bail!("modo de apilado inválido {other:?} (línea {n})"),
                        };
                    }
                    "master_index" => {
                        let v = parse_float(value, "master_index", n)?;
                        project.master_index = if v < 0.0 { None } else { Some(v as usize) };
                    }
                    "freeze_ground" => {
                        project.freeze_ground = parse_bool(value, "freeze_ground", n)?
                    }
                    "ground_horizon" => {
                        project.ground_horizon = parse_float(value, "ground_horizon", n)?
                    }
                    "ground_feather" => {
                        project.ground_feather = parse_float(value, "ground_feather", n)?
                    }
                    "sigma" => project.sigma = parse_float(value, "sigma", n)?,
                    "flying_objects" => {
                        project.flying_objects = parse_bool(value, "flying_objects", n)?
                    }
                    "flying_sensitivity" => {
                        project.flying_sensitivity = parse_float(value, "flying_sensitivity", n)?
                    }
                    "fill_gaps" => project.fill_gaps = parse_bool(value, "fill_gaps", n)?,
                    "gap_size" => project.gap_size = parse_float(value, "gap_size", n)?,
                    "fading" => project.fading = parse_bool(value, "fading", n)?,
                    "fading_method" => {
                        project.fading_method = parse_float(value, "fading_method", n)? as u32
                    }
                    "twilight" => project.twilight = parse_bool(value, "twilight", n)?,
                    "twilight_threshold" => {
                        project.twilight_threshold = parse_float(value, "twilight_threshold", n)?
                    }
                    "stray_light" => project.stray_light = parse_bool(value, "stray_light", n)?,
                    "stray_factor" => project.stray_factor = parse_float(value, "stray_factor", n)?,
                    "trail_glow" => project.trail_glow = parse_float(value, "trail_glow", n)?,
                    other => bail!("ajuste [stack] desconocido {other:?} (línea {n})"),
                },
                Section::Develop => match key {
                    "black" => project.black = parse_float(value, "black", n)?,
                    "white" => project.white = parse_float(value, "white", n)?,
                    "gamma" => project.gamma = parse_float(value, "gamma", n)?,
                    "vignette" => project.vignette = parse_float(value, "vignette", n)?,
                    "wb_temp" => project.wb_temp = parse_float(value, "wb_temp", n)?,
                    "wb_tint" => project.wb_tint = parse_float(value, "wb_tint", n)?,
                    "lp_reduction" => project.lp.reduction = parse_float(value, "lp_reduction", n)?,
                    "lp_gain" => project.lp.gain = parse_float(value, "lp_gain", n)?,
                    "lp_uniformity" => {
                        project.lp.uniformity = parse_float(value, "lp_uniformity", n)?
                    }
                    "lp_advanced" => project.lp.advanced = parse_bool(value, "lp_advanced", n)?,
                    "lp_density" => project.lp.density = parse_float(value, "lp_density", n)?,
                    "lp_adaptability" => {
                        project.lp.adaptability = parse_float(value, "lp_adaptability", n)?
                    }
                    "exposure_ev" => {
                        project.tone.exposure_ev = parse_double(value, "exposure_ev", n)?
                    }
                    "whites" => project.tone.whites = parse_double(value, "whites", n)?,
                    "highlights" => project.tone.highlights = parse_double(value, "highlights", n)?,
                    "blacks" => project.tone.blacks = parse_double(value, "blacks", n)?,
                    "shadows" => project.tone.shadows = parse_double(value, "shadows", n)?,
                    "contrast" => project.tone.contrast = parse_double(value, "contrast", n)?,
                    "intensity" => project.tone.intensity = parse_double(value, "intensity", n)?,
                    "saturation" => project.tone.saturation = parse_double(value, "saturation", n)?,
                    other => bail!("ajuste [develop] desconocido: {other:?} (línea {n})"),
                },
                Section::Mask(_) => {
                    let mask = mask.as_mut().context("sección de máscara sin abrir")?;
                    match key {
                        "width" => mask.width = parse_u32(value, "width", n)?,
                        "height" => mask.height = parse_u32(value, "height", n)?,
                        "color" => mask.color = parse_color(value, n)?,
                        "opacity" => mask.opacity = parse_float(value, "opacity", n)?,
                        "visible" => mask.visible = parse_bool(value, "visible", n)?,
                        "pixels" => mask.pixels = parse_hex(value, n)?,
                        other => bail!("ajuste de máscara desconocido: {other:?} (línea {n})"),
                    }
                }
            }
        }
        flush_mask(&mut project, &mut mask, &mut mask_kind);
        match version {
            Some(VERSION) => {}
            Some(other) => bail!("versión de proyecto {other} no soportada (esperada {VERSION})"),
            None => bail!("el proyecto no indica su versión"),
        }
        if let Some(mask) = project.sky_mask.as_ref() {
            validate_mask(mask)?;
        }
        if let Some(mask) = project.horizon_mask.as_ref() {
            validate_mask(mask)?;
        }
        Ok(project)
    }
}

fn validate_mask(mask: &MaskSave) -> Result<()> {
    let expected = (mask.width as usize)
        .checked_mul(mask.height as usize)
        .context("mask dimensions overflow")?;
    anyhow::ensure!(
        mask.pixels.len() == expected,
        "mask pixel count mismatch: {} != {}",
        mask.pixels.len(),
        expected
    );
    Ok(())
}

fn flush_mask(project: &mut ProjectFile, mask: &mut Option<MaskSave>, kind: &mut Option<MaskKind>) {
    if let (Some(data), Some(kind)) = (mask.take(), kind.take())
        && data.width > 0
        && data.height > 0
    {
        match kind {
            MaskKind::Sky => project.sky_mask = Some(data),
            MaskKind::Horizon => project.horizon_mask = Some(data),
        }
    }
}

fn parse_bool(value: &str, key: &str, line: usize) -> Result<bool> {
    match value.trim() {
        "true" => Ok(true),
        "false" => Ok(false),
        _ => bail!("valor booleano inválido para {key:?} (línea {line}): {value:?}"),
    }
}

fn parse_float(value: &str, key: &str, line: usize) -> Result<f32> {
    value
        .trim()
        .parse::<f32>()
        .with_context(|| format!("valor numérico inválido para {key:?} (línea {line}): {value:?}"))
}

fn parse_double(value: &str, key: &str, line: usize) -> Result<f64> {
    value
        .trim()
        .parse::<f64>()
        .with_context(|| format!("valor numérico inválido para {key:?} (línea {line}): {value:?}"))
}

fn parse_u32(value: &str, key: &str, line: usize) -> Result<u32> {
    value
        .trim()
        .parse::<u32>()
        .with_context(|| format!("valor entero inválido para {key:?} (línea {line}): {value:?}"))
}

fn parse_color(value: &str, line: usize) -> Result<[u8; 3]> {
    let mut parts = value.split(',');
    let mut color = [0u8; 3];
    for slot in &mut color {
        let part = parts
            .next()
            .with_context(|| format!("color de máscara incompleto (línea {line}): {value:?}"))?;
        *slot = part
            .trim()
            .parse::<u8>()
            .with_context(|| format!("componente de color inválida (línea {line}): {part:?}"))?;
    }
    anyhow::ensure!(
        parts.next().is_none(),
        "color de máscara con más de 3 componentes (línea {line})"
    );
    Ok(color)
}

fn parse_hex(value: &str, line: usize) -> Result<Vec<u8>> {
    let bytes = value.trim().as_bytes();
    anyhow::ensure!(
        bytes.len().is_multiple_of(2),
        "pixels de máscara con longitud impar (línea {line})"
    );
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.chunks(2) {
        let text = std::str::from_utf8(pair)
            .with_context(|| format!("pixels de máscara no UTF-8 (línea {line})"))?;
        out.push(u8::from_str_radix(text, 16).with_context(|| {
            format!("pixels de máscara no hexadecimales (línea {line}): {value:?}")
        })?);
    }
    Ok(out)
}

fn absolutize(path: &Path) -> Result<PathBuf> {
    if path.is_absolute() {
        Ok(path.to_path_buf())
    } else {
        Ok(std::env::current_dir()
            .with_context(|| format!("no se pudo resolver el directorio actual para {:?}", path))?
            .join(path))
    }
}

pub fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0xf) as usize] as char);
    }
    out
}

fn push_mask(out: &mut String, title: &str, mask: &MaskSave) {
    out.push_str(&format!("\n[{title}]\n"));
    out.push_str(&format!("width={}\n", mask.width));
    out.push_str(&format!("height={}\n", mask.height));
    out.push_str(&format!(
        "color={},{},{}\n",
        mask.color[0], mask.color[1], mask.color[2]
    ));
    out.push_str(&format!("opacity={}\n", mask.opacity));
    out.push_str(&format!("visible={}\n", mask.visible));
    out.push_str("pixels=");
    out.push_str(&hex_encode(&mask.pixels));
    out.push('\n');
}

/// Carga la lista de proyectos recientes (%APPDATA%/Nebula/recent-projects.txt).
pub fn load_recent() -> Vec<PathBuf> {
    let Some(path) = recent_projects_path() else {
        return Vec::new();
    };
    if !path.exists() {
        return Vec::new();
    }
    std::fs::read_to_string(&path)
        .map(|contents| {
            contents
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .map(PathBuf::from)
                .take(RECENT_MAX)
                .collect()
        })
        .unwrap_or_default()
}

/// Guarda la lista de proyectos recientes (máximo RECENT_MAX entradas).
pub fn save_recent(list: &[PathBuf]) {
    let Some(path) = recent_projects_path() else {
        return;
    };
    if let Some(parent) = path.parent()
        && let Err(error) = std::fs::create_dir_all(parent)
    {
        eprintln!("no se pudo crear la carpeta de recientes: {error:#}");
        return;
    }
    let contents: String = list
        .iter()
        .take(RECENT_MAX)
        .map(|path| format!("{}\n", path.display()))
        .collect();
    if let Err(error) = std::fs::write(&path, contents) {
        eprintln!("no se pudo guardar la lista de recientes: {error:#}");
    }
}

fn recent_projects_path() -> Option<PathBuf> {
    let root = std::env::var_os("APPDATA").or_else(|| std::env::var_os("LOCALAPPDATA"))?;
    Some(
        PathBuf::from(root)
            .join("Nebula")
            .join("recent-projects.txt"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_preserves_state() {
        let mut file = ProjectFile::default();
        file.frames = vec![
            PathBuf::from(r"C:\fotos\lua.arw"),
            PathBuf::from("relativa.jpg"),
        ];
        file.stack_mode = StackMode::Trails;
        file.freeze_ground = true;
        file.ground_horizon = 0.42;
        file.ground_feather = 0.05;
        file.sigma = 3.2;
        file.black = 0.02;
        file.white = 0.95;
        file.gamma = 1.1;
        file.wb_temp = -12.5;
        file.wb_tint = 4.0;
        file.tone = DevelopAdjustments {
            exposure_ev: 1.25,
            whites: 0.3,
            highlights: -0.15,
            blacks: 0.2,
            shadows: -0.35,
            contrast: 12.0,
            intensity: 0.4,
            saturation: 0.65,
        };
        file.sky_mask = Some(MaskSave {
            width: 2,
            height: 2,
            color: [10, 20, 30],
            opacity: 0.5,
            visible: false,
            pixels: vec![10, 40, 70, 100],
        });

        let path = std::env::temp_dir().join("nebula_roundtrip_test.nebula");
        file.write_to(&path).expect("write");
        let parsed = ProjectFile::read_from(&path).expect("read");
        std::fs::remove_file(&path).ok();

        assert_eq!(parsed.frames.len(), 2);
        assert_eq!(parsed.frames[0], PathBuf::from(r"C:\fotos\lua.arw"));
        assert_eq!(
            parsed.frames[1],
            std::env::current_dir().unwrap().join("relativa.jpg")
        );
        assert_eq!(parsed.stack_mode, StackMode::Trails);
        assert!(parsed.freeze_ground);
        assert_eq!(parsed.ground_horizon, 0.42);
        assert_eq!(parsed.ground_feather, 0.05);
        assert_eq!(parsed.sigma, 3.2);
        assert_eq!(parsed.black, 0.02);
        assert_eq!(parsed.white, 0.95);
        assert_eq!(parsed.gamma, 1.1);
        assert_eq!(parsed.wb_temp, -12.5);
        assert_eq!(parsed.wb_tint, 4.0);
        assert_eq!(parsed.tone.exposure_ev, 1.25);
        assert_eq!(parsed.tone.saturation, 0.65);
        let sky = parsed.sky_mask.expect("sky mask");
        assert_eq!(sky.width, 2);
        assert_eq!(sky.height, 2);
        assert_eq!(sky.color, [10, 20, 30]);
        assert_eq!(sky.opacity, 0.5);
        assert!(!sky.visible);
        assert_eq!(sky.pixels, vec![10, 40, 70, 100]);
        assert!(parsed.horizon_mask.is_none());
    }

    #[test]
    fn rejects_missing_version() {
        let path = std::env::temp_dir().join("nebula_bad_project_test.nebula");
        std::fs::write(&path, "[frames]\nframe=a.jpg\n").unwrap();
        let result = ProjectFile::read_from(&path);
        std::fs::remove_file(&path).ok();
        assert!(result.is_err());
    }
}
