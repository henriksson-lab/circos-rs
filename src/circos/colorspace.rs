//! Circos::ColorValidate, ColorTransform, RGB, HSV, HEX and LCH: parsing and conversion of
//! color definitions.
use super::constants::{PI, PI_HALF, TWOPI};
use super::ctx::Ctx;
use super::debug::{dbg_group, printinfo};
use super::error::{Result, fatal_error};
use super::utils::{is_number, put_between, remap};
use crate::perl::{V, num::round};
use regex::Regex;
use smol_str::SmolStr;
use std::sync::LazyLock;

/// r,g,b in [0,255], not necessarily integers, and the alpha if one was given.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Rgb {
    pub rgb: [f64; 3],
    pub alpha: Option<f64>,
}

/// `$RE{num}{real}`
pub(crate) const REAL: &str = r"[-+]?(?:[0-9]+(?:\.[0-9]*)?|\.[0-9]+)(?:[eE][-+]?[0-9]+)?";

#[allow(clippy::unwrap_used)] // constant patterns, exercised by the tests
fn re(pattern: &str) -> Regex {
    Regex::new(pattern).unwrap()
}

// ---- ColorValidate ---------------------------------------------------------------------------

/// Parse a color definition, applying the transformation requested by `randomcolor` or `wmmn`.
/// `None` if `definition` does not look like color coordinates.
pub(crate) fn validate_color(
    cx: &Ctx,
    definition: &str,
    name: &str,
    strict: bool,
) -> Result<Option<Rgb>> {
    let color = if let Some(hsv) = validate_hsv(cx, definition, strict)? {
        Some(rgb_to_rgb255(hsv_to_rgb(hsv)))
    } else if let Some(lch) = validate_lch(cx, definition, strict)? {
        Some(lch_to_rgb(lch))
    } else if let Some((hex, alpha)) = validate_hex(cx, definition, strict)? {
        if let Some(a) = &alpha {
            check_alpha(cx, a, strict, definition)?;
        }
        Some(Rgb {
            rgb: hex_to_rgb(&hex),
            alpha: alpha.map(|a| V::from(a).num()),
        })
    } else {
        validate_rgb(cx, definition, strict)?
    };
    let Some(color) = color else {
        if strict {
            return Err(malformed(cx, "malformed_rgb", definition));
        }
        return Ok(None);
    };
    dbg_group!(
        cx,
        "color",
        "parsing_color",
        definition,
        "rgb",
        color.rgb[0],
        color.rgb[1],
        color.rgb[2]
    );
    for method in ["randomcolor", "wmmn"] {
        let except = cx.conf.get(method);
        if except.defined() {
            if except.str().split(',').any(|n| n == name) {
                break;
            }
            return transform_color(cx, color, definition, method).map(Some);
        }
    }
    Ok(Some(color))
}

fn malformed(cx: &Ctx, id: &str, definition: &str) -> super::error::Error {
    fatal_error(cx, "color", id, &[definition.into()])
}

/// `HEX`, `hex(HEX)`, `HEX,alpha` or `hex(HEX,alpha)`
fn validate_hex(
    cx: &Ctx,
    definition: &str,
    strict: bool,
) -> Result<Option<(String, Option<String>)>> {
    static RX: LazyLock<[Regex; 2]> = LazyLock::new(|| {
        let hex = format!(r"([0-9A-Fa-f]{{6}})(?:\s*,\s*({REAL}))?");
        [
            re(&format!(r"(?i:hex?)\s*\(\s*{hex}\s*\)")),
            re(&format!(r"^\s*{hex}\s*$")),
        ]
    });
    let bytes = definition.trim_start().as_bytes();
    let hex = bytes
        .get(..6)
        .is_some_and(|h| h.iter().all(u8::is_ascii_hexdigit));
    // Most definitions are neither; skip the regexes for those.
    let may_match = [definition.contains('('), hex];
    let mut rx = RX.iter().zip(may_match).filter(|(_, m)| *m);
    if let Some(c) = rx.find_map(|(r, _)| r.captures(definition)) {
        return Ok(Some((
            c[1].to_string(),
            c.get(2).map(|a| a.as_str().to_string()),
        )));
    }
    if strict {
        return Err(malformed(cx, "malformed_rgb", definition));
    }
    Ok(None)
}

