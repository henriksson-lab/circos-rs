//! Circos.pm run: label placement of text tracks.
// Negated comparisons are deliberate: they are also true for NaN.
#![allow(clippy::neg_cmp_op_on_partial_ord)]
use super::constants::{DEGRANGE, RAD2DEG, TWOPI};
use super::ctx::Ctx;
use super::debug::{dbg_group, debug_or_group};
use super::error::{Error, Result};
use super::font::{get_font_file_from_key, get_label_size};
use super::layout::{get_ideogram_by_idx, get_ideogram_idx, getanglepos};
use super::unit::{unit_convert, unit_parse, unit_strip, unit_validate};
use super::utils::{is_hidden, seek_parameter, show};
use crate::perl::num::{cmp_num, round};
use crate::perl::{IntSpan, V, rx, split_rx};
use smol_str::SmolStr;
use std::collections::HashMap;

/// Offset of the height array, so that a label at 0 degrees does not touch the array's start.
const ARRAY_DEG_OFFSET: f64 = 45.0;
/// Limits on what a configuration can request: samples around the circle, and shifts per label.
const MAX_STACK: f64 = 2e7;
/// Limit on the work of placing the labels of a track, in units of about 1 ns
const MAX_WORK: usize = 40_000_000_000;
const MAX_SHIFTS: f64 = 1e6;

/// `split(/[, ]+/, $link_dims)`
pub(super) fn split_link_dims(dims: &V) -> Result<Vec<V>> {
    let re = rx("[, ]+").map_err(|e| Error::other("regex", e))?;
    let dims = dims.str();
    Ok(split_rx(&re, &dims).into_iter().map(V::from).collect())
}

/// What the placement needs to know about a label, and what it decides.
#[derive(Default, Clone, Debug)]
struct Label {
    value: V,
    /// Original angle and radius of the foot of the label.
    angle: f64,
    radius: f64,
    /// Size along the circle and along the radius.
    dima: f64,
    dimr: f64,
    rpadding: f64,
    /// Angular padding with its unit
    padding: V,
    /// Shifts are multiples `0..=nshift` of `snuggle_sampling`, in both directions.
    snuggle_sampling: f64,
    nshift: i64,
    tolerance: f64,
    link_tolerance: f64,

    layer: Option<i64>,
    angle_new: f64,
    radius_shift: f64,
    skip: bool,
}

impl Label {
    /// Angular padding in pixels. Upstream looks at it only when it places the label.
    fn padding_for(&self, cx: &Ctx, dima: f64) -> Result<f64> {
        let padding = unit_validate(cx, &self.padding, "plots/plot/padding", &["r", "p"])?;
        unit_convert(cx, &padding, "p", &[("rp", dima)])
    }
}

/// Track-wide placement parameters.
#[derive(Default, Clone, Debug)]
struct Placement {
    /// `$angular_resolution`: samples per degree.
    resolution: f64,
    r1: f64,
    angle_offset: f64,
    /// `text_snuggle_method eq "span"` instead of `"array"`.
    span: bool,
    link_overlap_test: bool,
    has_sampling: bool,
    refine: bool,
    layers: Option<f64>,
}

/// Height of the stack of labels at each angular position. Indexing is as for Perl arrays:
/// negative positions count from the end and missing elements have no height.
struct Stack {
    height: Vec<f64>,
    /// Occupied radial positions; only for the "span" method.
    spans: Option<Vec<IntSpan>>,
    work: usize,
}

