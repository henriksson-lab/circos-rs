//! Circos::Division.
use super::ctx::Ctx;
use super::debug::dbg_group;
use super::error::{Result, fatal_error};
use super::utils::{hide, make_list, seek_parameter};
use crate::perl::{V, fmt_num, split_rx, str_to_num};

/// A number as it comes back from use as a hash key. Merges values that differ by roundoff.
fn key(x: f64) -> f64 {
    str_to_num(&fmt_num(x)) + 0.0
}

/// `[y0,y1]` parameters of a block, limited to `[min,max]`
fn limits(pp: &[V], min: f64, max: f64) -> (f64, f64) {
    let y = |k| parse_value(&seek_parameter(k, pp), min, max);
    let ystart = y("y0").filter(|y| *y >= min).unwrap_or(min);
    let yend = y("y1").filter(|y| *y <= max).unwrap_or(max);
    (ystart, yend)
}

fn block_path(block: &V, param_path: &[V]) -> Vec<V> {
    std::iter::once(block).chain(param_path).cloned().collect()
}

/// Array of {block,y0,y1}, largest first. Without a range, y0 and y1 are undefined.
pub(crate) fn make_ranges(
    _cx: &Ctx,
    blocks: &V,
    param_path: &[V],
    min: Option<f64>,
    max: Option<f64>,
) -> Result<Vec<V>> {
    let item = |y0: Option<f64>, y1: Option<f64>, block: &V| {
        V::hash_of([
            ("y0", y0.into()),
            ("y1", y1.into()),
            ("block", block.clone()),
        ])
    };
    let blocks = make_list(blocks);
    let (min, max) = match (min, max) {
        (None, None) => return Ok(blocks.iter().map(|b| item(None, None, b)).collect()),
        (Some(min), Some(max)) => (min, max),
        _ => return Ok(Vec::new()),
    };
    let mut divisions = Vec::new();
    for block in &blocks {
        let pp = block_path(block, param_path);
        if hide(&pp) {
            continue;
        }
        let (ystart, yend) = limits(&pp, min, max);
        let sort = (key(yend - ystart), key(ystart));
        divisions.push((sort, item(Some(ystart), Some(yend), block)));
    }
    divisions.sort_by(|((s1, y1), _), ((s2, y2), _)| s2.total_cmp(s1).then(y1.total_cmp(y2)));
    Ok(divisions.into_iter().map(|d| d.1).collect())
}

/// Array of {block,pos,spacing}, sorted by decreasing spacing, then position. `min` and `max`
/// default to `r0` and `r1`.
pub(crate) fn make_divisions(
    cx: &Ctx,
    blocks: &V,
    param_path: &[V],
    min: Option<f64>,
    max: Option<f64>,
    r0: f64,
    r1: f64,
) -> Result<Vec<V>> {
    let (min, max) = min.zip(max).unwrap_or((r0, r1));
    let mut divisions: Vec<(f64, f64, V)> = Vec::new();
    for block in make_list(blocks) {
        let pp = block_path(&block, param_path);
        if hide(&pp) {
            continue;
        }
        let skip = parse_position(&seek_parameter("position_skip", &pp), min, max);
        let mut pos = parse_position(&seek_parameter("position", &pp), min, max);
        // Relative to the size of the range, not to its start
        let spacing = parse_value(&seek_parameter("spacing", &pp), 0.0, max - min);
        let (ystart, yend) = limits(&pp, min, max);
        if let Some(s) = spacing {
            pos.extend(parse_spacing(cx, s, ystart, yend, min, max)?);
        }
        pos.sort_by(f64::total_cmp);
        pos.dedup();
        let spacing = spacing.map_or(0.0, key);
        let tol = spacing / 1000.0; // float roundoff causes problems without it
        for pos in pos {
            let skipped = skip.contains(&pos) || pos < ystart - tol || pos > yend + tol;
            let mark = if skipped { " " } else { "+" };
            dbg_group!(cx, "axis", "line", mark, spacing, pos, block.get("color"));
            if !skipped {
                divisions.push((spacing, pos, block.clone()));
            }
        }
    }
    divisions.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.total_cmp(&b.1)));
    // The first block wins at each position and spacing.
    divisions.dedup_by(|b, a| a.0 == b.0 && a.1 == b.1);
    // Of the automatic positions only the one with the largest spacing is used.
    let mut seen = std::collections::HashSet::new();
    divisions.retain(|(spacing, pos, _)| *spacing == 0.0 || seen.insert(pos.to_bits()));
    let out = divisions.into_iter().map(|(spacing, pos, block)| {
        V::hash_of([
            ("spacing", spacing.into()),
            ("pos", pos.into()),
            ("block", block),
        ])
    });
    Ok(out.collect())
}