/// `split(/\s*,\s*/, $s)`; whitespace at the ends of `s` is kept, and rejected later.
fn split_components(s: &str) -> Vec<SmolStr> {
    let last = s.matches(',').count();
    let part = |(i, mut x): (usize, &str)| {
        if i > 0 {
            x = x.trim_start();
        }
        if i < last {
            x = x.trim_end();
        }
        SmolStr::new(x)
    };
    let mut v: Vec<_> = s.split(',').enumerate().map(part).collect();
    while v.last().is_some_and(|x| x.is_empty()) {
        v.pop();
    }
    v
}

/// `r,g,b[,a]` or `rgb(r,g,b[,a])` or `rgba(...)`
fn validate_rgb(cx: &Ctx, definition: &str, mut strict: bool) -> Result<Option<Rgb>> {
    static RX: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)rgba?\s*\(\s*([0-9.,]+)\s*\)"));
    let call = definition.contains('(').then(|| RX.captures(definition));
    let rgb = if let Some(c) = call.flatten() {
        split_components(&c[1])
    } else if definition.contains(',') {
        split_components(definition)
    } else {
        Vec::new()
    };
    // This looks like a color, so it must be a valid one.
    strict |= !rgb.is_empty();
    let v = validate_rgb_components(cx, &rgb, strict, definition)?;
    if v.is_none() && strict {
        return Err(malformed(cx, "malformed_rgb", definition));
    }
    Ok(v)
}

fn validate_hsv(cx: &Ctx, definition: &str, mut strict: bool) -> Result<Option<Rgb>> {
    static RX: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)hsv\s*\(\s*([0-9.,]+)\s*\)"));
    let hsv = Some(definition)
        .filter(|d| d.contains('('))
        .and_then(|d| RX.captures(d))
        .map_or_else(Vec::new, |c| split_components(&c[1]));
    strict |= !hsv.is_empty();
    let v = validate_hsv_components(cx, &hsv, strict, definition)?;
    if v.is_none() && strict {
        return Err(malformed(cx, "malformed_hsv", definition));
    }
    Ok(v)
}

fn validate_lch(cx: &Ctx, definition: &str, mut strict: bool) -> Result<Option<Rgb>> {
    static RX: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)lch\s*\(\s*([-0-9.,]+)\s*\)"));
    let lch = Some(definition)
        .filter(|d| d.contains('('))
        .and_then(|d| RX.captures(d))
        .map_or_else(Vec::new, |c| split_components(&c[1]));
    strict |= !lch.is_empty();
    let v = validate_lch_components(cx, &lch, strict, definition)?;
    if v.is_none() && strict {
        return Err(malformed(cx, "malformed_lch", definition));
    }
    Ok(v)
}

fn validate_rgb_components(
    cx: &Ctx,
    rgb: &[SmolStr],
    strict: bool,
    str: &str,
) -> Result<Option<Rgb>> {
    validate_components(cx, rgb, strict, str, "rgb", [(0.0, 255.0); 3])
}
fn validate_hsv_components(
    cx: &Ctx,
    hsv: &[SmolStr],
    strict: bool,
    str: &str,
) -> Result<Option<Rgb>> {
    let range = [(0.0, 360.0), (0.0, 1.0), (0.0, 1.0)];
    validate_components(cx, hsv, strict, str, "hsv", range)
}
fn validate_lch_components(
    cx: &Ctx,
    lch: &[SmolStr],
    strict: bool,
    str: &str,
) -> Result<Option<Rgb>> {
    let range = [(0.0, 150.0), (0.0, 150.0), (-180.0, 360.0)];
    validate_components(cx, lch, strict, str, "lch", range)
}

