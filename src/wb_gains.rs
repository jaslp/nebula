//! Ganancias de balance de blancos de Nebulb (temperatura + tinte -> multiplicadores).
//!
//! Origen: `FUN_180360660` en fblib.dll y sus ayudantes (`FUN_18034d3c0`,
//! `FUN_18034d460`, `FUN_1804ca860`, `FUN_180310880`), todas descompiladas. La
//! tabla de Robertson está leída byte a byte de la DLL (0x1807a1b70, 31 filas de
//! 4 doubles: mired, u, v, pendiente).
//!
//! Flujo (modo manual, sliders en porcentaje):
//!   1. porcentaje -> (K, tinte) con la variante B de `wb.rs`.
//!   2. desplazamientos opcionales (`temp_shift`, `tint_shift`, en porcentaje).
//!   3. (K, tinte) -> (x, y) por el método de Robertson (como el SDK de DNG).
//!   4. (x, y) -> XYZ con Y = 1 -> RGB de cámara con la matriz XYZ->cámara.
//!   5. ganancias = G/R, 1, G/B, 1, normalizadas para que la menor sea 1.

use crate::wb::{Variant, temperature_relative_to_kelvin, tint_relative_to_absolute};

/// Default XYZ→camera matrix (sRGB D65). The camera matrix should come from the
/// RAW metadata; until that is wired in, this is the documented fallback.
pub const SRGB_D65_MATRIX: [[f32; 3]; 3] = [
    [3.2406, -1.5372, -0.4986],
    [-0.9689, 1.8758, 0.0415],
    [0.0557, -0.2040, 1.0570],
];

const K_MIN: f64 = 2000.0;
const K_MAX: f64 = 30000.0;
const TINT_MIN: f64 = -112.99352384370947;
const TINT_MAX: f64 = 87.00647615629053;
const EPS: f64 = 9.999999747378752e-06;

/// Tabla de Robertson: [mired, u, v, pendiente].
const ROBERTSON: [[f64; 4]; 31] = [
    [0.0, 0.18006, 0.26352, -0.24341],
    [10.0, 0.18066, 0.26589, -0.25479],
    [20.0, 0.18133, 0.26846, -0.26876],
    [30.0, 0.18208, 0.27119, -0.28539],
    [40.0, 0.18293, 0.27407, -0.3047],
    [50.0, 0.18388, 0.27709, -0.32675],
    [60.0, 0.18494, 0.28021, -0.35156],
    [70.0, 0.18611, 0.28342, -0.37915],
    [80.0, 0.1874, 0.28668, -0.40955],
    [90.0, 0.1888, 0.28997, -0.44278],
    [100.0, 0.19032, 0.29326, -0.47888],
    [125.0, 0.19462, 0.30141, -0.58204],
    [150.0, 0.19962, 0.30921, -0.70471],
    [175.0, 0.20525, 0.31647, -0.84901],
    [200.0, 0.21142, 0.32312, -1.0182],
    [225.0, 0.21807, 0.32909, -1.2168],
    [250.0, 0.22511, 0.33439, -1.4512],
    [275.0, 0.23247, 0.33904, -1.7298],
    [300.0, 0.2401, 0.34308, -2.0637],
    [325.0, 0.24702, 0.34655, -2.4681],
    [350.0, 0.25591, 0.34951, -2.9641],
    [375.0, 0.264, 0.352, -3.5814],
    [400.0, 0.27218, 0.35407, -4.3633],
    [425.0, 0.28039, 0.35577, -5.3762],
    [450.0, 0.28863, 0.35714, -6.7262],
    [475.0, 0.29685, 0.35823, -8.5955],
    [500.0, 0.30505, 0.35907, -11.324],
    [525.0, 0.3132, 0.35968, -15.628],
    [550.0, 0.32129, 0.36011, -23.325],
    [575.0, 0.32931, 0.36038, -40.77],
    [600.0, 0.33724, 0.36051, -116.45],
];

