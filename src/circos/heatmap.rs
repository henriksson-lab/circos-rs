//! Circos::Heatmap.
use super::colors::rgb_color;
use super::ctx::Ctx;
use super::debug::{dbg_group, debug_or_group, printdebug_group};
use super::error::{Result, fatal_error};
use crate::perl::{V, sprintf, str_to_num};
use regex::Regex;
use std::sync::LazyLock;

pub(crate) fn report_mapping(cx: &Ctx, mapping: &V, id: &V) {
    if !debug_or_group(cx, "legend") {
        return;
    }
    let num = |x: Option<f64>, undef: &str| -> V {
        x.map_or_else(|| undef.into(), |x| sprintf("%4.1f", &[x.into()]).into())
    };
    for item in mapping.list() {
        let get = |k: &str| item.get(k).opt_num();
        let diff = |a: &str, b: &str| get(b).zip(get(a)).map(|(b, a)| b - a);
        let value = item.get("value");
        let rgb = if value.defined() {
            rgb_color(cx, &value).map_or(String::new(), |c| c.map(|x| x.to_string()).join(","))
        } else {
            "-".into()
        };
        let msg = [
            id.clone(),
            num(get("min"), "-inf"),
            num(get("max"), "+inf"),
            num(diff("min", "max"), " inf"),
            num(get("min_remap"), "-inf"),
            num(get("max_remap"), "+inf"),
            num(diff("min_remap", "max_remap"), " inf"),
            sprintf("%2d", &[item.get("i")]).into(),
            value,
            rgb.into(),
        ];
        printdebug_group(cx, "legend", &msg);
    }
}

/// Interval [min,max) that maps to encoding `i`
#[derive(Default)]
struct Region {
    min: Option<f64>,
    max: Option<f64>,
    i: i64,
    min_remap: Option<f64>,
    max_remap: Option<f64>,
}

struct Boundary {
    pos: f64,
    i: i64,
    from: Option<f64>,
}

/// `encode_mapping(...)`: array of {min,max,i,value}, and {min_remap,max_remap} if there is more
/// than one encoding.
///
/// ```text
/// encodings: 0,1,2,3,...,n,n+1
///
///  method      min             max
///     0,1      0|0 1 2 ... n n+1|n+1
///       0      0|001122...445577|7     [min,max] divided uniformly
///       1      0|01122...4455667|7               division at edges 1/2 of others
///       2      0|1  2  ... n-1 n|n+1             divided uniformly, 0,n+1 encode data extremes
/// ```
///
/// With `base` (`scale_log_base`) the fraction `f` of the plot range has encoding
/// `n * f**base`: below 1 small values get more of the encodings, above 1 large values do. The
/// tutorials of Circos have it the other way around (CIRCOS-B081).
pub(crate) fn encode_mapping(
    cx: &Ctx,
    plot_min: Option<f64>,
    plot_max: Option<f64>,
    encodings: &[V],
    method: &V,
    base: Option<f64>,
    boundaries: &V,
) -> Result<V> {
    let n = encodings.len();
    let (min, max) = (plot_min.unwrap_or(0.0), plot_max.unwrap_or(0.0));
    let mut legend = vec![Region::default()];
    if n != 1 {
        legend[0].max = plot_min;
        encode_mapping_region(&mut legend, min, max, n, method.num(), base);
        legend.push(Region {
            min: plot_max,
            i: n as i64 - 1,
            ..Default::default()
        });
    }
    let mut boundaries = if boundaries.truthy() {
        parse_boundaries(cx, &boundaries.str())?
    } else {
        Vec::new()
    };
    if n > 1 {
        rescale_boundary_check(cx, &boundaries, n, min, max)?;
        rescale_mapping(cx, &mut legend, &mut boundaries, min, max);
    }
    let items = legend.into_iter().map(|l| {
        let value = usize::try_from(l.i).ok().and_then(|i| encodings.get(i));
        let item = V::hash_of([
            ("min", l.min.into()),
            ("max", l.max.into()),
            ("i", l.i.into()),
            ("value", value.cloned().unwrap_or_default()),
        ]);
        if n > 1 {
            item.set("min_remap", l.min_remap);
            item.set("max_remap", l.max_remap);
        }
        item
    });
    Ok(V::arr(items.collect()))
}