/// Range check of three coordinates and an optional alpha; `None` for another count.
fn validate_components(
    cx: &Ctx,
    v: &[SmolStr],
    strict: bool,
    str: &str,
    space: &str,
    range: [(f64, f64); 3],
) -> Result<Option<Rgb>> {
    let (coord, alpha) = match v {
        [a, b, c] => ([a, b, c], None),
        [a, b, c, d] => ([a, b, c], Some(d)),
        _ => return Ok(None),
    };
    let mut rgb = [0.0; 3];
    for ((out, s), (min, max)) in rgb.iter_mut().zip(coord).zip(range) {
        // Shortcut for the thousands of plain integers in the color tables.
        if (1..=3).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit()) {
            *out = s.bytes().fold(0.0, |n, b| n * 10.0 + f64::from(b - b'0'));
            if *out <= max {
                continue;
            }
        }
        let x = V::from(s);
        if !is_number(cx, &x, "real", strict, Some(min), Some(max))? {
            return Err(fatal_error(
                cx,
                "color",
                "bad_color_component",
                &[space.into(), str.into(), x, min.into(), max.into()],
            ));
        }
        *out = x.num();
    }
    if let Some(a) = alpha {
        check_alpha(cx, a, strict, str)?;
    }
    Ok(Some(Rgb {
        rgb,
        alpha: alpha.map(|a| V::from(a).num()),
    }))
}

fn check_alpha(cx: &Ctx, alpha: &str, strict: bool, str: &str) -> Result<()> {
    if is_number(cx, &alpha.into(), "real", strict, Some(0.0), Some(1.0))? {
        return Ok(());
    }
    Err(fatal_error(
        cx,
        "color",
        "bad_alpha",
        &[str.into(), alpha.into()],
    ))
}

// ---- ColorTransform --------------------------------------------------------------------------

/// Replace a color by a random one (`randomcolor`) or by one from a green-purple scale
/// (`wmmn`). The same `name` (color definition) always gives the same result.
fn transform_color(cx: &Ctx, color: Rgb, name: &str, method: &str) -> Result<Rgb> {
    let table = &cx.colors.transform_table;
    let key = (SmolStr::new(name), SmolStr::new(method));
    if let Some(c) = table.borrow().get(&key) {
        printinfo(cx, &["random".into(), "lookup".into(), name.into()]);
        return Ok(*c);
    }
    let mut out = color;
    if method == "randomcolor" {
        let show = |c: &Rgb| {
            let v: Vec<V> = c.rgb.iter().copied().chain(c.alpha).map(V::from).collect();
            printinfo(cx, &v);
        };
        printinfo(cx, &["random".into(), "gen".into(), name.into()]);
        show(&color);
        out.rgb = [(); 3].map(|()| (cx.rand() * 256.0).trunc());
        show(&out);
        printinfo(cx, &[]);
    } else if color.rgb == [255.0; 3] {
        out.rgb = [0.0; 3];
    } else {
        let d1 = deltae([255.0, 0.0, 0.0], color.rgb);
        let d2 = deltae([0.0, 255.0, 0.0], color.rgb);
        let (d, hue) = if d1 < d2 { (d1, 40.0) } else { (d2, 150.0) };
        out = lch_to_rgb(Rgb {
            rgb: [
                remap(cx, d, 0.0, 200.0, 0.0, 150.0)?,
                remap(cx, d, 0.0, 200.0, 150.0, 0.0)?,
                hue,
            ],
            alpha: color.alpha,
        });
    }
    table.borrow_mut().insert(key, out);
    Ok(out)
}

// ---- RGB, HSV, HEX ---------------------------------------------------------------------------

/// [0,1] to integers in [0,255]
fn rgb_to_rgb255(c: Rgb) -> Rgb {
    Rgb {
        rgb: c.rgb.map(|x| round(255.0 * put_between(x, 0.0, 1.0))),
        alpha: c.alpha,
    }
}