/// Porcentajes de los sliders (-100..=100) -> (kelvin, tinte) absolutos.
pub fn percent_to_kelvin_tint(temp_pct: f64, tint_pct: f64) -> (f64, f64) {
    let t = temp_pct.clamp(-100.0, 100.0) * 0.01;
    let n = tint_pct.clamp(-100.0, 100.0) * 0.01;
    let kelvin = temperature_relative_to_kelvin(t, Variant::B).clamp(K_MIN, K_MAX);
    let tint = tint_relative_to_absolute(n, Variant::B).clamp(TINT_MIN, TINT_MAX);
    (kelvin, tint)
}

/// `FUN_18034d3c0`: desplaza la temperatura en mired hacia 30000 K (p > 0) o
/// hacia 2000 K (p < 0), hasta un 80 % del recorrido con |p| = 100.
pub fn shift_temperature(kelvin: f64, p: f64) -> f64 {
    let kelvin = kelvin.clamp(K_MIN, K_MAX);
    if p.abs() > EPS {
        let mired = 1_000_000.0 / kelvin;
        let d = if p >= 0.0 {
            mired - 33.333333333333336
        } else {
            500.0 - mired
        };
        1_000_000.0 / (mired - d * p * 0.01 * 0.8)
    } else {
        kelvin
    }
}

/// `FUN_18034d460`: desplaza el tinte hacia +100 (p > 0) o -100 (p < 0), hasta
/// un 50 % del recorrido con |p| = 100.
pub fn shift_tint(tint: f64, p: f64) -> f64 {
    if p.abs() > EPS {
        if p >= 0.0 {
            (100.0 - tint) * p * 0.01 * 0.5 + tint
        } else {
            tint - (-100.0 - tint) * p * 0.01 * 0.5
        }
    } else {
        tint.clamp(-100.0, 100.0)
    }
}

/// `FUN_1804ca860`: (kelvin, tinte) -> (x, y). Robertson con la escala de tinte
/// 1/3000 en el plano uv, igual que el SDK de DNG.
pub fn kelvin_tint_to_xy(kelvin: f64, tint: f64) -> (f64, f64) {
    let mired = 1_000_000.0 / kelvin;
    let mut i = 0usize;
    while i < 29 && mired >= ROBERTSON[i + 1][0] {
        i += 1;
    }
    let j = i + 1;
    let f = (ROBERTSON[j][0] - mired) / (ROBERTSON[j][0] - ROBERTSON[i][0]);
    let g = 1.0 - f;
    let (ti, tj) = (ROBERTSON[i][3], ROBERTSON[j][3]);
    let li = (ti * ti + 1.0).sqrt();
    let lj = (tj * tj + 1.0).sqrt();
    let du = f / li + g / lj;
    let dv = f * ti / li + g * tj / lj;
    let len = (dv * dv + du * du).sqrt();
    let k = tint * (-1.0 / 3000.0);
    let v = g * ROBERTSON[j][2] + f * ROBERTSON[i][2] + dv / len * k;
    let u = g * ROBERTSON[j][1] + f * ROBERTSON[i][1] + du / len * k;
    let den = (u - 4.0 * v) + 2.0;
    (1.5 * u / den, v / den)
}

/// Ganancias [R, G, B, G2] para un iluminante (x, y) y una matriz XYZ->cámara
/// (filas R, G, B). `None` si el iluminante no es representable en la cámara
/// (la DLL conserva entonces el último valor válido).
pub fn gains_from_xy(xyz_to_cam: &[[f32; 3]; 3], x: f64, y: f64) -> Option<[f32; 4]> {
    let mut y = y.clamp(1e-6, 0.999999);
    let mut x = x.clamp(1e-6, 0.999999);
    if x + y > 0.999999 {
        let s = 0.999999 / (x + y);
        x *= s;
        y *= s;
    }
    let big_z = ((1.0 - x) - y) / y;
    let big_x = x / y;
    let row = |r: &[f32; 3]| (r[0] as f64 * big_x + r[1] as f64 + r[2] as f64 * big_z) as f32;
    let (r, g, b) = (
        row(&xyz_to_cam[0]),
        row(&xyz_to_cam[1]),
        row(&xyz_to_cam[2]),
    );
    let (rg, bg) = if g <= 1e-5 {
        (1.0f32, 1.0f32)
    } else {
        let (rg, bg) = (r / g, b / g);
        if rg <= 1e-5 || bg <= 1e-5 {
            return None;
        }
        (rg, bg)
    };
    Some(normalize_min([1.0 / rg, 1.0, 1.0 / bg, 1.0]))
}

