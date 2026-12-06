//! Curvas tonales de revelado de Nebulb: blancos, luces, negros, sombras, contraste.
//!
//! Origen: `FUN_1803482b0` (construcción de las LUT), `FUN_180351490` (LUT entera) y
//! `FUN_180352d10` (LUT float) de fblib.dll, y `FUN_180339a40` (tablas de pesos).
//! Todas las curvas son **curvas de Bézier** definidas por un polígono de control:
//! se muestrean y se rellena la LUT con tramos lineales entre muestras.
//!
//! Diferencias respecto a la DLL (no verificadas contra ella):
//! - El número de muestras de Bézier (`MAX_SAMPLES`) es una elección propia; el valor
//!   real no aparece en el código descompilado.
//! - El máximo (`param_4`) de la LUT de exposición tampoco aparece: no se limita por arriba.
//! - El vibrance no se multiplica por la constante `_DAT_1807d85c0` (no se pudo leer).
//! - Las funciones `*_lut_65536` trabajan en 0..=65535; la cadena completa
//!   (`develop_grid_lut`) usa la rejilla real de 160000 entradas y 20 bits.

use std::sync::OnceLock;

pub const LUT_LEN: usize = 65536;
const MAX_SAMPLES: usize = 100_000;

fn binomial(n: usize, k: usize) -> f64 {
    let mut r = 1.0;
    for i in 0..k {
        r = r * (n - i) as f64 / (i + 1) as f64;
    }
    r
}

fn bezier_point(p: &[(f64, f64)], t: f64) -> (f64, f64) {
    let n = p.len() - 1;
    let u = 1.0 - t;
    let (mut x, mut y) = (0.0, 0.0);
    for (i, &(px, py)) in p.iter().enumerate() {
        let w = binomial(n, i) * u.powi((n - i) as i32) * t.powi(i as i32);
        x += w * px;
        y += w * py;
    }
    (x, y)
}

/// LUT de `x_end + 1` entradas a partir del polígono de control de una Bézier.
pub fn bezier_lut(points: &[(f64, f64)], x_end: usize, y_max: f64, round: f64) -> Vec<f64> {
    bezier_lut_range(points, 0, x_end, y_max, round)
}

/// Igual que `bezier_lut`, rellenando solo desde `x_start`. Si la primera muestra
/// queda por encima de `x_start`, la curva arranca en la diagonal (`y = x_start`);
/// después de la última muestra sigue la diagonal (pendiente 1). `round` es 0.5 en
/// la versión entera de la DLL y 0 en la de floats.
pub fn bezier_lut_range(
    points: &[(f64, f64)],
    x_start: usize,
    x_end: usize,
    y_max: f64,
    round: f64,
) -> Vec<f64> {
    let total_variation: f64 = points.windows(2).map(|w| (w[1].0 - w[0].0).abs()).sum();
    let m = (MAX_SAMPLES as f64).min(total_variation).max(2.0) as usize;
    let mut samples: Vec<(i64, f64)> = (0..m)
        .map(|k| {
            let (x, y) = bezier_point(points, k as f64 / (m - 1) as f64);
            ((x + 0.5).floor() as i64, y)
        })
        .collect();
    if samples[0].0 > x_start as i64 {
        samples.insert(0, (x_start as i64, x_start as f64));
    }
    let mut lut: Vec<Option<f64>> = vec![None; x_end + 1];
    let set = |lut: &mut Vec<Option<f64>>, x: i64, v: f64| {
        if x >= 0 && (x as usize) <= x_end {
            lut[x as usize] = Some(v);
        }
    };
    for w in samples.windows(2) {
        let ((xa, ya), (xb, yb)) = (w[0], w[1]);
        let d = xb - xa;
        if d < 2 {
            set(&mut lut, xa, ya + round);
            continue;
        }
        for i in 0..d {
            set(
                &mut lut,
                xa + i,
                ya + i as f64 * (yb - ya) / d as f64 + round,
            );
        }
    }
    let (xl, yl) = *samples.last().unwrap();
    set(&mut lut, xl, yl + round);
    for x in (xl + 1).max(0)..=(x_end as i64) {
        set(&mut lut, x, yl + (x - xl) as f64);
    }
    let mut last = 0.0;
    lut.iter()
        .map(|v| {
            let v = v.unwrap_or(last);
            last = v;
            v.clamp(0.0, y_max)
        })
        .collect()
}