/// Comma separated positions
fn parse_position(str: &V, min: f64, max: f64) -> Vec<f64> {
    let Ok(comma) = crate::perl::rx(r"\s*,\s*") else {
        return Vec::new();
    };
    let list = split_rx(&comma, &str.str());
    let it = list.into_iter();
    it.filter_map(|p| parse_value(&p.into(), min, max).map(key))
        .collect()
}

/// Multiples of `spacing` from `min` that are in `[ystart,yend]`
fn parse_spacing(
    cx: &Ctx,
    spacing: f64,
    ystart: f64,
    yend: f64,
    min: f64,
    max: f64,
) -> Result<Vec<f64>> {
    // The range is reversed if e.g. `r0` in pixels is outside of a relative `r1` on an ideogram.
    if spacing == 0.0 || max < min {
        return Ok(Vec::new());
    }
    let num_axes = (max - min) / spacing;
    // A negative spacing would never reach the end.
    if num_axes > 1000.0 || spacing < 0.0 {
        let args = [spacing.into(), num_axes.into()];
        return Err(fatal_error(cx, "track", "too_many_axes", &args));
    }
    let tol = spacing / 1000.0;
    let mut out = Vec::new();
    let mut y = min;
    while y <= max + tol && y <= yend + tol {
        if y >= ystart - tol {
            out.push(key(y));
        }
        let next = y + spacing;
        if next == y {
            break; // spacing is below the precision of y
        }
        y = next;
    }
    Ok(out)
}

/// `0.1r` is relative to the range: 12 for [10,30]. `None` if undefined.
fn parse_value(value: &V, min: f64, max: f64) -> Option<f64> {
    if let V::Num(n) = value {
        return Some(*n);
    }
    let s = value.opt_str()?;
    Some(match s.strip_suffix('r') {
        Some(f) if !f.is_empty() => min + str_to_num(f) * (max - min),
        _ => str_to_num(&s),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::perl::sprintf;

    /// Blocks as `a=1;b=2|c=3`; `n` is their index.
    fn blocks(s: &str) -> V {
        let block = |(n, b): (usize, &str)| {
            let h = V::hash_of([("n", n.into())]);
            for (k, v) in b.split(';').filter_map(|p| p.split_once('=')) {
                h.set(k, v);
            }
            h
        };
        V::arr(s.split('|').enumerate().map(block).collect())
    }
    fn show(v: &[V], a: &str, b: &str) -> String {
        let row = |d: &V| sprintf("%g,%g,%s", &[d.get(a), d.get(b), d.path(&["block", "n"])]);
        v.iter().map(row).collect::<Vec<_>>().join(" ")
    }
    fn div(s: &str, min: f64, max: f64) -> Result<String> {
        let cx = Ctx::new(Default::default(), false);
        let v = make_divisions(&cx, &blocks(s), &[], Some(min), Some(max), 0.0, 1.0)?;
        Ok(show(&v, "spacing", "pos"))
    }

    #[test]
    fn divisions() {
        for (s, min, max, want) in [
            ("spacing=3|spacing=6", 0.0, 10.0, "6,0,1 6,6,1 3,3,0 3,9,0"),
            (
                "spacing=0.1r|spacing=0.5r|position=0.33r,0.5r",
                0.0,
                10.0,
                "5,0,1 5,5,1 5,10,1 1,1,0 1,2,0 1,3,0 1,4,0 1,6,0 1,7,0 1,8,0 1,9,0 0,3.3,2 0,5,2",
            ),
            (
                "spacing=2;position_skip=4,0.5r;y0=1;y1=9",
                0.0,
                10.0,
                "2,2,0 2,6,0 2,8,0",
            ),
        ] {
            assert_eq!(div(s, min, max).unwrap(), want, "{s}");
        }
        // y1 is relative to the range, wherever that starts.
        assert_eq!(
            div("spacing=5;y1=0.5r", 10.0, 20.0).unwrap(),
            "5,10,0 5,15,0"
        );
        for bad in ["spacing=0.0001r", "spacing=-1"] {
            assert!(div(bad, 0.0, 1.0).is_err());
        }
        assert_eq!(div("spacing=1", 1e300, 1e300).unwrap(), "1,1e+300,0");
    }

    #[test]
    fn ranges() {
        let cx = Ctx::new(Default::default(), false);
        for (s, want) in [
            (
                "y0=0.2r;y1=0.4r|y0=0.6r|y1=0.3r|y0=3;y1=5",
                "6,10,1 0,3,2 2,4,0 3,5,3",
            ),
            ("y0=-5;y1=500", "0,10,0"),
            ("show=0|y0=1", "1,10,1"),
        ] {
            let v = make_ranges(&cx, &blocks(s), &[], Some(0.0), Some(10.0)).unwrap();
            assert_eq!(show(&v, "y0", "y1"), want, "{s}");
        }
        let v = make_ranges(&cx, &blocks("a=1|hide=1"), &[], None, None).unwrap();
        assert_eq!(v.len(), 2);
    }
}