impl Stack {
    fn new(n: usize, span: bool) -> Stack {
        Stack {
            height: vec![0.0; n],
            spans: span.then(|| vec![IntSpan::new(); n]),
            work: 0,
        }
    }
    fn index(&self, i: i64) -> Option<usize> {
        let n = self.height.len() as i64;
        let i = if i < 0 { i + n } else { i };
        (0..n).contains(&i).then_some(i as usize)
    }
    /// Count work, in units of about 1 ns.
    fn charge(&mut self, n: usize) -> Result<()> {
        self.work = self.work.saturating_add(n);
        if self.work > MAX_WORK {
            return Err(Error::other(
                "text_work",
                "The labels of a text track need too many attempts to be placed. Decrease max_snuggle_distance, resolution or the number of labels.",
            ));
        }
        Ok(())
    }
    /// Restrict `lo..=hi` to valid indices.
    fn clamp(&self, lo: i64, hi: i64) -> std::ops::RangeInclusive<i64> {
        let n = self.height.len() as i64;
        lo.max(-n)..=hi.min(n - 1)
    }
    fn at(&self, i: i64) -> f64 {
        self.index(i).map_or(0.0, |i| self.height[i])
    }
    fn max(&self, lo: i64, hi: i64) -> f64 {
        let n = self.height.len();
        let r = self.clamp(lo, hi);
        let (lo, hi) = (*r.start(), *r.end());
        if lo > hi {
            return 0.0;
        }
        let top = |a: usize, b: usize| {
            self.height
                .get(a..b)
                .unwrap_or_default()
                .iter()
                .fold(f64::NEG_INFINITY, |m, &x| if x > m { x } else { m })
        };
        let from_end = |i: i64| (i + n as i64) as usize;
        if lo >= 0 {
            top(lo as usize, hi as usize + 1)
        } else if hi < 0 {
            top(from_end(lo), from_end(hi) + 1)
        } else {
            top(from_end(lo), n).max(top(0, hi as usize + 1))
        }
    }
    fn raise(&mut self, i: i64, low: f64, high: f64) {
        let Some(i) = self.index(i) else { return };
        match &mut self.spans {
            None => self.height[i] = self.height[i].max(low).max(high),
            Some(s) => {
                s[i] = s[i].union(&IntSpan::from_range(low as i64, high as i64));
                self.height[i] = s[i].max().unwrap_or(0) as f64;
            }
        }
    }
    /// Number of occupied positions in `lo..=hi` at angular position `i`.
    fn overlap(&self, i: i64, lo: i64, hi: i64) -> i64 {
        let (Some(i), Some(s)) = (self.index(i), &self.spans) else {
            return 0;
        };
        s[i].runs()
            .iter()
            .map(|r| (r.1.min(hi) - r.0.max(lo) + 1).max(0))
            .sum()
    }
    /// Put a label on the stack, given the angle and the angular height of its top.
    fn add(&mut self, p: &Placement, l: &Label, ah_outer: f64, padding: f64) -> Result<()> {
        let to_span = |a: f64| round((a - p.angle_offset) * p.resolution);
        let lo = to_span(l.angle_new - ah_outer / 2.0).trunc();
        let hi = to_span(l.angle_new + ah_outer / 2.0).trunc();
        if !(lo <= hi) {
            return Err(Error::other(
                "malformed_span",
                format!(
                    "Bad angular span [{lo}-{hi}] of text label [{}]",
                    l.value.str()
                ),
            ));
        }
        // An over-trimmed span is empty.
        if !(lo - 1.0 - padding < hi + padding) {
            return Ok(());
        }
        let shift = ARRAY_DEG_OFFSET * p.resolution;
        let low = l.radius_shift + l.rpadding;
        let high = l.radius_shift + l.rpadding + l.dimr;
        let n = self.height.len() as f64;
        let first = (lo - padding).trunc().max(-n - shift - 1.0) as i64;
        let last = (hi + padding).trunc().min(n - shift + 1.0) as i64;
        let each = if self.spans.is_some() { 100 } else { 1 };
        self.charge((last - first).max(0) as usize * each)?;
        for a in first..=last {
            self.raise((a as f64 + shift) as i64, low, high);
        }
        Ok(())
    }
}