/// `FUN_180310880`: divide por el mínimo para que la ganancia menor sea 1.
fn normalize_min(g: [f32; 4]) -> [f32; 4] {
    let min = g.iter().copied().fold(f32::MAX, f32::min);
    if min > 1e-5 {
        [g[0] / min, g[1] / min, g[2] / min, g[3] / min]
    } else {
        [1.0; 4]
    }
}

/// Camino completo en modo manual (sliders en porcentaje).
pub fn wb_gains(
    xyz_to_cam: &[[f32; 3]; 3],
    temp_pct: f64,
    tint_pct: f64,
    temp_shift: f64,
    tint_shift_pct: f64,
) -> Option<[f32; 4]> {
    let (kelvin, tint) = percent_to_kelvin_tint(temp_pct, tint_pct);
    let kelvin = shift_temperature(kelvin, temp_shift).clamp(K_MIN, K_MAX);
    let tint = shift_tint(tint, tint_shift_pct).clamp(-100.0, 100.0);
    let (x, y) = kelvin_tint_to_xy(kelvin, tint);
    gains_from_xy(xyz_to_cam, x, y)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SRGB_D65: [[f32; 3]; 3] = SRGB_D65_MATRIX;

    fn close(a: f64, b: f64, tol: f64) -> bool {
        (a - b).abs() < tol
    }

    #[test]
    fn xy_de_referencia() {
        let (x, y) = kelvin_tint_to_xy(5000.0, 0.0);
        assert!(close(x, 0.3451, 1e-3) && close(y, 0.3516, 1e-3));
        let (x, y) = kelvin_tint_to_xy(6500.0, 0.0);
        assert!(close(x, 0.31353, 1e-4) && close(y, 0.32353, 1e-4));
        let (x, y) = kelvin_tint_to_xy(6500.0, 50.0);
        assert!(close(x, 0.30941, 1e-4) && close(y, 0.35312, 1e-4));
    }

    #[test]
    fn desplazamientos() {
        assert!(close(
            shift_temperature(6500.0, 50.0),
            9466.019417475729,
            1e-6
        ));
        assert!(close(
            shift_temperature(6500.0, -50.0),
            3421.052631578947,
            1e-6
        ));
        assert!(close(shift_tint(20.0, 50.0), 40.0, 1e-9));
        assert!(close(shift_tint(20.0, -50.0), -10.0, 1e-9));
        assert!(close(shift_temperature(6500.0, 0.0), 6500.0, 1e-9));
    }

    #[test]
    fn ganancias_con_matriz_srgb() {
        let (x, y) = kelvin_tint_to_xy(6500.0, 0.0);
        let g = gains_from_xy(&SRGB_D65, x, y).unwrap();
        let esperado = [1.0, 1.0614488, 1.0078579, 1.0614488];
        for (a, b) in g.iter().zip(esperado) {
            assert!((a - b).abs() < 1e-3, "{g:?}");
        }
        let (x, y) = kelvin_tint_to_xy(3000.0, 0.0);
        let g = gains_from_xy(&SRGB_D65, x, y).unwrap();
        assert!(
            (g[2] - 6.4372).abs() < 1e-2 && (g[1] - 2.0810).abs() < 1e-2,
            "{g:?}"
        );
    }

    #[test]
    fn la_menor_ganancia_es_uno() {
        for t in [-100.0, -30.0, 0.0, 45.0, 100.0] {
            if let Some(g) = wb_gains(&SRGB_D65, t, 0.0, 0.0, 0.0) {
                let min = g.iter().copied().fold(f32::MAX, f32::min);
                assert!((min - 1.0).abs() < 1e-6, "{t}: {g:?}");
            }
        }
    }
}
