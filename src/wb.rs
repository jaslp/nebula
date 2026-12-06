//! Conversión de balance de blancos (temperatura y tinte) de Nebulb.
//!
//! Origen: `fb::Convert_WBTemperature_*` y `fb::Convert_WBTint_*` en fblib.dll
//! (delegan en FUN_18034cf70 / d050 / d1a0 / d260). Las tablas están en
//! 0x1807988c0..0x1807989a0 de la DLL. Las cuatro funciones están
//! descompiladas; las tablas leídas directamente de la imagen.
//!
//! Esquema común: el valor relativo (-1..=1) se normaliza a v = (rel + 1) / 2 y
//! se reparte sobre tramos lineales. Cada tramo consume una fracción
//! `WIDTHS[i]` de v y aporta `SPANS[i]` unidades del valor absoluto.

// ---------- Temperatura ----------

pub const KELVIN_MIN: f64 = 2000.0;
pub const KELVIN_MAX: f64 = 30000.0;

const T_WIDTHS: [f64; 4] = [0.50, 0.25, 0.15, 0.10];
const T_SPANS_A: [f64; 4] = [5000.0, 3000.0, 3000.0, 17000.0];
const T_SPANS_B: [f64; 4] = [3454.027643227172, 4545.972356772828, 3000.0, 17000.0];

/// Variante de tabla. Los wrappers públicos de la DLL (flag != 0) usan `A`.
/// `B` es la que usa el motor para los sliders en porcentaje del modo manual
/// (`FUN_180360660`): con 0 % da 5454 K y tinte -12.99.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Variant {
    A,
    B,
}

fn t_spans(v: Variant) -> &'static [f64; 4] {
    match v {
        Variant::A => &T_SPANS_A,
        Variant::B => &T_SPANS_B,
    }
}

/// Relativo (-1..=1) -> kelvin.
pub fn temperature_relative_to_kelvin(rel: f64, variant: Variant) -> f64 {
    let mut v = (rel.clamp(-1.0, 1.0) + 1.0) * 0.5;
    let spans = t_spans(variant);
    let mut kelvin = KELVIN_MIN;
    for i in 0..4 {
        if v <= 0.0 {
            break;
        }
        let used = v.min(T_WIDTHS[i]);
        v -= used;
        kelvin += used * spans[i] / T_WIDTHS[i];
    }
    kelvin
}

/// Kelvin -> relativo (-1..=1). Equivale a `FUN_18034d050`.
pub fn temperature_kelvin_to_relative(kelvin: f64, variant: Variant) -> f64 {
    let mut rem = kelvin.clamp(KELVIN_MIN, KELVIN_MAX) - KELVIN_MIN;
    let spans = t_spans(variant);
    let mut v = 0.0;
    for i in 0..4 {
        if rem <= 0.0 {
            break;
        }
        let used = rem.min(spans[i]);
        rem -= used;
        v += used * T_WIDTHS[i] / spans[i];
    }
    ((v - 0.5) * 2.0).clamp(-1.0, 1.0)
}

// ---------- Tinte ----------

const N_WIDTHS: [f64; 3] = [0.17, 0.66, 0.17];
const N_SPANS: [f64; 3] = [50.0, 100.0, 50.0];

/// Origen del rango absoluto del tinte: `A` va de -100 a 100;
/// `B` (modo manual del motor) va de -112.99352384370947 a 87.00647615629053.
fn tint_start(variant: Variant) -> f64 {
    match variant {
        Variant::A => -100.0,
        Variant::B => -112.99352384370947,
    }
}

/// Relativo (-1..=1) -> tinte absoluto.
pub fn tint_relative_to_absolute(rel: f64, variant: Variant) -> f64 {
    let mut v = (rel.clamp(-1.0, 1.0) + 1.0) * 0.5;
    let mut out = tint_start(variant);
    for i in 0..3 {
        if v <= 0.0 {
            break;
        }
        let used = v.min(N_WIDTHS[i]);
        v -= used;
        out += used * N_SPANS[i] / N_WIDTHS[i];
    }
    out
}