fn hsv_to_rgb(c: Rgb) -> Rgb {
    let [h, s, v] = c.rgb;
    // 360 is the same hue as 0.
    let h = if h >= 360.0 { h - 360.0 } else { h } / 60.0;
    let i = h.floor();
    let f = h - i;
    let p = v * (1.0 - s);
    let q = v * (1.0 - s * f);
    let t = v * (1.0 - s * (1.0 - f));
    let rgb = match i as i64 {
        0 => [v, t, p],
        1 => [q, v, p],
        2 => [p, v, t],
        3 => [p, q, v],
        4 => [t, p, v],
        _ => [v, p, q],
    };
    Rgb {
        rgb,
        alpha: c.alpha,
    }
}

fn hex_to_rgb(hex: &str) -> [f64; 3] {
    let n = u32::from_str_radix(hex, 16).unwrap_or(0);
    [n >> 16 & 255, n >> 8 & 255, n & 255].map(f64::from)
}

// ---- LCH -------------------------------------------------------------------------------------

type V3 = [f64; 3];

/// sRGB (D65) to XYZ
#[allow(clippy::excessive_precision)]
const M: [V3; 3] = [
    [0.4124237575757575, 0.2126560000000000, 0.0193323636363636],
    [0.3575789999999999, 0.7151579999999998, 0.1191930000000000],
    [0.1804650000000000, 0.0721860000000000, 0.9504490000000001],
];
/// XYZ to sRGB
#[allow(clippy::excessive_precision)]
const MSTAR: [V3; 3] = [
    [3.2407109439941704, -0.9692581090654827, 0.0556349466243886],
    [-1.5372603195869781, 1.8759955135292130, -0.2039948042894247],
    [-0.4985709144606416, 0.0415556779089489, 1.0570639858633826],
];
const EPSILON: f64 = 0.008856;
const KAPPA: f64 = 903.3;

/// Distance in Lab space
fn deltae(rgb1: V3, rgb2: V3) -> f64 {
    let lab1 = rgb_to_lab(rgb1.map(|x| x / 255.0));
    let lab2 = rgb_to_lab(rgb2.map(|x| x / 255.0));
    let sum: f64 = lab1.iter().zip(lab2).map(|(a, b)| (a - b).powi(2)).sum();
    sum.sqrt()
}

fn lch_to_rgb(lch: Rgb) -> Rgb {
    rgb_to_rgb255(Rgb {
        rgb: lab_to_rgb(lchab_to_lab(lch.rgb)),
        alpha: lch.alpha,
    })
}

fn lchab_to_lab([l, c, h]: V3) -> V3 {
    let mut h = h * (TWOPI / 360.0);
    let th = h.tan();
    let mut a = c / (th * th + 1.0).sqrt();
    let mut b = (c * c - a * a).max(0.0).sqrt();
    if h < 0.0 {
        h += 2.0 * PI;
    }
    if h > PI_HALF && h < 3.0 * PI_HALF {
        a = -a;
    }
    if h > PI {
        b = -b;
    }
    [l, a, b]
}

fn lab_to_rgb(lab: V3) -> V3 {
    xyz_to_rgb(lab_to_xyz(lab, rgb_to_xyz([1.0; 3])))
}

fn rgb_to_xyz(rgb: V3) -> V3 {
    mult_v3_m33(rgb_to_linear_rgb(rgb), &M)
}

fn xyz_to_rgb(xyz: V3) -> V3 {
    linear_rgb_to_rgb(mult_v3_m33(xyz, &MSTAR))
}

fn linear_rgb_to_rgb(rgb: V3) -> V3 {
    rgb.map(|x| {
        if x.abs() <= 0.0031308 {
            12.92 * x
        } else {
            1.055 * apow(x, 1.0 / 2.4) - 0.055
        }
    })
}

fn rgb_to_linear_rgb(rgb: V3) -> V3 {
    rgb.map(|x| {
        if x.abs() <= 0.04045 {
            x / 12.92
        } else {
            apow((x + 0.055) / 1.055, 2.4)
        }
    })
}

fn rgb_to_lab(rgb: V3) -> V3 {
    xyz_to_lab(rgb_to_xyz(rgb), rgb_to_xyz([1.0; 3]))
}