/// `x1:z1,x2:z2,...`
fn parse_boundaries(cx: &Ctx, str: &str) -> Result<Vec<Boundary>> {
    static RX: LazyLock<Option<[Regex; 2]>> = LazyLock::new(|| {
        let real = Regex::new(&format!("^{}$", super::colorspace::REAL)).ok()?;
        Some([Regex::new("^[-+]?[0-9]+$").ok()?, real])
    });
    let is = |k: usize, s: &str| RX.as_ref().is_some_and(|r| r[k].is_match(s));
    let err = |id: &str, x: &str| Err(fatal_error(cx, "heatmap", id, &[x.into()]));
    let mut out = Vec::new();
    for b in str.trim_end_matches([',', ' ']).split(',') {
        let mut it = b.trim().split(':').map(str::trim);
        let (Some(pos), Some(i)) = (it.next(), it.next()) else {
            return err("rescale_boundary_bad_fmt", str);
        };
        if i.is_empty() && it.all(str::is_empty) {
            return err("rescale_boundary_bad_fmt", str);
        }
        if !is(0, i) {
            return err("rescale_boundary_bad_value", i);
        }
        if !is(1, pos) {
            return err("rescale_boundary_bad_position", pos);
        }
        out.push(Boundary {
            pos: str_to_num(pos),
            i: str_to_num(i) as i64,
            from: None,
        });
    }
    Ok(out)
}

/// Sanity check on rescaling boundaries.
fn rescale_boundary_check(
    cx: &Ctx,
    boundaries: &[Boundary],
    n: usize,
    min: f64,
    max: f64,
) -> Result<()> {
    let err = |id: &str, args: &[V]| Err(fatal_error(cx, "heatmap", id, args));
    let mut prev: Option<&Boundary> = None;
    for b in boundaries {
        if b.i < 0 || b.i >= n as i64 {
            let args = [b.i.into(), b.pos.into(), n.into(), (n - 1).into()];
            return err("rescale_boundary_value_out_of_bounds", &args);
        }
        if b.pos <= min || b.pos >= max {
            let args = [b.pos.into(), min.into(), max.into()];
            return err("rescale_boundary_position_out_of_bounds", &args);
        }
        if let Some(p) = prev {
            if b.i <= p.i {
                return err(
                    "rescale_boundary_value_not_increasing",
                    &[p.i.into(), b.i.into()],
                );
            }
            if b.pos <= p.pos {
                let args = [p.pos.into(), b.pos.into()];
                return err("rescale_boundary_position_not_increasing", &args);
            }
        }
        prev = Some(b);
    }
    Ok(())
}

/// Stretch the regions so that for each boundary the middle of the region of encoding `i` ends
/// up at `pos`, with linear interpolation in between. `x0`, `x1` are the ends of the plot range.
///
/// ```text
///   z0        z1        z2
/// x0  y0    x1  y1    x2  y2   ...
///             /
///        ----/
///       /
///      |
///   x1' y1'
/// ```
fn rescale_mapping(
    cx: &Ctx,
    legend: &mut [Region],
    boundaries: &mut Vec<Boundary>,
    x0: f64,
    x1: f64,
) {
    for b in boundaries.iter_mut() {
        for l in legend.iter() {
            if let (Some(min), Some(max)) = (l.min, l.max)
                && l.i == b.i
            {
                b.from = Some((min + max) / 2.0);
            }
        }
    }
    // Encodings only for values outside of the plot range have no region to move.
    boundaries.retain(|b| b.from.is_some());
    for l in legend {
        // First and last elements of the legend are never rescaled.
        let (Some(min), Some(max)) = (l.min, l.max) else {
            l.min_remap = l.min;
            l.max_remap = l.max;
            continue;
        };
        // Nearest boundaries on the left and right; [0] for rescaling min, [1] for max
        let mut from_min = [None; 2];
        let mut from_max = [None; 2];
        let mut to_min = [None; 2];
        let mut to_max = [None; 2];
        for b in boundaries.iter() {
            let pos = Some(b.pos);
            if l.i < b.i {
                for k in 0..2 {
                    from_max[k] = from_max[k].or(b.from);
                    to_max[k] = to_max[k].or(pos);
                }
            } else if l.i > b.i {
                from_min = [b.from; 2];
                to_min = [pos; 2];
            } else {
                from_max[0] = b.from;
                to_max[0] = pos;
                from_min[1] = b.from;
                to_min[1] = pos;
            }
        }
        let remap = |k: usize, x: f64| {
            let (f0, f1) = (from_min[k].unwrap_or(x0), from_max[k].unwrap_or(x1));
            let (t0, t1) = (to_min[k].unwrap_or(x0), to_max[k].unwrap_or(x1));
            let y = if f1 == f0 {
                t0
            } else {
                t0 + (x - f0) / (f1 - f0) * (t1 - t0)
            };
            dbg_group!(
                cx,
                "legend",
                sprintf(
                    "[%2d] %s [%4.1f %4.1f] -> [%4.1f %4.1f] %4.1f -> %4.1f",
                    &[
                        l.i.into(),
                        ["min", "max"][k].into(),
                        f0.into(),
                        f1.into(),
                        t0.into(),
                        t1.into(),
                        x.into(),
                        y.into()
                    ]
                )
            );
            Some(y)
        };
        let (min_remap, max_remap) = (remap(0, min), remap(1, max));
        l.min_remap = min_remap;
        l.max_remap = max_remap;
    }
}