/// Assign a layer, angle and radial shift to as many labels as fit. `labels` are sorted by angle.
fn place_labels(cx: &Ctx, labels: &mut [Label], p: &Placement) -> Result<()> {
    let size = (2.0 * DEGRANGE * p.resolution).trunc() + 1.0;
    if !(1.0..=MAX_STACK).contains(&size) {
        return Err(Error::other(
            "text_resolution",
            format!(
                "The angular resolution [{}] of a text track is out of range",
                p.resolution
            ),
        ));
    }
    let mut stack = Stack::new(size as usize, p.span);
    let debug_text = debug_or_group(cx, "text");
    let index = |angle: f64| ((angle + ARRAY_DEG_OFFSET - p.angle_offset) * p.resolution) as i64;

    let mut label_not_placed = 0;
    let mut all_label_placed = 0usize;
    let mut all_label_placed_iters: HashMap<usize, u32> = HashMap::new();
    let mut layer = 0i64;
    // Passes alternate between finding the lowest free height and placing the labels that can
    // be put near it.
    let mut seek_min_height = true;
    let mut global_min_height = Some(0.0);
    let mut unplaced: Vec<usize> = (0..labels.len()).collect();

    loop {
        let mut label_placed = 0usize;
        for &li in &unplaced {
            let l = &mut labels[li];
            if std::mem::take(&mut l.skip) {
                continue;
            }
            // determine maximum height of labels in this labels' angular span
            let mut label_min_height: Option<f64> = None;
            let angle_new_mult = RAD2DEG / l.radius;
            // Shifts are tried in order of increasing distance.
            'ashift: for i in 0..=l.nshift {
                let d = i as f64 * l.snuggle_sampling;
                let shifts = [round(-d), round(d)];
                let window = l.dima / l.radius * RAD2DEG * p.resolution;
                stack.charge(50 + 2 * window as usize)?;
                for &pix_shift in &shifts[..if i == 0 { 1 } else { 2 }] {
                    let angle_new = l.angle + angle_new_mult * pix_shift;
                    let a = angle_new + ARRAY_DEG_OFFSET - p.angle_offset;
                    let h = stack.at((a * p.resolution) as i64);
                    let ashift = RAD2DEG * l.dima / (l.radius + h) / 2.0;
                    let label_curr_height = stack.max(
                        ((a - ashift) * p.resolution) as i64,
                        ((a + ashift) * p.resolution) as i64,
                    );
                    // label would stick past r1 - try next pixel shift
                    if l.radius + label_curr_height + l.dimr > p.r1 {
                        continue;
                    }
                    let d = label_curr_height - global_min_height.unwrap_or(0.0);
                    let pass = if seek_min_height {
                        label_min_height.is_none_or(|m| label_curr_height < m)
                    } else {
                        d <= l.tolerance
                    };
                    if debug_text {
                        dbg_group!(
                            cx,
                            "text",
                            "label",
                            "layer",
                            layer,
                            "snuggle",
                            if seek_min_height { "seek" } else { "mtch" },
                            match (pass, seek_min_height) {
                                (false, _) => "-",
                                (true, true) => "+",
                                (true, false) => "*",
                            },
                            &l.value,
                            format!("{pix_shift:.1}"),
                            "d",
                            d,
                            "label_min_height",
                            label_min_height,
                            "global_min_height",
                            global_min_height
                        );
                    }
                    if pass {
                        label_min_height = Some(label_curr_height);
                        if !seek_min_height {
                            // Later shifts are not smaller, so none is better.
                            l.angle_new = angle_new;
                            break 'ashift;
                        }
                        if label_curr_height == 0.0 && !p.span {
                            break 'ashift; // nothing is lower
                        }
                    }
                }
            }

            // store the lowest maxheight seen
            if seek_min_height {
                let d = label_min_height.unwrap_or(0.0) - global_min_height.unwrap_or(0.0);
                if global_min_height.is_none() || d < 0.0 {
                    global_min_height = label_min_height;
                } else if d > 0.0 {
                    l.skip = true;
                }
                continue;
            }
            // this label was not placed on this iteration - go to next label
            let Some(label_min_height) = label_min_height else {
                continue;
            };

            // if we got this far, at least one label was placed,
            // therefore reset the unplaced counter
            label_not_placed = 0;
            // make sure that the label's link does not
            // interfere with previously placed labels
            if p.link_overlap_test {
                let (from, to) = (l.angle.min(l.angle_new), l.angle.max(l.angle_new));
                let ends = [label_min_height, label_min_height + l.rpadding];
                let (lo, hi) = (ends[0].min(ends[1]) as i64, ends[0].max(ends[1]) as i64);
                let step = if p.has_sampling {
                    round(l.snuggle_sampling).abs().max(1.0) as usize
                } else {
                    1
                };
                let range = stack.clamp(index(from), index(to));
                stack.charge((range.end() - range.start()).max(0) as usize / step * 10)?;
                let collides = range
                    .step_by(step)
                    .any(|i| (stack.overlap(i, lo, hi) - 1) as f64 > l.link_tolerance);
                if collides {
                    l.skip = true;
                    continue;
                }
            }

            l.radius_shift = label_min_height;
            l.layer = Some(layer);
            label_placed += 1;
            all_label_placed += 1;

            let padding =
                p.resolution * RAD2DEG * l.padding_for(cx, l.dima)? / (label_min_height + l.radius);
            let ah_outer = RAD2DEG * l.dima / (l.radius + l.radius_shift + l.dimr);
            dbg_group!(
                cx,
                "text",
                "label",
                "positioned",
                &l.value,
                l.radius + l.radius_shift,
                l.radius + l.radius_shift + l.dimr + l.rpadding
            );
            stack.add(p, &labels[li], ah_outer, padding)?;
        }
        if label_placed > 0 {
            unplaced.retain(|&i| labels[i].layer.is_none());
        }
        dbg_group!(
            cx,
            "text",
            "label",
            "iterationsummary",
            "seekmin",
            seek_min_height,
            "global_min_height",
            global_min_height,
            "positioned",
            label_placed,
            "all",
            all_label_placed
        );

        // refine angular position within this layer for adjacent labels
        if p.refine && label_placed > 0 {
            refine(cx, labels, &mut stack, p, layer)?;
        }

        if seek_min_height {
            seek_min_height = false;
        } else {
            seek_min_height = true;
            if label_placed == 0 {
                label_not_placed += 1;
                layer += 1;
                global_min_height = None;
            } else {
                label_not_placed = 0;
            }
            let iters = all_label_placed_iters.entry(all_label_placed).or_default();
            *iters += 1;
            if p.layers.is_some_and(|n| layer as f64 >= n) || *iters > 21 {
                label_placed = 0;
                label_not_placed = 2;
            }
        }
        dbg_group!(
            cx,
            "text",
            "label",
            "loopsummary",
            "seekmin",
            seek_min_height,
            "global_min_height",
            global_min_height,
            "label_positioned",
            label_placed,
            "label_not_positioned",
            label_not_placed,
            "all",
            all_label_placed
        );
        if label_placed == 0 && label_not_placed >= 2 {
            return Ok(());
        }
    }
}