fn xyz_to_lab([x, y, z]: V3, [xw, yw, zw]: V3) -> V3 {
    let [fx, fy, fz] = [x / xw, y / yw, z / zw].map(|r| {
        if r > EPSILON {
            r.powf(1.0 / 3.0)
        } else {
            (KAPPA * r + 16.0) / 116.0
        }
    });
    [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
}

fn lab_to_xyz([l, a, b]: V3, [xw, yw, zw]: V3) -> V3 {
    let yr = if l > KAPPA * EPSILON {
        ((l + 16.0) / 116.0).powf(3.0)
    } else {
        l / KAPPA
    };
    let fy = if yr > EPSILON {
        (l + 16.0) / 116.0
    } else {
        (KAPPA * yr + 16.0) / 116.0
    };
    let [xr, zr] = [a / 500.0 + fy, fy - b / 200.0].map(|f| {
        let cube = f.powf(3.0);
        if cube > EPSILON {
            cube
        } else {
            (116.0 * f - 16.0) / KAPPA
        }
    });
    [xr * xw, yr * yw, zr * zw]
}

fn mult_v3_m33(v: V3, m: &[V3; 3]) -> V3 {
    let col = |i: usize| v[0] * m[0][i] + v[1] * m[1][i] + v[2] * m[2][i];
    [col(0), col(1), col(2)]
}

/// Odd extension of `pow` to negative values
fn apow(v: f64, p: f64) -> f64 {
    if v >= 0.0 { v.powf(p) } else { -(-v).powf(p) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rgb(cx: &Ctx, def: &str) -> Option<(V3, Option<f64>)> {
        validate_color(cx, def, def, false)
            .unwrap()
            .map(|c| (c.rgb, c.alpha))
    }

    #[test]
    fn definitions() {
        let cx = Ctx::new(Default::default(), false);
        for (def, want, alpha) in [
            ("1,2,3", [1.0, 2.0, 3.0], None),
            ("rgba(9,8,7,0.1)", [9.0, 8.0, 7.0], Some(0.1)),
            ("hsv(200,0.5,0.7)", [89.0, 149.0, 179.0], None),
            ("hsv(359.5,.2,1,0.4)", [255.0, 204.0, 204.0], Some(0.4)),
            ("lch(50,60,-70)", [81.0, 113.0, 216.0], None),
            ("lch(80,100,120,0.25)", [145.0, 219.0, 0.0], Some(0.25)),
            ("lch(150,150,360)", [255.0, 238.0, 255.0], None),
            ("hex(59311c)", [89.0, 49.0, 28.0], None),
            ("FFAA06,0.25", [255.0, 170.0, 6.0], Some(0.25)),
            ("1,2,3,,", [1.0, 2.0, 3.0], None),
        ] {
            assert_eq!(rgb(&cx, def), Some((want, alpha)), "{def}");
        }
        assert_eq!(rgb(&cx, "hsv(360,1,1)"), rgb(&cx, "hsv(0,1,1)"));
        assert_eq!(rgb(&cx, "red"), None);
        for bad in [
            "1,2",
            "300,0,0",
            "1,2,x",
            "1,2,3,1.5",
            "hsv(400,1,1)",
            "lch(1,2)",
            "é,é,é",
        ] {
            assert!(validate_color(&cx, bad, bad, false).is_err(), "{bad}");
        }
    }

    #[test]
    fn transforms() {
        let cx = Ctx::new(Default::default(), false);
        cx.conf.set("wmmn", "keep");
        // Circos::ColorTransform::transform_color([10,20,30],"x","wmmn")
        assert_eq!(rgb(&cx, "10,20,30"), Some(([255.0, 190.0, 156.0], None)));
        let kept = validate_color(&cx, "10,20,30", "keep", false).unwrap();
        assert_eq!(kept.unwrap().rgb, [10.0, 20.0, 30.0]);
        cx.conf.set("randomcolor", "");
        let a = rgb(&cx, "1,1,1");
        assert_eq!(a, rgb(&cx, "1,1,1"));
        assert_ne!(a, rgb(&cx, "2,2,2"));
    }
}