struct Weights {
    whites: Vec<f64>,
    blacks_neg: Vec<f64>,
    blacks_pos: Vec<f64>,
}

/// Tablas de pesos de `FUN_180339a40` (ba8, bf0, b48).
fn weights() -> &'static Weights {
    static W: OnceLock<Weights> = OnceLock::new();
    W.get_or_init(|| {
        let pad = |mut v: Vec<f64>| {
            v.resize(LUT_LEN, 0.0);
            v
        };
        Weights {
            whites: bezier_lut(
                &[(0., 0.), (1048., 0.), (1048., 1.), (65535., 1.)],
                65535,
                1.0,
                0.0,
            ),
            blacks_neg: pad(bezier_lut(
                &[
                    (0., 1.),
                    (2621., 1.),
                    (2621., 0.),
                    (2621., 0.),
                    (21626., 0.),
                ],
                21626,
                1.0,
                0.0,
            )),
            blacks_pos: pad(bezier_lut(
                &[(0., 1.), (655., 1.), (655., 0.), (655., 0.), (13107., 0.)],
                13107,
                1.0,
                0.0,
            )),
        }
    })
}

fn pct(v: f64) -> f64 {
    (v * 0.01).clamp(-1.0, 1.0)
}

/// Ganancia de exposición (EV limitado a [-5, 5]).
pub fn exposure_gain(ev: f64) -> f64 {
    ev.clamp(-5.0, 5.0).exp2()
}

/// Blancos, p en porcentaje. Las salidas pueden superar 65535.
pub fn whites_lut_65536(p_percent: f64) -> Vec<f32> {
    let p = pct(p_percent);
    let g = if p <= 0.0 {
        (2.0 * p).exp2()
    } else {
        (2.5 * p).exp2()
    };
    let w = &weights().whites;
    (0..LUT_LEN)
        .map(|i| (i as f64 * (w[i] * (g - 1.0) + 1.0) + 0.5).floor() as f32)
        .collect()
}

/// Negros, p en porcentaje.
pub fn blacks_lut_65536(p_percent: f64) -> Vec<f32> {
    let p = pct(p_percent);
    let k = if p <= 0.0 { 4.0 } else { 2.0 };
    let g = (k * p).exp2() - 1.0;
    let w = if p >= 0.0 {
        &weights().blacks_pos
    } else {
        &weights().blacks_neg
    };
    (0..LUT_LEN)
        .map(|i| (i as f64 * (w[i] * g + 1.0) + 0.5).floor() as f32)
        .collect()
}

fn r(v: f64) -> f64 {
    (v + 0.5).floor()
}

fn highlights_points(p_percent: f64) -> [(f64, f64); 6] {
    let d = pct(p_percent) * 43253.1 * 0.70710677;
    [
        (0., 0.),
        (13107., 13107.),
        (22937., 22937.),
        (r(32767.5 - d), r(d + 32767.5)),
        (49151., 49151.),
        (65535., 65535.),
    ]
}

/// Luces, p en porcentaje.
pub fn highlights(p_percent: f64) -> Vec<f32> {
    let pts = highlights_points(p_percent);
    bezier_lut(&pts, 65535, 65535.0, 0.5)
        .into_iter()
        .map(|v| v as f32)
        .collect()
}

fn shadows_points(p_percent: f64) -> [(f64, f64); 7] {
    let d = pct(p_percent) * 7864.1997 * 0.70710677;
    [
        (0., 0.),
        (398., 398.),
        (r(8191.875 - d), r(d + 8191.875)),
        (10485., 10485.),
        (9338., 9338.),
        (8191., 8191.),
        (65535., 65535.),
    ]
}