/// `REFINE`: exchange the angles of neighbours that ended up in the wrong order.
fn refine(
    cx: &Ctx,
    labels: &mut [Label],
    stack: &mut Stack,
    p: &Placement,
    layer: i64,
) -> Result<()> {
    let in_layer: Vec<usize> = (0..labels.len())
        .filter(|&i| labels[i].layer == Some(layer))
        .collect();
    let mut k = 1;
    while k < in_layer.len() {
        let (prev, cur) = (in_layer[k - 1], in_layer[k]);
        let (a, b) = (&labels[prev], &labels[cur]);
        if !(b.angle_new < a.angle_new && (b.radius_shift - a.radius_shift).abs() < 15.0) {
            k += 1;
            continue;
        }
        (labels[prev].angle_new, labels[cur].angle_new) = (b.angle_new, a.angle_new);
        dbg_group!(
            cx,
            "text",
            "label",
            "refined",
            &labels[cur].value,
            labels[cur].angle_new,
            &labels[prev].value,
            labels[prev].angle_new
        );
        // The size and padding of the current label are used for both.
        let c = labels[cur].clone();
        for i in [cur, prev] {
            let dp = &labels[i];
            let ah_outer = RAD2DEG * dp.dima / (dp.radius + dp.radius_shift + c.dimr);
            let padding = p.resolution * RAD2DEG * c.padding_for(cx, dp.dima)?
                / (dp.radius + dp.radius_shift);
            stack.add(p, dp, ah_outer, padding)?;
        }
        // Pairs before the previous one were in order already.
        k = (k - 1).max(1);
    }
    Ok(())
}