/// Append the regions inside of the plot range; `n` is the number of encodings.
fn encode_mapping_region(
    legend: &mut Vec<Region>,
    plot_min: f64,
    plot_max: f64,
    n: usize,
    method: f64,
    base: Option<f64>,
) {
    let divisions = match method {
        0.0 | 1.0 => n as i64,
        2.0 => n as i64 - 2,
        _ => 0,
    };
    if divisions == 0 {
        legend.push(Region {
            min: Some(plot_min),
            max: Some(plot_max),
            ..Default::default()
        });
        return;
    }
    let range = plot_max - plot_min;
    let half_ends = method == 1.0;
    let d = range / (divisions - i64::from(half_ends)) as f64;
    // Adjust for the logarithmic base
    let scale = |offset: f64| match base {
        Some(b) if b > 0.0 && b != 1.0 && range != 0.0 => {
            let min = plot_min + offset;
            plot_min + ((min - plot_min) / range).powf(1.0 / b) * range
        }
        _ => plot_min + offset,
    };
    for i in 0..divisions {
        let x = i as f64;
        let (min, max) = if half_ends {
            (((x - 0.5) * d).max(0.0), ((x + 0.5) * d).min(range))
        } else {
            (x * d, (x + 1.0) * d)
        };
        legend.push(Region {
            min: Some(scale(min)),
            max: Some(scale(max)),
            i: i + i64::from(method == 2.0),
            ..Default::default()
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(range: [f64; 2], n: usize, method: i32, base: Option<f64>, b: &str) -> Result<String> {
        let cx = Ctx::new(Default::default(), false);
        let enc: Vec<V> = (0..n).map(|i| format!("c{i}").into()).collect();
        let (min, max) = (Some(range[0]), Some(range[1]));
        let m = encode_mapping(&cx, min, max, &enc, &method.into(), base, &b.into())?;
        let keys = ["value", "min_remap", "max_remap"];
        let row = |i: &V| sprintf("%s:%.4g:%.4g", &keys.map(|k| i.get(k)));
        Ok(m.list().iter().map(row).collect::<Vec<_>>().join(" "))
    }

    #[test]
    fn mappings() {
        let cases = [
            (
                [0.0, 10.0],
                3,
                0,
                None,
                "",
                "c0:0:0 c0:0:3.333 c1:3.333:6.667 c2:6.667:10 c2:10:0",
            ),
            (
                [5.0, 25.0],
                4,
                0,
                Some(2.0),
                "",
                "c0:0:5 c0:5:15 c1:15:19.14 c2:19.14:22.32 c3:22.32:25 c3:25:0",
            ),
            (
                [0.0, 16.0],
                4,
                0,
                Some(0.5),
                "",
                "c0:0:0 c0:0:1 c1:1:4 c2:4:9 c3:9:16 c3:16:0",
            ),
            (
                [0.0, 10.0],
                3,
                1,
                None,
                "",
                "c0:0:0 c0:0:2.5 c1:2.5:7.5 c2:7.5:10 c2:10:0",
            ),
            ([0.0, 10.0], 4, 2, None, "", "c0:0:0 c1:0:5 c2:5:10 c3:10:0"),
            (
                [0.0, 10.0],
                4,
                0,
                None,
                "2:1,7:3",
                "c0:0:0 c0:0:1.333 c1:1.333:3.25 c2:3.25:5.75 c3:5.75:10 c3:10:0",
            ),
            (
                [0.0, 10.0],
                4,
                2,
                None,
                "2:0,4:1",
                "c0:0:0 c1:0:6 c2:6:10 c3:10:0",
            ),
            ([0.0, 10.0], 2, 3, None, "", "c0:0:0 c0:0:10 c1:10:0"),
        ];
        for (range, n, method, base, b, want) in cases {
            assert_eq!(
                map(range, n, method, base, b).unwrap(),
                want,
                "{range:?} {method} {b}"
            );
        }
        for bad in ["3", "x:1", "3:x", "1:9", "6:0,5:1", "10:1"] {
            assert!(map([0.0, 10.0], 3, 0, None, bad).is_err(), "{bad}");
        }
        assert!(map([5.0, 5.0], 3, 0, Some(2.0), "").is_ok());
    }

    #[test]
    fn half_width_ends_stay_in_range() {
        let want = "c0:0:-1 c0:-1:-0.5 c1:-0.5:0.5 c2:0.5:1 c2:1:0";
        assert_eq!(map([-1.0, 1.0], 3, 1, None, "").unwrap(), want);
    }
}