/// Tinte absoluto -> relativo (-1..=1). Equivale a `FUN_18034d260`.
pub fn tint_absolute_to_relative(abs: f64, variant: Variant) -> f64 {
    let start = tint_start(variant);
    let mut rem = abs.clamp(start, start + 200.0) - start;
    let mut v = 0.0;
    for i in 0..3 {
        if rem <= 0.0 {
            break;
        }
        let used = rem.min(N_SPANS[i]);
        rem -= used;
        v += used * N_WIDTHS[i] / N_SPANS[i];
    }
    ((v - 0.5) * 2.0).clamp(-1.0, 1.0)
}

// ---------- Wrappers con la semántica de la API pública ----------

/// `Convert_WBTemperature_RelativeToAbsolute(value, flag)`:
/// `flag == false` -> porcentaje (-100..=100); `true` -> kelvin (variante A).
pub fn convert_temperature_relative_to_absolute(rel: f64, flag: bool) -> f64 {
    if flag {
        temperature_relative_to_kelvin(rel, Variant::A)
    } else {
        rel.clamp(-1.0, 1.0) * 100.0
    }
}

/// `Convert_WBTemperature_AbsoluteToRelative(value, flag)`.
pub fn convert_temperature_absolute_to_relative(abs: f64, flag: bool) -> f64 {
    if flag {
        temperature_kelvin_to_relative(abs, Variant::A)
    } else {
        abs.clamp(-100.0, 100.0) * 0.01
    }
}

/// `Convert_WBTint_RelativeToAbsolute(value, flag)`.
pub fn convert_tint_relative_to_absolute(rel: f64, flag: bool) -> f64 {
    if flag {
        tint_relative_to_absolute(rel, Variant::A)
    } else {
        rel.clamp(-1.0, 1.0) * 100.0
    }
}

/// `Convert_WBTint_AbsoluteToRelative(value, flag)`.
pub fn convert_tint_absolute_to_relative(abs: f64, flag: bool) -> f64 {
    if flag {
        tint_absolute_to_relative(abs, Variant::A)
    } else {
        abs.clamp(-100.0, 100.0) * 0.01
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn temperatura_puntos_clave() {
        assert!(close(
            temperature_relative_to_kelvin(-1.0, Variant::A),
            2000.0
        ));
        assert!(close(
            temperature_relative_to_kelvin(0.0, Variant::A),
            7000.0
        ));
        assert!(close(
            temperature_relative_to_kelvin(0.5, Variant::A),
            10000.0
        ));
        assert!(close(
            temperature_relative_to_kelvin(1.0, Variant::A),
            30000.0
        ));
        assert!(close(
            temperature_relative_to_kelvin(0.0, Variant::B),
            5454.027643227172
        ));
        assert!(close(
            temperature_relative_to_kelvin(9.0, Variant::A),
            30000.0
        ));
    }

    #[test]
    fn tinte_puntos_clave() {
        assert!(close(tint_relative_to_absolute(-1.0, Variant::A), -100.0));
        assert!(close(tint_relative_to_absolute(0.0, Variant::A), 0.0));
        assert!(close(tint_relative_to_absolute(1.0, Variant::A), 100.0));
        assert!(close(
            tint_relative_to_absolute(-1.0, Variant::B),
            -112.99352384370947
        ));
        assert!(close(
            tint_relative_to_absolute(1.0, Variant::B),
            87.00647615629053
        ));
    }

    #[test]
    fn modo_porcentaje() {
        assert!(close(
            convert_temperature_relative_to_absolute(0.25, false),
            25.0
        ));
        assert!(close(convert_tint_absolute_to_relative(-50.0, false), -0.5));
    }

    #[test]
    fn ida_y_vuelta() {
        for var in [Variant::A, Variant::B] {
            for i in 0..=40 {
                let r = i as f64 / 20.0 - 1.0;
                let k = temperature_relative_to_kelvin(r, var);
                assert!(close(temperature_kelvin_to_relative(k, var), r));
                let t = tint_relative_to_absolute(r, var);
                assert!(close(tint_absolute_to_relative(t, var), r));
            }
        }
    }
}