/// The `if ($track_type =~ /text/)` placement block of `run`. `path` is `@param_path`.
pub(crate) fn place_text(cx: &Ctx, track_data: &[V], path: &[V], r0: f64, r1: f64) -> Result<()> {
    let _ = r0; // replaced by the radius for the datum's ideogram
    let seek = |name: &str| seek_parameter(name, path);

    // at r1, number of pixels per degree is 2 * r1 * pi / 360
    let pixel_sub_sampling = cx.conf.get("text_pixel_subsampling").or(2).num();
    let pixels_in_degree = r1 * TWOPI / 360.0;
    let angular_resolution = seek("resolution")
        .or(pixel_sub_sampling * pixels_in_degree)
        .num();

    dbg_group!(cx, "summary", "placing text track", seek("file"));
    dbg_group!(cx, "summary", "... see progress with -debug_group text");
    dbg_group!(
        cx,
        "summary",
        "... see placement summary with -debug_group textplace"
    );

    let to_p = |v: &V, param: &str, units: &[&str], rp: f64| -> Result<f64> {
        unit_convert(cx, &unit_validate(cx, v, param, units)?, "p", &[("rp", rp)])
    };

    let show_links = seek("show_links").truthy();
    let link_dims = if show_links {
        split_link_dims(&seek("link_dims"))?
    } else {
        Vec::new()
    };
    let link_out = seek("link_orientation").or("in").eq_str("out");
    let label_snuggle = seek("label_snuggle").truthy();
    let max_snuggle_distance = seek("max_snuggle_distance").or("1r");
    let snuggle_sampling = seek("snuggle_sampling").or("1");
    let snuggle_tolerance = seek("snuggle_tolerance");
    let link_overlap_test = show_links && seek("snuggle_link_overlap_test").truthy();
    let link_overlap_tolerance = seek("snuggle_link_overlap_tolerance");
    let default_font = cx.fetch_conf(&["default_font"]).or("default");
    let mut font_files: HashMap<SmolStr, String> = HashMap::new();

    // Data points in the order of `labels`.
    let mut labels: Vec<(V, Label)> = Vec::with_capacity(track_data.len());
    for datum in track_data {
        let mut dpath = Vec::with_capacity(path.len() + 1);
        dpath.push(datum.clone());
        dpath.extend_from_slice(path);
        if !show(&dpath) {
            continue;
        }
        let dseek = |name: &str| seek_parameter(name, &dpath);
        let dp = datum.get("data").at(0);
        let font_key = dseek("label_font").or(&default_font).str();
        if !font_files.contains_key(&font_key) {
            let file = get_font_file_from_key(cx, &font_key, "text track")?;
            font_files.insert(font_key.clone(), file);
        }
        let font_file = &font_files[&font_key];

        let size = unit_validate(
            cx,
            &dseek("label_size"),
            "plots/plot/label_size",
            &["p", "n"],
        )?;
        let size = unit_strip(cx, &size, "")?;
        dp.set("size", &size);
        let value = dp.get("value");
        if value.is_undef() {
            return Err(Error::other(
                "undefined_value",
                format!(
                    "The text at [{}:{}-{}] has no label. Check the data file and rules that change the value.",
                    dp.get("chr").str(),
                    dp.get("start").str(),
                    dp.get("end").str()
                ),
            ));
        }
        let (w0, h0) = get_label_size(cx, font_file, size.num(), &value.str())?;

        // w0 h0 - width and height of label (irrespective of rotation)
        // w  h  - width at base (parallel to circle) of label and height (radial)
        // dimr  - size along radial direction (perpendicular to ideogram)
        // dima  - size along angular direction (parallel to ideogram)
        let tangential = dseek("label_tangential").truthy();
        let (w, h) = if tangential { (h0, w0) } else { (w0, h0) };
        // The box of `-` or `.` can have no height at small sizes.
        let (dimr, dima) = (w.max(1.0), h.max(1.0));
        for (k, x) in [
            ("w0", w0),
            ("h0", h0),
            ("w", w),
            ("h", h),
            ("dimr", dimr),
            ("dima", dima),
        ] {
            dp.set(k, x);
        }
        if tangential {
            dp.set("tangential", 1);
            dp.set("parallel", 1);
            dp.set("radial", 0);
            dp.set("rotated", 0);
        }

        // radial padding is along radial direction - can
        // be absolute (p) or relative (r, to label width)
        let mut rpadding = to_p(&dseek("rpadding"), "plots/plot/rpadding", &["r", "p"], dimr)?;
        for d in &link_dims {
            let d = to_p(d, "plots/plot/link_dims", &["r", "p"], dimr)?;
            rpadding += if link_out { -d } else { d };
        }
        dp.set("rpadding", rpadding);

        // original angular position, radius
        let (start, chr) = (dp.get("start").num(), dp.get("chr").str());
        let angle = getanglepos(cx, (start + dp.get("end").num()) / 2.0, &chr)?;
        let ideogram = get_ideogram_by_idx(cx, get_ideogram_idx(cx, start, &chr))?;
        let radius = unit_parse(
            cx,
            &dseek("r0"),
            ideogram.truthy().then_some(&ideogram),
            None,
            None,
        )?;
        if radius == 0.0 || !radius.is_finite() || !angle.is_finite() {
            return Err(Error::other(
                "text_radius",
                format!("A text track cannot be placed at radius [{radius}]"),
            ));
        }
        dp.set("angle", angle);
        dp.set("radius", radius);
        // angular height at the start (inner) and end (outer) of the label
        dp.set("ah_inner", RAD2DEG * dima / radius);
        dp.set("ah_outer", RAD2DEG * dima / (radius + dimr));

        if is_hidden(&dpath) {
            continue;
        }
        // text snuggling parameters: maximum snuggle distance and sampling
        let units = &["n", "r", "p"];
        let sd_max = to_p(
            &max_snuggle_distance,
            "plots/plot/max_snuggle_distance",
            units,
            dima,
        )?;
        let ss = to_p(
            &snuggle_sampling,
            "plots/plot/snuggle_sampling",
            units,
            dima,
        )?;
        let nshift = if label_snuggle { sd_max / ss } else { 0.0 };
        if !(nshift <= MAX_SHIFTS) || (label_snuggle && ss == 0.0) {
            return Err(Error::other(
                "snuggle_sampling",
                format!(
                    "Cannot sample max_snuggle_distance [{}] with snuggle_sampling [{}]",
                    max_snuggle_distance.str(),
                    snuggle_sampling.str()
                ),
            ));
        }
        let tolerance = if snuggle_tolerance.truthy() {
            to_p(
                &snuggle_tolerance,
                "plots/plot/snuggle_tolerance",
                units,
                dimr,
            )?
        } else {
            0.0
        };
        let link_tolerance = if link_overlap_test && link_overlap_tolerance.truthy() {
            to_p(
                &link_overlap_tolerance,
                "plots/plot/snuggle_link_overlap_tolerance",
                &["r", "p", "n"],
                dimr,
            )?
        } else {
            0.0
        };

        labels.push((
            dp,
            Label {
                value,
                angle,
                radius,
                dima,
                dimr,
                rpadding,
                padding: dseek("padding"),
                snuggle_sampling: ss,
                nshift: (nshift as i64).max(0),
                tolerance,
                link_tolerance,
                ..Default::default()
            },
        ));
    }

    // The method stays selected for the text tracks that follow.
    if seek("snuggle_link_overlap_test|snuggle_refine").truthy() {
        cx.conf.set("text_snuggle_method", "span");
    } else if !cx.conf.get("text_snuggle_method").defined() {
        cx.conf.set("text_snuggle_method", "array");
    }
    let placement = Placement {
        resolution: angular_resolution,
        r1,
        angle_offset: cx.conf.path(&["image", "angle_offset"]).num(),
        span: !cx.conf.get("text_snuggle_method").eq_str("array"),
        link_overlap_test,
        has_sampling: seek("snuggle_sampling").truthy(),
        refine: seek("snuggle_refine").truthy(),
        layers: Some(seek("layers")).filter(V::truthy).map(|l| l.num()),
    };

    labels.sort_by(|a, b| cmp_num(a.1.angle, b.1.angle));
    let (points, mut labels): (Vec<V>, Vec<Label>) = labels.into_iter().unzip();
    place_labels(cx, &mut labels, &placement)?;
    for (dp, l) in points.iter().zip(&labels) {
        if let Some(layer) = l.layer {
            dp.set("layer", layer);
            dp.set("angle_new", l.angle_new);
            dp.set("radius_shift", l.radius_shift);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Labels crowded into 20 degrees, as in the Perl run that gave the expected values.
    fn run(n: i64, p: &Placement, tweak: impl Fn(&mut Label)) -> Result<String> {
        let mut labels: Vec<(i64, Label)> = (0..n)
            .map(|i| {
                let mut l = Label {
                    angle: -90.0 + ((i * i * 7) % 40) as f64 * 0.4 + i as f64 * 0.17,
                    radius: 500.0,
                    dima: (9 + i % 3) as f64,
                    dimr: (20 + (i * 13) % 31) as f64,
                    rpadding: (i % 4) as f64 * 1.5,
                    padding: "0p".into(),
                    snuggle_sampling: 1.0,
                    ..Default::default()
                };
                tweak(&mut l);
                (i, l)
            })
            .collect();
        labels.sort_by(|a, b| cmp_num(a.1.angle, b.1.angle));
        let (ids, mut labels): (Vec<i64>, Vec<Label>) = labels.into_iter().unzip();
        let cx = Ctx::new(Default::default(), false);
        cx.conf.set("units_ok", "bupr");
        cx.conf.set("units_nounit", "n");
        place_labels(&cx, &mut labels, p)?;
        let mut out: Vec<_> = ids.into_iter().zip(&labels).collect();
        out.sort_by_key(|x| x.0);
        let one = |(_, l): &(i64, &Label)| match l.layer {
            Some(n) => format!("{n}:{:.4}:{:.1}", l.angle_new, l.radius_shift),
            None => "-".to_string(),
        };
        Ok(out.iter().map(one).collect::<Vec<_>>().join(" "))
    }
    fn placement(r1: f64) -> Placement {
        Placement {
            resolution: 10.3,
            r1,
            angle_offset: -90.0,
            has_sampling: true,
            ..Default::default()
        }
    }

    #[test]
    fn snuggled_labels_match_perl() {
        let got = run(24, &placement(800.0), |l| {
            l.padding = "2p".into();
            l.nshift = (2.0 * l.dima) as i64;
            l.tolerance = 0.25 * l.dimr;
        });
        assert_eq!(
            got.unwrap(),
            "0:-90.0000:0.0 0:-87.0300:0.0 2:-77.3141:35.5 1:-78.5711:29.0 0:-74.2282:0.0 \
             0:-81.3165:0.0 3:-83.2633:45.5 1:-79.9538:33.5 1:-85.6692:32.0 0:-84.1803:0.0 \
             0:-78.4665:0.0 0:-82.8090:0.0 3:-84.4162:45.5 0:-77.1003:0.0 1:-81.3303:24.5 \
             0:-79.8457:0.0 2:-72.8757:30.0 0:-75.6182:0.0 3:-74.5941:41.0 4:-84.5430:66.5 \
             0:-85.5687:0.0 5:-83.2862:84.5 0:-72.7682:0.0 2:-75.8587:35.5"
        );
    }
    #[test]
    fn padding_matters_only_for_placed_labels() {
        let run = |skip: i64| {
            run(3, &placement(800.0), |l| {
                l.padding = "2".into();
                l.nshift = skip;
            })
        };
        assert_eq!(run(0).unwrap_err().id, "wrong_unit");
        assert_eq!(run(-1).unwrap(), "- - -");
    }
    #[test]
    fn refined_labels_match_perl() {
        let p = Placement {
            span: true,
            refine: true,
            link_overlap_test: true,
            ..placement(620.0)
        };
        let got = run(24, &p, |l| {
            l.padding = "0.1r".into();
            l.snuggle_sampling = 2.0;
            l.nshift = 20;
            l.tolerance = 0.25 * l.dimr;
            l.link_tolerance = 2.0;
        });
        assert_eq!(
            got.unwrap(),
            "0:-90.0000:0.0 0:-87.0300:0.0 0:-74.5639:0.0 - 0:-73.0823:0.0 0:-78.7955:0.0 - \
             3:-80.2975:46.0 0:-82.9190:0.0 0:-84.2949:0.0 0:-77.3206:0.0 2:-85.7884:34.0 \
             0:-81.5514:0.0 0:-76.0690:0.0 1:-82.8200:31.0 1:-81.4500:21.0 0:-71.7298:0.0 \
             1:-78.8267:24.0 2:-75.9692:35.0 3:-84.1992:45.0 0:-85.6833:0.0 0:-80.1923:0.0 \
             4:-74.8308:49.0 3:-77.3484:35.0"
        );
    }
    #[test]
    fn layers_limit_matches_perl() {
        let p = Placement {
            layers: Some(2.0),
            ..placement(900.0)
        };
        assert_eq!(
            run(24, &p, |_| {}).unwrap(),
            "0:-90.0000:0.0 0:-87.0300:0.0 - 1:-80.2900:29.0 - - 0:-84.1800:0.0 - - \
             0:-85.6700:0.0 0:-80.3000:0.0 - - 0:-78.5900:0.0 0:-82.8200:0.0 0:-81.4500:0.0 \
             0:-74.4800:0.0 - 0:-75.7400:0.0 - - - - 0:-76.8900:0.0"
        );
    }
    #[test]
    fn extreme_values_end() {
        for x in [f64::NAN, f64::INFINITY, -1.0, 1e12] {
            let p = Placement {
                resolution: x,
                ..placement(800.0)
            };
            assert!(run(3, &p, |_| {}).is_err());
            let _ = run(3, &placement(x), |_| {});
            for f in [
                |l: &mut Label, x| l.angle = x,
                |l: &mut Label, x| l.radius = x,
                |l: &mut Label, x| l.dima = x,
                |l: &mut Label, x| l.dimr = x,
                |l: &mut Label, x| l.rpadding = x,
                |l: &mut Label, x| l.padding = format!("{x}p").into(),
            ] {
                let _ = run(3, &placement(800.0), |l| f(l, x));
                let span = Placement {
                    span: true,
                    link_overlap_test: true,
                    ..placement(800.0)
                };
                let _ = run(3, &span, |l| f(l, x));
            }
        }
    }
}