/// Sombras, p en porcentaje.
pub fn shadows(p_percent: f64) -> Vec<f32> {
    let pts = shadows_points(p_percent);
    bezier_lut(&pts, 65535, 1_048_575.0, 0.5)
        .into_iter()
        .map(|v| v as f32)
        .collect()
}

type CurvePoints = [(f64, f64); 4];

fn contrast_points(p_percent: f64) -> (CurvePoints, CurvePoints) {
    let q = pct(p_percent) * 0.55 + 0.25;
    let c = q * 44023.23 * 0.70710677;
    (
        [
            (0., 0.),
            (163., 163.),
            (r(1638.375 * (1.0 + q)), r(1638.375 * (1.0 - q))),
            (3276., 3276.),
        ],
        [
            (3276., 3276.),
            (r(34405.875 - c), r(34405.875 + c)),
            (58981., 58981.),
            (65535., 65535.),
        ],
    )
}

/// Contraste, p en porcentaje. Con p = 0 la curva **no** es la identidad (q = 0.25).
pub fn contrast(p_percent: f64) -> Vec<f32> {
    let (first, second) = contrast_points(p_percent);
    let l1 = bezier_lut(&first, 65535, 1_048_575.0, 0.5);
    let l2 = bezier_lut(&second, 65535, 1_048_575.0, 0.5);
    (0..LUT_LEN)
        .map(|x| (if x < 3276 { l1[x] } else { l2[x] }) as f32)
        .collect()
}

/// Parámetros en porcentaje (-100..=100).
#[derive(Clone, Copy, Debug, Default)]
pub struct ToneParams {
    pub whites: f64,
    pub highlights: f64,
    pub blacks: f64,
    pub shadows: f64,
    pub contrast: f64,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct DevelopAdjustments {
    pub exposure_ev: f64,
    pub whites: f64,
    pub highlights: f64,
    pub blacks: f64,
    pub shadows: f64,
    pub contrast: f64,
    pub intensity: f64,
    pub saturation: f64,
}

const CONTRAST_IDENTITY_OFFSET: f64 = -45.45454545454545;

/// Apply reveal adjustments to the GPU-developed frame.
pub fn apply_develop_adjustments(frame: &mut crate::gpu::Frame, params: DevelopAdjustments) {
    let exposure = (params.exposure_ev != 0.0).then(|| exposure_curve(params.exposure_ev));
    let has_tone_curve = params.whites != 0.0
        || params.highlights != 0.0
        || params.blacks != 0.0
        || params.shadows != 0.0
        || params.contrast != 0.0;
    let tone_lut = has_tone_curve.then(|| {
        develop_grid_lut(ToneParams {
            whites: params.whites,
            highlights: params.highlights,
            blacks: params.blacks,
            shadows: params.shadows,
            contrast: params.contrast + CONTRAST_IDENTITY_OFFSET,
        })
    });
    let intensity_lut = (params.intensity != 0.0).then(|| vibrance_curve(params.intensity));

    for pixel in frame.pixels.as_chunks_mut::<4>().0 {
        for channel in &mut pixel[..3] {
            let mut value = if channel.is_finite() {
                channel.clamp(0.0, 1.0)
            } else {
                0.0
            };
            if let Some(curve) = &exposure {
                let index = (value * (LUT_LEN - 1) as f32).round() as usize;
                let exposed = curve[index] / 65535.0;
                value = exposed.clamp(0.0, 1.0) as f32;
            }
            if let Some(lut) = &tone_lut {
                let x = (value * 65535.0).round() as u32;
                value = (lookup(lut, x) as f32 / 65535.0).clamp(0.0, 1.0);
            }
            *channel = value;
        }

        let luminance = 0.2126 * pixel[0] + 0.7152 * pixel[1] + 0.0722 * pixel[2];
        let chroma = (pixel[0].max(pixel[1]).max(pixel[2]) - pixel[0].min(pixel[1]).min(pixel[2]))
            .clamp(0.0, 1.0);
        let vibrance = intensity_lut
            .as_ref()
            .map(|curve| {
                if chroma == 0.0 {
                    1.0
                } else {
                    let index = (chroma * (LUT_LEN - 1) as f32).round() as usize;
                    (curve[index] / 65535.0 / chroma as f64) as f32
                }
            })
            .unwrap_or(1.0);
        let saturation = 1.0 + params.saturation.clamp(-100.0, 100.0) as f32 / 100.0;
        let scale = vibrance * saturation;
        if scale != 1.0 {
            for channel in &mut pixel[..3] {
                *channel = (luminance + (*channel - luminance) * scale).clamp(0.0, 1.0);
            }
        }
    }
}

/// Apply a lower-resolution tone chain for responsive interactive previews.
pub fn apply_develop_preview_adjustments(
    frame: &mut crate::gpu::Frame,
    params: DevelopAdjustments,
) {
    let exposure = (params.exposure_ev != 0.0).then(|| exposure_curve_preview(params.exposure_ev));
    let has_tone_curve = params.whites != 0.0
        || params.highlights != 0.0
        || params.blacks != 0.0
        || params.shadows != 0.0
        || params.contrast != 0.0;
    let tone_lut = has_tone_curve.then(|| {
        develop_lut_65536(ToneParams {
            whites: params.whites,
            highlights: params.highlights,
            blacks: params.blacks,
            shadows: params.shadows,
            contrast: params.contrast + CONTRAST_IDENTITY_OFFSET,
        })
    });
    let intensity_lut = (params.intensity != 0.0).then(|| vibrance_curve(params.intensity));

    for pixel in frame.pixels.as_chunks_mut::<4>().0 {
        for channel in &mut pixel[..3] {
            let mut value = if channel.is_finite() {
                channel.clamp(0.0, 1.0)
            } else {
                0.0
            };
            if let Some(curve) = &exposure {
                let index = (value * (LUT_LEN - 1) as f32).round() as usize;
                value = (curve[index] / 65535.0).clamp(0.0, 1.0) as f32;
            }
            if let Some(lut) = &tone_lut {
                let index = (value * (LUT_LEN - 1) as f32).round() as usize;
                value = (lut[index] / 65535.0).clamp(0.0, 1.0);
            }
            *channel = value;
        }

        let luminance = 0.2126 * pixel[0] + 0.7152 * pixel[1] + 0.0722 * pixel[2];
        let chroma = (pixel[0].max(pixel[1]).max(pixel[2]) - pixel[0].min(pixel[1]).min(pixel[2]))
            .clamp(0.0, 1.0);
        let vibrance = intensity_lut
            .as_ref()
            .map(|curve| {
                if chroma == 0.0 {
                    1.0
                } else {
                    let index = (chroma * (LUT_LEN - 1) as f32).round() as usize;
                    (curve[index] / 65535.0 / chroma as f64) as f32
                }
            })
            .unwrap_or(1.0);
        let saturation = 1.0 + params.saturation.clamp(-100.0, 100.0) as f32 / 100.0;
        let scale = vibrance * saturation;
        if scale != 1.0 {
            for channel in &mut pixel[..3] {
                *channel = (luminance + (*channel - luminance) * scale).clamp(0.0, 1.0);
            }
        }
    }
}

/// LUT final simplificada (65536 entradas): encadena blancos -> luces -> negros -> sombras -> contraste. Una
/// curva con |p| <= 1e-5 no se construye (salvo el contraste, que siempre aplica).
pub fn develop_lut_65536(params: ToneParams) -> Vec<f32> {
    let active = |p: f64| pct(p).abs() > 1e-5;
    let mut luts: Vec<Vec<f32>> = Vec::new();
    if active(params.whites) {
        luts.push(whites_lut_65536(params.whites));
    }
    if active(params.highlights) {
        luts.push(highlights(params.highlights));
    }
    if active(params.blacks) {
        luts.push(blacks_lut_65536(params.blacks));
    }
    if active(params.shadows) {
        luts.push(shadows(params.shadows));
    }
    luts.push(contrast(params.contrast));
    (0..LUT_LEN)
        .map(|j| {
            let mut v = j as f32;
            for lut in &luts {
                let idx = (v + 0.5).floor().clamp(0.0, (LUT_LEN - 1) as f32) as usize;
                v = lut[idx];
            }
            v
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Rejilla real de la DLL, exposición, vibrance y cadena completa
// ---------------------------------------------------------------------------

pub const GRID_LEN: usize = 160_000;
pub const X_MAX: usize = 1_048_575;

/// Rejilla no uniforme de `FUN_180339a40`: `x_of_index` (a40, índice -> x de 20 bits)
/// y su inversa `index_of_x` (a70). Identidad hasta ~80000 y comprimida después.
pub struct Grid {
    pub x_of_index: Vec<u32>,
    pub index_of_x: Vec<u32>,
}

pub fn grid() -> &'static Grid {
    static G: OnceLock<Grid> = OnceLock::new();
    G.get_or_init(|| {
        let a40 = bezier_lut(
            &[(80000., 80000.), (159999., 159999.), (159999., 1_048_575.)],
            GRID_LEN - 1,
            X_MAX as f64,
            0.5,
        );
        let a70 = bezier_lut(
            &[(80000., 80000.), (159999., 159999.), (1_048_575., 159999.)],
            X_MAX,
            159_999.0,
            0.5,
        );
        Grid {
            x_of_index: a40.iter().map(|&v| v as u32).collect(),
            index_of_x: a70.iter().map(|&v| v as u32).collect(),
        }
    })
}

/// Blancos en el espacio x de 20 bits (por encima de 65535 el peso es 1).
fn whites_x(p_percent: f64) -> Vec<f64> {
    let p = pct(p_percent);
    let g = if p <= 0.0 {
        (2.0 * p).exp2()
    } else {
        (2.5 * p).exp2()
    };
    let w = &weights().whites;
    (0..=X_MAX)
        .map(|x| {
            let wx = if x < LUT_LEN { w[x] } else { 1.0 };
            (x as f64 * (wx * (g - 1.0) + 1.0) + 0.5)
                .floor()
                .min(X_MAX as f64)
        })
        .collect()
}

/// Negros en el espacio x de 20 bits (por encima de 65535 el peso es 0).
fn blacks_x(p_percent: f64) -> Vec<f64> {
    let p = pct(p_percent);
    let k = if p <= 0.0 { 4.0 } else { 2.0 };
    let g = (k * p).exp2() - 1.0;
    let w = if p >= 0.0 {
        &weights().blacks_pos
    } else {
        &weights().blacks_neg
    };
    (0..=X_MAX)
        .map(|x| {
            let wx = if x < LUT_LEN { w[x] } else { 0.0 };
            (x as f64 * (wx * g + 1.0) + 0.5).floor().min(X_MAX as f64)
        })
        .collect()
}

fn contrast_x(p_percent: f64) -> Vec<f64> {
    let (first, second) = contrast_points(p_percent);
    let l1 = bezier_lut(&first, X_MAX, X_MAX as f64, 0.5);
    let l2 = bezier_lut(&second, X_MAX, X_MAX as f64, 0.5);
    (0..=X_MAX)
        .map(|x| if x < 3276 { l1[x] } else { l2[x] })
        .collect()
}

/// LUT final de revelado sobre la rejilla de 160000 entradas (salida de 20 bits).
/// Cada etapa se evalúa en la rejilla y su salida se reconvierte a índice con
/// `index_of_x` para la siguiente, como en `FUN_1803482b0`.
pub fn develop_grid_lut(params: ToneParams) -> Vec<u32> {
    let g = grid();
    let active = |p: f64| pct(p).abs() > 1e-5;
    let on_grid = |xs: &[f64]| -> Vec<u32> {
        g.x_of_index
            .iter()
            .map(|&x| xs[x as usize] as u32)
            .collect()
    };
    let mut stages: Vec<Vec<u32>> = Vec::new();
    if active(params.whites) {
        stages.push(on_grid(&whites_x(params.whites)));
    }
    if active(params.highlights) {
        let l = bezier_lut(
            &highlights_points(params.highlights),
            X_MAX,
            X_MAX as f64,
            0.5,
        );
        stages.push(on_grid(&l));
    }
    if active(params.blacks) {
        stages.push(on_grid(&blacks_x(params.blacks)));
    }
    if active(params.shadows) {
        let l = bezier_lut(&shadows_points(params.shadows), X_MAX, X_MAX as f64, 0.5);
        stages.push(on_grid(&l));
    }
    stages.push(on_grid(&contrast_x(params.contrast)));
    (0..GRID_LEN)
        .map(|j| {
            let (mut idx, mut y) = (j, 0u32);
            for stage in &stages {
                y = stage[idx];
                idx = g.index_of_x[(y as usize).min(X_MAX)] as usize;
            }
            y
        })
        .collect()
}

/// Valor de la LUT final para un valor lineal `x` de 20 bits (1.0 = 65535).
pub fn lookup(lut: &[u32], x: u32) -> u32 {
    lut[grid().index_of_x[(x as usize).min(X_MAX)] as usize]
}

/// LUT de exposición en el espacio x de 20 bits (floats). EV <= 0: ganancia lineal.
/// EV > 0: un tramo lineal hasta la mitad del rango y un hombro de luces (Bézier).
pub fn exposure_curve(ev: f64) -> Vec<f64> {
    exposure_curve_to(ev, X_MAX)
}

fn exposure_curve_preview(ev: f64) -> Vec<f64> {
    exposure_curve_to(ev, LUT_LEN - 1)
}

fn exposure_curve_to(ev: f64, x_end: usize) -> Vec<f64> {
    let ev = ev.clamp(-5.0, 5.0);
    let g = exposure_gain(ev);
    if ev <= 1e-5 {
        return (0..=x_end).map(|x| g * x as f64).collect();
    }
    let a = if g >= 4.0 { g * 0.25 - 1.0 } else { 0.0 };
    let b = if g >= 6.0 { g / 6.0 - 1.0 } else { 0.0 };
    let f33 = (b * 0.100000024 + 1.0) * 65535.0;
    let f34 = (a * 0.5 + 1.0) * 65535.0;
    let p1x = r(32767.5 / g);
    let seg1 = [(0., 0.), (p1x, 32767.5)];
    let seg2 = [
        (p1x, 32767.5),
        (r(f33 / g), f33),
        (58982., 58981.5),
        (r(f34), f34),
    ];
    let l1 = bezier_lut_range(&seg1, 0, p1x as usize, f64::MAX, 0.0);
    let l2 = bezier_lut_range(&seg2, p1x as usize, x_end, f64::MAX, 0.0);
    (0..=x_end)
        .map(|x| if (x as f64) < p1x { l1[x] } else { l2[x] })
        .collect()
}

/// Curva de vibrance (65536 floats), p en porcentaje. La DLL la multiplica además por
/// una constante (`_DAT_1807d85c0`) que no se pudo leer; aquí va sin escalar.
pub fn vibrance_curve(p_percent: f64) -> Vec<f64> {
    let p = pct(p_percent);
    let pts: [(f64, f64); 4] = if p <= 0.0 {
        [
            (0., 0.),
            (6553., 6553.5),
            (13107., 13107.),
            (65535., (p * 0.8 + 1.0) * 65535.0),
        ]
    } else {
        let g = (4.0 * p).exp2();
        [
            (0., 0.),
            (r(16383.75 / g), 16383.75),
            (r(32767.5 / g), 32767.5),
            (65535., 65535.),
        ]
    };
    bezier_lut(&pts, 65535, f64::MAX, 0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(a: f32, b: f32, tol: f32) -> bool {
        (a - b).abs() <= tol
    }

    #[test]
    fn pesos_de_referencia() {
        let w = weights();
        assert!((w.whites[32768] - 0.8857).abs() < 5e-3);
        assert!((w.blacks_neg[5000] - 0.1803).abs() < 5e-3);
        assert!((w.blacks_pos[2000] - 0.2085).abs() < 5e-3);
    }

    #[test]
    fn identidad_con_parametro_cero() {
        for lut in [highlights(0.0), shadows(0.0)] {
            for &i in &[0usize, 4096, 16384, 32768, 65535] {
                assert!(near(lut[i], i as f32, 3.0), "{i}: {}", lut[i]);
            }
        }
    }

    #[test]
    fn blancos_escalan_el_extremo_alto() {
        let g = (1.25f64).exp2() as f32;
        assert!(near(whites_lut_65536(50.0)[65535], 65535.0 * g, 2.0));
        assert!(near(whites_lut_65536(-50.0)[65535], 32768.0, 2.0));
    }

    #[test]
    fn valores_de_referencia() {
        assert!(near(highlights(50.0)[32768], 43175.0, 6.0));
        assert!(near(shadows(50.0)[4096], 5854.0, 6.0));
        assert!(near(contrast(0.0)[16384], 21995.0, 6.0));
        assert!(near(contrast(0.0)[65535], 65535.0, 1.0));
    }

    #[test]
    fn contraste_por_defecto_no_es_identidad() {
        assert!(contrast(0.0)[16384] > 20000.0);
        let f = develop_lut_65536(ToneParams::default());
        assert!(near(f[32768], 39536.0, 8.0));
    }

    #[test]
    fn rejilla_ida_y_vuelta() {
        let g = grid();
        assert_eq!(g.x_of_index[0], 0);
        assert_eq!(g.x_of_index[65535], 65535);
        assert!(near(g.x_of_index[GRID_LEN - 1] as f32, 1_048_575.0, 2.0));
        assert!(near(g.index_of_x[X_MAX] as f32, 159_999.0, 2.0));
        for j in (0..GRID_LEN).step_by(97) {
            let back = g.index_of_x[g.x_of_index[j] as usize] as f32;
            assert!(near(back, j as f32, 2.0), "{j}: {back}");
        }
    }

    #[test]
    fn cadena_completa_por_defecto() {
        let lut = develop_grid_lut(ToneParams::default());
        assert_eq!(lut.len(), GRID_LEN);
        assert!(near(lookup(&lut, 16384) as f32, 21995.0, 8.0));
        assert!(near(lookup(&lut, 32768) as f32, 39536.0, 8.0));
        assert!(near(lookup(&lut, 65535) as f32, 65535.0, 2.0));
        assert!(lookup(&lut, 1_000_000) >= 65535);
    }

    #[test]
    fn exposicion() {
        let l = exposure_curve(-1.0);
        assert!((l[65535] - 32767.5).abs() < 1e-6);
        let l = exposure_curve(1.0);
        assert!((l[8192] - 16384.0).abs() < 4.0, "{}", l[8192]);
        assert!(exposure_curve(0.0)[40000] == 40000.0);
    }

    #[test]
    fn vibrance_casi_identidad_en_cero() {
        let v = vibrance_curve(0.0);
        assert!((v[32768] - 32768.0).abs() < 5.0, "{}", v[32768]);
    }

    #[test]
    fn revelado_sin_ajustes_preserva_la_imagen() {
        let pixels = vec![0.2, 0.5, 0.8, 0.4];
        let mut frame = crate::gpu::Frame::new(1, 1, pixels.clone()).unwrap();

        apply_develop_adjustments(&mut frame, DevelopAdjustments::default());

        assert_eq!(frame.pixels, pixels);
    }

    #[test]
    fn exposicion_se_aplica_al_revelado_y_preserva_alpha() {
        let mut frame = crate::gpu::Frame::new(1, 1, vec![0.1, 0.2, 0.3, 0.4]).unwrap();

        apply_develop_adjustments(
            &mut frame,
            DevelopAdjustments {
                exposure_ev: 1.0,
                ..DevelopAdjustments::default()
            },
        );

        assert!(frame.pixels[0] > 0.1);
        assert!(frame.pixels[1] > 0.2);
        assert!(frame.pixels[2] > 0.3);
        assert_eq!(frame.pixels[3], 0.4);
    }

    #[test]
    fn saturacion_cero_convierte_a_luminancia() {
        let mut frame = crate::gpu::Frame::new(1, 1, vec![0.1, 0.2, 0.4, 0.7]).unwrap();

        apply_develop_adjustments(
            &mut frame,
            DevelopAdjustments {
                saturation: -100.0,
                ..DevelopAdjustments::default()
            },
        );

        assert!((frame.pixels[0] - frame.pixels[1]).abs() < 1e-6);
        assert!((frame.pixels[1] - frame.pixels[2]).abs() < 1e-6);
        assert_eq!(frame.pixels[3], 0.7);
    }

    #[test]
    fn curvas_tonales_se_aplican_al_revelado() {
        let mut frame = crate::gpu::Frame::new(1, 1, vec![0.2, 0.4, 0.7, 0.6]).unwrap();
        let original = frame.pixels.clone();

        apply_develop_adjustments(
            &mut frame,
            DevelopAdjustments {
                highlights: 50.0,
                ..DevelopAdjustments::default()
            },
        );

        assert_ne!(&frame.pixels[..3], &original[..3]);
        assert_eq!(frame.pixels[3], original[3]);
    }

    #[test]
    fn preview_tonal_se_aproxima_al_revelado_completo_y_preserva_alpha() {
        let pixels: Vec<f32> = (0..64)
            .flat_map(|i| {
                [
                    i as f32 / 63.0,
                    (i * 17 % 64) as f32 / 63.0,
                    (i * 37 % 64) as f32 / 63.0,
                    (i % 11) as f32 / 10.0,
                ]
            })
            .collect();
        let mut complete = crate::gpu::Frame::new(8, 8, pixels.clone()).unwrap();
        let mut preview = complete.clone();
        let params = DevelopAdjustments {
            exposure_ev: 0.7,
            whites: 25.0,
            highlights: -20.0,
            blacks: 30.0,
            shadows: -40.0,
            contrast: 50.0,
            intensity: 20.0,
            saturation: -15.0,
        };

        apply_develop_adjustments(&mut complete, params);
        apply_develop_preview_adjustments(&mut preview, params);

        let full_pixels = complete.pixels.as_chunks::<4>().0;
        let preview_pixels = preview.pixels.as_chunks::<4>().0;
        let original_pixels = pixels.as_chunks::<4>().0;
        let max_rgb_error = full_pixels
            .iter()
            .zip(preview_pixels)
            .flat_map(|(full, fast)| {
                (0..3).map(move |channel| (full[channel] - fast[channel]).abs())
            })
            .fold(0.0f32, f32::max);
        assert!(max_rgb_error <= 0.001, "max RGB error: {max_rgb_error}");
        for (full, original) in full_pixels.iter().zip(original_pixels) {
            assert_eq!(full[3], original[3]);
        }
        for (fast, original) in preview_pixels.iter().zip(original_pixels) {
            assert_eq!(fast[3], original[3]);
        }
    }

    #[test]
    fn contraste_neutro_es_identidad_para_el_revelado() {
        let curve = contrast(CONTRAST_IDENTITY_OFFSET);
        for &index in &[0usize, 4096, 16384, 32768, 65535] {
            assert!(
                (curve[index] - index as f32).abs() <= 2.0,
                "{index}: {}",
                curve[index]
            );
        }
    }
}
