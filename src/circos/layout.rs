//! Circos.pm: ideogram ordering, spacing, scaling and position lookup.
use super::configuration::{make_parameter_list_array, make_parameter_list_hash, parse_var_value};
use super::ctx::Ctx;
use super::debug::{dbg_group, debug_or_group, printwarning};
use super::error::{Error, Result, fatal_error, warning};
use super::expression::eval_expression_noquote;
use super::ideogram::parse_chromosomes;
use super::karyotype::{ColorOverride, color_overrides};
use super::unit::{unit_convert, unit_parse, unit_split, unit_strip, unit_validate};
use super::utils::{
    locate_file, log10, make_list, match_string, parse_as_rx, seek_parameter, show, strip_quotes,
};
use crate::perl::{IntSpan, Rx, V, fmt_num, num::round, sprintf};
use smol_str::SmolStr;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::rc::Rc;
use std::sync::LazyLock;

/// Most `smooth_steps` of all zooms together; the work grows with its square.
const MAX_SMOOTH_STEPS: f64 = 10_000.0;
/// Number of times that the scale of an ideogram is computed
const MAX_RESCALINGS: f64 = 4e6;
const MAX_RELATIVE_SCALE_ITERATIONS: f64 = 1000.0;

static RX_NUMBER: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(r"(?i)[-+]?(?:\d+(?:\.\d*)?|\.\d+)(?:E[-+]?\d+)?").expect("valid pattern")
});

/// Private caches/tables of this module.
#[derive(Default)]
pub(crate) struct State {
    /// Position lookup, built once the ideograms are final.
    layout: RefCell<Option<Rc<Layout>>>,
    /// Spacing by ordered pair of ideogram `idx`, before `relative_scale_spacing` is applied.
    spacing: RefCell<HashMap<(i64, i64), f64>>,
    /// `relative_scale_spacing` multiplier derived from all ideograms.
    multiplier: Cell<Option<f64>>,
}

/// What `getanglepos` and friends need for each data point, without going through hashes of
/// strings.
struct Layout {
    /// Drawn ideograms by chromosome, in display order.
    chrs: HashMap<SmolStr, ChrLayout>,
    by_idx: HashMap<i64, V>,
    /// `display_region`/`accept` of the displayed chromosomes.
    accept: HashMap<SmolStr, Rc<IntSpan>>,
    /// Scaled position for anything that is not on an ideogram.
    end: f64,
    counterclockwise: bool,
    angle_offset: f64,
    debug_angle: bool,
}
#[derive(Default)]
struct ChrLayout {
    ideograms: Vec<V>,
    segments: Vec<Segment>,
}
struct Segment {
    idx: i64,
    set: Rc<IntSpan>,
    reverse: bool,
    /// `getrelpos_scaled_ideogram_start`
    start: f64,
    covers: Vec<(Rc<IntSpan>, f64)>,
}

impl Layout {
    fn segment(&self, pos: f64, chr: &str) -> Option<&Segment> {
        let c = self.chrs.get(chr)?;
        c.segments.iter().find(|s| member(&s.set, pos))
    }
}

/// `$set->member($pos)` for a possibly fractional `pos`: Set::IntSpan stores the run `a..b` as
/// the half open interval `(a-1,b]`.
fn member(set: &IntSpan, pos: f64) -> bool {
    let runs = set.runs();
    let i = runs.partition_point(|r| (r.1 as f64) < pos);
    runs.get(i)
        .is_some_and(|r| r.0 as f64 - 1.0 < pos && pos <= r.1 as f64)
}

/// `Set::IntSpan->new(sprintf("%d-%d",$a,$b))`
fn span_d(a: f64, b: f64) -> Result<IntSpan> {
    // Stay clear of the values that stand for open ends.
    const LIM: f64 = 9e18;
    if a.is_nan() || b.is_nan() || a.trunc() > b.trunc() {
        let msg = format!("malformed range [{}-{}]", fmt_num(a), fmt_num(b));
        return Err(Error::other("bad_span", msg));
    }
    let i = |x: f64| x.clamp(-LIM, LIM) as i64;
    Ok(IntSpan::from_range(i(a), i(b)))
}

/// The set stored under `key`; empty if there is none.
fn span_of(v: &V, key: &str) -> Rc<IntSpan> {
    v.get(key).span().unwrap_or_default()
}
fn smin(set: &IntSpan) -> i64 {
    set.min().unwrap_or(0)
}
fn smax(set: &IntSpan) -> i64 {
    set.max().unwrap_or(0)
}
/// `$KARYOTYPE->{$chr}{chr}`
fn kchr(cx: &Ctx, chr: &str) -> V {
    cx.karyotype.get(chr).get("chr")
}
fn karyotype_by_display_order(cx: &Ctx) -> Vec<SmolStr> {
    let mut chrs: Vec<(f64, SmolStr)> = cx
        .karyotype
        .keys()
        .into_iter()
        .map(|c| (kchr(cx, &c).get("display_order").num(), c))
        .collect();
    chrs.sort_by(|a, b| a.0.total_cmp(&b.0));
    chrs.into_iter().map(|c| c.1).collect()
}
fn conf_either(cx: &Ctx, a: &str, b: &str) -> V {
    cx.conf.get(a).or(cx.conf.get(b))
}
/// `match_string($str, $rx || $key)`
fn matches(s: &V, rx: &Option<Rc<Rx>>, key: &str) -> bool {
    match rx {
        Some(rx) => s.defined() && rx.is_match(&s.str()),
        None => match_string(s, key),
    }
}

/// `run` from `parse_chromosomes` through zooms/scaling/`$GCIRCUM360`/`$DIMS->{image}` and the
/// scale debug report, i.e. everything between karyotype parsing and creation of the image.
pub(crate) fn run_ideograms(cx: &Ctx) -> Result<()> {
    let chrs = parse_chromosomes(cx)?;
    arrange_ideograms(cx, &chrs)
}

fn arrange_ideograms(cx: &Ctx, chrs: &[V]) -> Result<()> {
    cx.geometry.layout.take();
    cx.geometry.spacing.take();
    cx.geometry.multiplier.set(None);
    cx.gsize_noscale.set(0.0);

    refine_display_regions(cx);
    create_ideogram_set(cx, chrs)?;
    cx.ideograms
        .borrow_mut()
        .retain(|i| span_of(i, "set").cardinality() > 1);
    if cx.ideograms.borrow().is_empty() {
        return Err(fatal_error(cx, "ideogram", "no_ideograms_to_draw", &[]));
    }

    register_chromosomes_scale(cx)?;
    register_chromosomes_direction(cx)?;

    // Order of appearance. Each group is the list of tags between breaks "|" in
    // chromosomes_order.
    let chrorder = read_chromosomes_order(cx)?;
    let mut chrorder_groups = make_chrorder_groups(cx, &chrorder)?;
    set_display_index(cx, &mut chrorder_groups);
    // Shift groups whose display_idx values overlap.
    reform_chrorder_groups(cx, &mut chrorder_groups)?;
    let explicit = ["chromosomes_order", "chromosomes_order_file"]
        .iter()
        .any(|k| cx.conf.get(k).truthy());
    recompute_chrorder_groups(cx, &mut chrorder_groups, explicit)?;

    cx.ideograms
        .borrow_mut()
        .sort_by_key(|i| i.get("display_idx").int());
    let ideograms = cx.ideograms.borrow().clone();
    let max_ideograms = cx.conf.get("max_ideograms");
    if ideograms.len() as f64 > max_ideograms.num() {
        return Err(fatal_error(
            cx,
            "ideogram",
            "max_number",
            &[ideograms.len().into(), max_ideograms],
        ));
    }

    // prev/next ideogram, and whether axis breaks may be required at the ends
    for (i, this) in ideograms.iter().enumerate() {
        let chr = this.get("chr").str();
        let next = &ideograms[(i + 1) % ideograms.len()];
        let prev = &ideograms[(i + ideograms.len() - 1) % ideograms.len()];
        this.set("next", next);
        this.set("prev", prev);
        let (set, full) = (span_of(this, "set"), span_of(&kchr(cx, &chr), "set"));
        if !next.get("chr").eq_str(&chr) && smax(&set) < smax(&full) {
            this.set_path(&["break", "end"], 1.0);
        }
        if !prev.get("chr").eq_str(&chr) && smin(&set) > smin(&full) {
            this.set_path(&["break", "start"], 1.0);
        }
    }

    let total: f64 = ideograms
        .iter()
        .map(|i| span_of(i, "set").cardinality() as f64)
        .sum();
    let rb = 10f64.powi(round(log10(total).unwrap_or(0.0)) as i32);
    let units = unit_convert(
        cx,
        &cx.conf.get("chromosomes_units"),
        "b",
        &[("nb", 1.0), ("rb", rb)],
    )?;
    cx.conf.set("chromosomes_units", units);
    dbg_group!(cx, "summary", "applying global and local scaling");

    // ---- non-linear scale
    let zooms = parse_zooms(cx, units)?;
    for ideogram in &ideograms {
        apply_zooms(cx, ideogram, &zooms)?;
    }

    // Total size of all displayed ideograms and cumulative size for each chromosome.
    let mut gsize = 0.0;
    let mut gsize_noscale = 0.0;
    for ideogram in &ideograms {
        ideogram.set_path(&["length", "cumulative", "scale"], gsize);
        ideogram.set_path(&["length", "cumulative", "noscale"], gsize_noscale);
        for cover in ideogram.get("covers").list() {
            let len = (span_of(&cover, "set").cardinality() - 1) as f64;
            gsize += len * cover.get("scale").num();
            gsize_noscale += len;
        }
    }
    cx.gsize_noscale.set(gsize_noscale);
    dbg_group!(
        cx,
        "scale",
        "total displayed chromosome size",
        gsize_noscale
    );
    dbg_group!(
        cx,
        "scale",
        "total displayed and scaled chromosome size",
        gsize
    );

    let set_gcircum = |gsize: f64| -> Result<()> {
        cx.geometry.multiplier.set(None);
        cx.gcircum.set(gsize);
        for (i, id1) in ideograms.iter().enumerate() {
            let id2 = &ideograms[(i + 1) % ideograms.len()];
            let spacing = ideogram_spacing(cx, id1, id2)?;
            dbg_group!(
                cx,
                "spacing",
                "ideogramspacing",
                id1.get("chr"),
                id1.get("tag"),
                id2.get("chr"),
                id2.get("tag"),
                spacing
            );
            cx.gcircum.set(cx.gcircum.get() + spacing);
        }
        Ok(())
    };
    set_gcircum(gsize)?;

    // ---- relative scales
    let rel_scale_on = ideograms
        .iter()
        .filter(|i| i.get("scale_relative").truthy())
        .count();
    let iterations = cx.conf.get("relative_scale_iterations").or(2.0).num();
    if rel_scale_on > 0 && iterations > MAX_RELATIVE_SCALE_ITERATIONS {
        return Err(Error::other(
            "relative_scale_iterations",
            format!("relative_scale_iterations cannot exceed {MAX_RELATIVE_SCALE_ITERATIONS}"),
        ));
    }
    let rounds = iterations * rel_scale_on as f64;
    let scales = || -> Vec<f64> {
        let covers = ideograms.iter().flat_map(|i| i.get("covers").list());
        covers.map(|c| c.get("scale").num()).collect()
    };
    let mut old_scales = Vec::new();
    for round in 0..rounds as usize {
        if round as f64 * ideograms.len() as f64 > MAX_RESCALINGS {
            return Err(Error::other(
                "relative_scale_iterations",
                "The relative scales need too many iterations. Decrease relative_scale_iterations.",
            ));
        }
        for (i, id) in ideograms.iter().enumerate() {
            rescale(cx, i, id, units)?;
        }
        // Only the ratios matter; keep the values sane.
        let all_covers: Vec<V> = ideograms
            .iter()
            .flat_map(|i| i.get("covers").list())
            .collect();
        let sum_scale: f64 = all_covers.iter().map(|c| c.get("scale").num()).sum();
        let sum_scale = if sum_scale == 0.0 { 1.0 } else { sum_scale };
        for c in &all_covers {
            c.set("scale", c.get("scale").num() / sum_scale);
        }

        gsize = 0.0;
        gsize_noscale = 0.0;
        for ideogram in &ideograms {
            ideogram.set_path(&["length", "cumulative", "scale"], gsize);
            ideogram.set_path(&["length", "cumulative", "noscale"], gsize_noscale);
            let mut len = 0.0;
            for cover in ideogram.get("covers").list() {
                let size = span_of(&cover, "set").cardinality() as f64;
                let cover_len = size * cover.get("scale").num();
                len += cover_len;
                gsize += cover_len;
                gsize_noscale += size;
            }
            ideogram.set_path(&["length", "scale"], len);
        }
        cx.gsize_noscale.set(gsize_noscale);
        for ideogram in &ideograms {
            let len = ideogram.path(&["length", "scale"]).num();
            dbg_group!(
                cx,
                "scale",
                "rescaling tally",
                ideogram.get("chr"),
                "displayed_len_new",
                sprintf("%.3f", &[(len / units).into()]),
                "fraction",
                sprintf("%.3f", &[(len / gsize).into()])
            );
        }
        set_gcircum(gsize)?;
        dbg_group!(
            cx,
            "scale",
            "rescaling",
            "gsize",
            sprintf("%.3f", &[(gsize / units).into()]),
            "gsize_noscale",
            sprintf("%.3f", &[(gsize_noscale / units).into()]),
            "gcircum",
            cx.gcircum.get() / units
        );
        let new_scales = scales();
        // The sums have rounding errors that grow with the number of terms.
        let tolerance = (new_scales.len() as f64 * 1e-15).max(1e-12);
        let same = |(a, b): (&f64, &f64)| (a - b).abs() <= tolerance * a.abs();
        if old_scales.len() == new_scales.len() && old_scales.iter().zip(&new_scales).all(same) {
            break;
        }
        old_scales = new_scales;
    }

    let gcircum = cx.gcircum.get();
    if !gcircum.is_finite() || gcircum == 0.0 {
        return Err(Error::other(
            "bad_scale",
            "The scales and spacings of the ideograms do not add up to a usable size.",
        ));
    }
    cx.gcircum360.set(360.0 / gcircum);

    let radius = unit_strip(cx, &cx.conf.path(&["image", "radius"]), "p")?;
    cx.dims.set_path(&["image", "radius"], &radius);
    cx.dims.set_path(&["image", "width"], 2.0 * radius.num());
    cx.dims.set_path(&["image", "height"], 2.0 * radius.num());

    // Fails here rather than in the lookups, some of which cannot report errors.
    layout(cx)?;
    if debug_or_group(cx, "scale") {
        for id in &ideograms {
            let angle = |id: &V, end: fn(&IntSpan) -> i64| {
                getanglepos(cx, end(&span_of(id, "set")) as f64, &id.get("chr").str())
            };
            let next = id.get("next");
            let (a0, a1, a2) = (angle(id, smin)?, angle(id, smax)?, angle(&next, smin)?);
            let fraction = |d: f64| sprintf("%.4f", &[(d.abs() / 360.0).into()]);
            let chr = id.get("chr");
            dbg_group!(cx, "scale", "final id", &chr, fraction(a0 - a1));
            dbg_group!(
                cx,
                "scale",
                "final sp",
                &chr,
                next.get("chr"),
                fraction(a2 - a1)
            );
        }
    }
    Ok(())
}

/// Parse `<zooms>`; `set` and `smooth` are stored in the configuration of each zoom.
fn parse_zooms(cx: &Ctx, units: f64) -> Result<Vec<V>> {
    let conf_zooms = cx.conf.get("zooms");
    let zooms = make_list(&conf_zooms.get("zoom"));
    let mut total_steps = 0.0;
    for zoom in &zooms {
        let path = [zoom.clone(), conf_zooms.clone()];
        if !show(&path) {
            continue;
        }
        unit_validate(cx, &zoom.get("start"), "zoom/start", &["u", "b"])?;
        unit_validate(cx, &zoom.get("end"), "zoom/end", &["u", "b"])?;
        for pos in ["start", "end"] {
            let x = unit_convert(cx, &zoom.get(pos), "b", &[("ub", units)])?;
            zoom.set(pos, x);
        }
        let set = span_d(zoom.get("start").num(), zoom.get("end").num())?;
        let size = set.cardinality() as f64;
        zoom.set("set", set);
        let distance = seek_parameter("smooth_distance", &path);
        let steps = seek_parameter("smooth_steps", &path);
        if !distance.truthy() || !steps.truthy() {
            continue;
        }
        total_steps += steps.num().max(0.0);
        if total_steps > MAX_SMOOTH_STEPS {
            return Err(Error::other(
                "smooth_steps",
                format!("The smooth_steps of all zooms add up to more than {MAX_SMOOTH_STEPS}"),
            ));
        }
        unit_validate(cx, &distance, "smooth_distance", &["r", "u", "b"])?;
        let distance = unit_convert(cx, &distance, "b", &[("ub", units), ("rb", size)])?;
        zoom.set_path(&["smooth", "distance"], distance);
        zoom.set_path(&["smooth", "steps"], steps);
    }
    Ok(zooms)
}

/// Contiguous region with its own scale; `null` for the ideogram itself.
struct Zoom {
    lo: i64,
    hi: i64,
    scale: f64,
    null: bool,
}

/// Divide the ideogram into `covers`, regions of constant scale.
fn apply_zooms(cx: &Ctx, ideogram: &V, zooms: &[V]) -> Result<()> {
    let chr = ideogram.get("chr").str();
    let set = span_of(ideogram, "set");
    let (id_lo, id_hi) = (smin(&set), smax(&set));
    let id_scale = ideogram.get("scale").num();

    let mut ideogram_zooms: Vec<Zoom> = Vec::new();
    let mut smoothers: Vec<Zoom> = Vec::new();
    for zoom in zooms {
        let applies = zoom.get("chr").eq_str(&chr)
            && (zoom.get("use").is_undef() || zoom.get("use").truthy());
        // Hidden zooms have no set.
        let zset = span_of(zoom, "set");
        if !applies || set.intersect(&zset).is_empty() {
            continue;
        }
        let scale = zoom.get("scale").num();
        let (lo, hi) = (smin(&zset), smax(&zset));
        ideogram_zooms.push(Zoom {
            lo,
            hi,
            scale,
            null: false,
        });
        let d = zoom.path(&["smooth", "distance"]).num();
        let n = zoom.path(&["smooth", "steps"]).num();
        if d == 0.0 || n == 0.0 {
            continue;
        }
        let size = d / n;
        for i in 1..=n as i64 {
            let i = i as f64;
            let scale = (scale * (n + 1.0 - i) + id_scale * i) / (n + 1.0);
            for start in [lo as f64 - i * size, hi as f64 + (i - 1.0) * size] {
                let s = span_d(start, start + size)?;
                let (lo, hi) = (smin(&s).max(id_lo), smax(&s).min(id_hi));
                if lo <= hi {
                    smoothers.push(Zoom {
                        lo,
                        hi,
                        scale,
                        null: false,
                    });
                }
            }
        }
    }
    ideogram_zooms.append(&mut smoothers);
    ideogram_zooms.push(Zoom {
        lo: id_lo,
        hi: id_hi,
        scale: id_scale,
        null: true,
    });
    if ideogram_zooms.iter().any(|z| z.scale == 0.0) {
        return Err(Error::other(
            "bad_scale",
            format!("The scale of ideogram or zoom on [{chr}] must be a number other than 0"),
        ));
    }

    let boundaries: BTreeSet<i64> = ideogram_zooms
        .iter()
        .flat_map(|z| [z.lo.saturating_sub(1), z.lo, z.hi, z.hi.saturating_add(1)])
        .collect();
    let boundaries: Vec<i64> = boundaries.into_iter().collect();
    // The first and last boundary are, by construction, outside of any zoom.
    let boundaries = boundaries.get(1..boundaries.len() - 1).unwrap_or_default();

    struct Cover {
        lo: i64,
        hi: i64,
        scale: f64,
        level: f64,
    }
    let mut covers: Vec<Cover> = Vec::new();
    for w in boundaries.windows(2) {
        let (lo, hi) = (w[0].max(id_lo), w[1].min(id_hi));
        if lo > hi {
            continue;
        }
        let mut best: Option<(f64, f64)> = None;
        for z in ideogram_zooms.iter().filter(|z| z.lo <= hi && lo <= z.hi) {
            let inverse = 1.0 / z.scale;
            let level = if z.scale > inverse { z.scale } else { inverse };
            if best.is_none_or(|b| !z.null && level > b.0) {
                best = Some((level, z.scale));
            }
        }
        let Some((level, scale)) = best else { continue };
        // Regions that share an end or overlap are merged if they have the same scale.
        match covers
            .iter_mut()
            .find(|c| c.level == level && c.scale == scale && c.lo <= hi && lo <= c.hi)
        {
            Some(c) => (c.lo, c.hi) = (c.lo.min(lo), c.hi.max(hi)),
            None => covers.push(Cover {
                lo,
                hi,
                scale,
                level,
            }),
        }
    }

    // Neighbouring covers share a base; give it to the first one.
    let mut prev: Option<IntSpan> = None;
    let (mut size_scaled, mut list) = (0.0, Vec::with_capacity(covers.len()));
    for c in covers {
        let mut cset = IntSpan::from_range(c.lo, c.hi);
        if let Some(p) = &prev {
            cset = cset.diff(p);
        }
        if debug_or_group(cx, "zoom") {
            let args = [
                ideogram.get("idx"),
                chr.clone().into(),
                cset.min().into(),
                cset.max().into(),
                c.scale.into(),
                c.level.into(),
            ];
            let fmt = "zoomregion ideogram %d chr %s %9d %9d scale %5.2f absolutescale %5.2f";
            dbg_group!(cx, "zoom", sprintf(fmt, &args));
        }
        size_scaled += (cset.cardinality() - 1) as f64 * c.scale;
        list.push(V::hash_of([
            ("set", cset.clone().into()),
            ("scale", c.scale.into()),
            ("level", c.level.into()),
        ]));
        prev = Some(cset);
    }
    ideogram.set("covers", list);
    ideogram.set_path(&["length", "scale"], size_scaled);
    ideogram.set_path(&["length", "noscale"], set.cardinality());
    Ok(())
}

/// One relative scaling step: magnify ideogram `id` so that it takes up the fraction
/// `scale_relative` of the circle.
///
/// With r the relative scale, k the magnification and x1 the size of the ideogram in a genome
/// of total size G, r = k x1/(k x1 + G - x1) and hence k = r(G-x1) / [x1(1-r)].
fn rescale(cx: &Ctx, i: usize, id: &V, units: f64) -> Result<()> {
    let scale_relative = id.get("scale_relative");
    if scale_relative.is_undef() {
        return Ok(());
    }
    let r = scale_relative.num();
    if r >= 1.0 || r <= 0.0 {
        return Err(fatal_error(
            cx,
            "ideogram",
            "bad_relative_scale",
            &[scale_relative, id.get("chr"), id.get("tag")],
        ));
    }
    let covers = id.get("covers").list();
    let displayed_len: f64 = covers
        .iter()
        .map(|c| span_of(c, "set").cardinality() as f64 * c.get("scale").num())
        .sum();
    // A zero denominator is caught by the check of $GCIRCUM.
    let mult = r * (cx.gcircum.get() - displayed_len) / (displayed_len * (1.0 - r));
    for cover in &covers {
        let scale = cover.get("scale").num() * mult;
        cover.set("scale", scale);
        dbg_group!(
            cx,
            "scale",
            "rescaling",
            i,
            id.get("chr"),
            "displayed_len",
            sprintf("%.3f", &[(displayed_len / units).into()]),
            "gcircum",
            sprintf("%.3f", &[(cx.gcircum.get() / units).into()]),
            "scale_mult",
            sprintf("%.3f", &[mult.into()]),
            "cover_scale",
            sprintf("%.3f", &[scale.into()])
        );
    }
    Ok(())
}

// ---- order of ideograms ------------------------------------------------------------------

/// Tags of `chromosomes_order` between two `|`.
#[derive(Default)]
struct ChrorderGroup {
    /// has the `^` anchor
    start: bool,
    /// has the `$` anchor
    end: bool,
    tags: Vec<TagItem>,
    display_idx_set: IntSpan,
    reform: bool,
}
struct TagItem {
    tag: SmolStr,
    /// `idx` of the ideogram; `None` for the wildcard `-`
    ideogram_idx: Option<i64>,
    display_idx: i64,
}
impl ChrorderGroup {
    fn tag_list(&self) -> String {
        let tags: Vec<&str> = self.tags.iter().map(|t| t.tag.as_str()).collect();
        tags.join(",")
    }
    /// Assign consecutive display indices from `first`.
    fn place(&mut self, first: i64) {
        for (item, display_idx) in self.tags.iter_mut().zip(first..) {
            item.display_idx = display_idx;
        }
    }
}

fn make_chrorder_groups(cx: &Ctx, chrorder: &[SmolStr]) -> Result<Vec<ChrorderGroup>> {
    // Ideograms by the names that select them. The chromosome name stands for all its ideograms
    // except those listed by their own tag.
    let listed: HashSet<&SmolStr> = chrorder.iter().collect();
    let mut by_name: HashMap<SmolStr, Vec<i64>> = HashMap::new();
    for ideogram in cx.ideograms.borrow().iter() {
        let (chr, tag) = (ideogram.get("chr").str(), ideogram.get("tag").str());
        let idx = ideogram.get("idx").int();
        if chr != tag && !listed.contains(&tag) {
            by_name.entry(chr).or_default().push(idx);
        }
        by_name.entry(tag).or_default().push(idx);
    }

    let mut groups: Vec<ChrorderGroup> = Vec::new();
    let mut group = ChrorderGroup::default();
    for tag in chrorder {
        match tag.as_str() {
            "^" => {
                if group.start || groups.iter().any(|g| g.start) {
                    return Err(fatal_error(cx, "ideogram", "multiple_start_anchors", &[]));
                }
                group.start = true;
            }
            "$" => {
                if group.end || groups.iter().any(|g| g.end) {
                    return Err(fatal_error(cx, "ideogram", "multiple_end_anchors", &[]));
                }
                group.end = true;
            }
            "|" => groups.push(std::mem::take(&mut group)),
            "-" => group.tags.push(TagItem {
                tag: tag.clone(),
                ideogram_idx: None,
                display_idx: 0,
            }),
            _ => {
                for &idx in by_name.get(tag).map_or(&[][..], |v| v) {
                    group.tags.push(TagItem {
                        tag: tag.clone(),
                        ideogram_idx: Some(idx),
                        display_idx: 0,
                    });
                }
            }
        }
    }
    groups.push(group);

    if let Some(g) = groups.iter().find(|g| g.start && g.end) {
        return Err(fatal_error(
            cx,
            "ideogram",
            "start_and_end_anchors",
            &[g.tag_list().into()],
        ));
    }
    Ok(groups)
}

/// Initial display index of each item of the groups. Groups with an anchor start or end at the
/// first or last position. In others the first item with an ideogram keeps its default position
/// and the others are placed relative to it.
fn set_display_index(cx: &Ctx, chrorder_groups: &mut [ChrorderGroup]) {
    let num_ideograms = cx.ideograms.borrow().len() as i64;
    for group in chrorder_groups {
        let first = if group.start {
            0
        } else if group.end {
            num_ideograms - group.tags.len() as i64
        } else {
            let anchor = (0i64..)
                .zip(&group.tags)
                .find_map(|(i, t)| Some(t.ideogram_idx? - i));
            anchor.unwrap_or(0).max(0)
        };
        group.place(first);
    }
}

/// Move groups that overlap another one to the first free range of display indices.
fn reform_chrorder_groups(cx: &Ctx, chrorder_groups: &mut [ChrorderGroup]) -> Result<()> {
    let num_ideograms = cx.ideograms.borrow().len() as i64;
    let mut union = IntSpan::new();
    for group in chrorder_groups.iter_mut() {
        if let (Some(a), Some(b)) = (group.tags.first(), group.tags.last()) {
            group.display_idx_set = IntSpan::from_range(a.display_idx, b.display_idx);
        }
        if union.intersect(&group.display_idx_set).is_empty() {
            union = union.union(&group.display_idx_set);
        } else {
            group.reform = true;
        }
    }
    // Placing a group never creates a new overlap, so that one pass is sufficient.
    for group in chrorder_groups.iter_mut().filter(|g| g.reform) {
        let n = group.tags.len() as i64;
        let new = (0..=num_ideograms - n)
            .map(|start| (start, IntSpan::from_range(start, start + n - 1)))
            .find(|(_, set)| set.intersect(&union).is_empty());
        let Some((start, set)) = new else {
            let tags = group.tag_list();
            return Err(fatal_error(cx, "ideogram", "cannot_place", &[tags.into()]));
        };
        dbg_group!(cx, "karyotype", "found new set", set.run_list());
        union = union.union(&set);
        group.place(start);
        group.display_idx_set = set;
        group.reform = false;
    }
    Ok(())
}

/// Resolve wildcards, register `display_idx` of all ideograms and put the parts of reversed
/// chromosomes in reverse order.
///
/// In the default order (`explicit` is false) chromosomes of which all ideograms have their own
/// tag, as in `chromosomes=hs9[a]:40-45;hs1[b]:40-45`, are wildcards, so that such ideograms
/// appear in the order in which they are defined.
fn recompute_chrorder_groups(
    cx: &Ctx,
    chrorder_groups: &mut [ChrorderGroup],
    explicit: bool,
) -> Result<()> {
    let ideograms = cx.ideograms.borrow().clone();
    let by_idx: HashMap<i64, &V> = ideograms.iter().map(|i| (i.get("idx").int(), i)).collect();
    let own_names: HashSet<SmolStr> = ideograms
        .iter()
        .flat_map(|i| {
            let tag = i.get("tag").str();
            let autotag = tag.contains("__").then(|| i.get("chr").str());
            [Some(tag), autotag].into_iter().flatten()
        })
        .collect();
    let mut allocated: HashSet<i64> = HashSet::new();
    let mut used: HashSet<i64> = HashSet::new();

    for item in chrorder_groups.iter_mut().flat_map(|g| &mut g.tags) {
        used.insert(item.display_idx);
        if !explicit && !own_names.contains(&item.tag) {
            item.ideogram_idx = None;
        }
        // An ideogram listed twice keeps its first position.
        if item.ideogram_idx.is_some_and(|idx| !allocated.insert(idx)) {
            item.ideogram_idx = None;
        }
    }
    let mut unallocated = ideograms
        .iter()
        .map(|i| i.get("idx").int())
        .filter(|idx| !allocated.contains(idx));
    for (group_idx, group) in chrorder_groups.iter_mut().enumerate() {
        for (i, item) in group.tags.iter_mut().enumerate() {
            item.ideogram_idx = item.ideogram_idx.or_else(|| unallocated.next());
            match item.ideogram_idx.and_then(|idx| by_idx.get(&idx)) {
                Some(ideogram) => ideogram.set("display_idx", item.display_idx),
                None => printwarning(
                    cx,
                    &[
                        "trimming ideogram order - removing entry".into(),
                        i.into(),
                        "from group".into(),
                        group_idx.into(),
                    ],
                )?,
            }
        }
    }
    let mut free = (0i64..).filter(|i| !used.contains(i));
    for idx in unallocated {
        if let (Some(ideogram), Some(display_idx)) = (by_idx.get(&idx), free.next()) {
            ideogram.set("display_idx", display_idx);
        }
    }

    // Adjacent ideograms from the same chromosome which are reversed and have the same tag as
    // the chromosome name have their order swapped. This is to handle cases like
    //
    // chromosomes_breaks  = -hs1:100-200;-hs1:300-400
    // chromosomes_reverse = hs1
    //
    // so that the segments shown are (--99 + 201--299 + 401--) and not in the opposite order.
    let mut sorted = ideograms.clone();
    sorted.sort_by_key(|i| i.get("display_idx").int());
    let swappable = |i: &V| i.get("reverse").truthy() && i.get("chr").str() == i.get("tag").str();
    for run in sorted
        .chunk_by(|a, b| swappable(a) && swappable(b) && a.get("chr").str() == b.get("chr").str())
    {
        let display_idx: Vec<V> = run.iter().map(|i| i.get("display_idx")).collect();
        for (ideogram, idx) in run.iter().zip(display_idx.into_iter().rev()) {
            ideogram.set("display_idx", idx);
        }
    }
    Ok(())
}

/// `chromosomes_order`, the contents of `chromosomes_order_file` or the order in the karyotype.
fn read_chromosomes_order(cx: &Ctx) -> Result<Vec<SmolStr>> {
    let order = cx.conf.get("chromosomes_order");
    let order_file = cx.conf.get("chromosomes_order_file");
    let chrorder: Vec<SmolStr> = if order.truthy() {
        make_parameter_list_array(cx, &order.str())?
            .iter()
            .map(V::str)
            .collect()
    } else if order_file.truthy() {
        let file = locate_file(cx, &order_file.str(), "chromosome order file")?;
        cx.conf.set("chromosomes_order_file", &file);
        cx.read_text(&file)?
            .lines()
            .filter_map(|l| l.split_whitespace().next().map(SmolStr::new))
            .collect()
    } else {
        let mut order = vec![SmolStr::new_static("^")];
        order.extend(karyotype_by_display_order(cx));
        order
    };

    let ideograms = cx.ideograms.borrow();
    let (mut tags, mut names) = (HashSet::new(), HashSet::new());
    for ideogram in ideograms.iter() {
        let tag = ideogram.get("tag").str();
        tags.insert(if tag.contains("__") {
            ideogram.get("chr").str()
        } else {
            tag.clone()
        });
        names.insert(tag);
    }
    let mut seen_tag = HashSet::new();
    let mut n = 0;
    for tag in &chrorder {
        let tag_found = tags.contains(tag);
        if tag_found {
            if !seen_tag.insert(tag) {
                return Err(fatal_error(cx, "ideogram", "multiple_tag", &[tag.into()]));
            }
        } else if !matches!(tag.as_str(), "|" | "$" | "^" | "-")
            && !names.contains(tag)
            && !cx.karyotype.exists(tag)
        {
            return Err(fatal_error(cx, "ideogram", "orphan_tag", &[tag.into()]));
        }
        if tag_found || tag == "-" {
            n += 1;
        }
    }
    let ni = ideograms.len();
    if n > ni {
        let msg = format!(
            "You have more tags [{n}] in the chromosomes_order field than ideograms [{ni}]. Circos may not be able to correctly order the display"
        );
        printwarning(cx, &[msg.into()])?;
    }
    Ok(chrorder)
}

// ---- spacing between ideograms -----------------------------------------------------------

/// Spacing in bases of a `spacing` or `break` value.
pub(crate) fn ideogram_spacing_helper(cx: &Ctx, value: &V) -> Result<f64> {
    const PARAM: &str = "ideogram/spacing/pairwise";
    unit_validate(cx, value, PARAM, &["u", "r"])?;
    let (x, unit) = unit_split(cx, value, PARAM)?;
    Ok(x.num()
        * if unit == "u" {
            cx.conf.get("chromosomes_units").num()
        } else {
            cx.dims.path(&["ideogram", "spacing", "default"]).num()
        })
}

/// Spacing after `id1`, which is followed by `id2`.
pub(crate) fn ideogram_spacing(cx: &Ctx, id1: &V, id2: &V) -> Result<f64> {
    let key = (id1.get("idx").int(), id2.get("idx").int());
    let known = cx.geometry.spacing.borrow().get(&key).copied();
    let spacing = match known {
        Some(s) => s,
        None => {
            let s = unscaled_spacing(cx, id1, id2)?;
            cx.geometry.spacing.borrow_mut().insert(key, s);
            s
        }
    };
    Ok(spacing * spacing_scale(cx, id1, id2)?)
}

fn unscaled_spacing(cx: &Ctx, id1: &V, id2: &V) -> Result<f64> {
    let leaf = cx.conf.path(&["ideogram", "spacing"]);
    if !cx.dims.path(&["ideogram", "spacing"]).exists("default") {
        let factors = [
            ("ub", cx.conf.get("chromosomes_units").num()),
            ("rb", cx.gsize_noscale.get()),
        ];
        let default = unit_convert(cx, &leaf.get("default"), "b", &factors)?;
        cx.dims
            .set_path(&["ideogram", "spacing", "default"], default);
        dbg_group!(cx, "ideogram", "default spacing", default);
    }
    let (chr1, chr2) = (id1.get("chr").str(), id2.get("chr").str());
    let break_value = || leaf.get("break").or(leaf.get("default"));

    let keys = [
        chr1.clone(),
        chr2.clone(),
        id1.get("tag").str(),
        id2.get("tag").str(),
    ];
    let mut spacing = match pairwise_spacing(&leaf.get("pairwise"), &keys)? {
        Some(value) => ideogram_spacing_helper(cx, &value)?,
        None if chr1 == chr2 => ideogram_spacing_helper(cx, &break_value())?,
        None => cx.dims.path(&["ideogram", "spacing", "default"]).num(),
    };
    for (id, chr, end) in [(id1, &chr1, "end"), (id2, &chr2, "start")] {
        if id.path(&["break", end]).truthy() && chr1 != chr2 {
            let value = break_value();
            spacing += ideogram_spacing_helper(cx, &value)?;
            id.set_path(&["break", end], &value);
            cx.dims.set_path(&["ideogram", "break", chr, end], value);
        }
    }
    Ok(spacing)
}

/// `spacing` of the first `<pairwise>` block that applies to the ideograms with names `keys`.
/// Its name is one or two chromosomes or tags, or regular expressions.
fn pairwise_spacing(pairwise: &V, keys: &[SmolStr; 4]) -> Result<Option<V>> {
    if pairwise.len() == 0 {
        return Ok(None);
    }
    let as_rx = |s: Option<&str>| parse_as_rx(&s.into());
    let names = pairwise.keys();
    let value = |name: &str| Ok(Some(pairwise.get(name).get("spacing")));

    let mut pairs = Vec::new();
    for delim in [" ", ";", ","] {
        let mut rx_pairs = Vec::new();
        for name in &names {
            let fields: Vec<&str> = if delim == " " {
                name.split_whitespace().take(2).collect()
            } else {
                name.split(delim).take(2).collect()
            };
            if let (Some(rx1), Some(rx2)) = (
                as_rx(fields.first().copied())?,
                as_rx(fields.get(1).copied())?,
            ) {
                rx_pairs.push((name, rx1, rx2));
            }
        }
        pairs.push((delim, rx_pairs));
    }
    for ki in keys {
        for kj in keys.iter().filter(|&kj| kj != ki) {
            for (delim, rx_pairs) in &pairs {
                let name = format!("{ki}{delim}{kj}");
                if pairwise.exists(&name) {
                    return value(&name);
                }
                let hit = rx_pairs
                    .iter()
                    .find(|(_, rx1, rx2)| rx1.is_match(ki) && rx2.is_match(kj));
                if let Some((name, ..)) = hit {
                    return value(name);
                }
            }
        }
    }

    let mut singles = Vec::new();
    for name in names.iter().filter(|n| !n.contains(char::is_whitespace)) {
        if let Some(rx) = as_rx(Some(name))? {
            singles.push((name, rx));
        }
    }
    for ki in keys {
        if pairwise.exists(ki) {
            return value(ki);
        }
        if let Some((name, _)) = singles.iter().find(|(_, rx)| rx.is_match(ki)) {
            return value(name);
        }
    }
    Ok(None)
}

/// Multiplier for spacings according to `relative_scale_spacing`.
fn spacing_scale(cx: &Ctx, id1: &V, id2: &V) -> Result<f64> {
    if let Some(m) = cx.geometry.multiplier.get() {
        return Ok(m);
    }
    let scale_type = cx.conf.get("relative_scale_spacing").or("min");
    let kind = scale_type.str();
    let bad = || {
        let args = [scale_type.clone()];
        fatal_error(cx, "ideogram", "bad_spacing_scale", &args)
    };
    if RX_NUMBER.is_match(&kind) {
        let m = scale_type.num();
        if m <= 0.0 {
            return Err(bad());
        }
        return Ok(m);
    }
    let adjacent = kind.contains("adj");
    let mut scales: Vec<f64> = Vec::new();
    {
        let all = cx.ideograms.borrow();
        let pair = [id1.clone(), id2.clone()];
        for id in if adjacent { &pair[..] } else { &all[..] } {
            scales.extend(id.get("covers").list().iter().map(|c| c.get("scale").num()));
        }
    }
    let average = |x: &[f64]| {
        if x.is_empty() {
            0.0
        } else {
            x.iter().sum::<f64>() / x.len() as f64
        }
    };
    let m = if kind.contains("max") {
        scales.iter().copied().reduce(f64::max).unwrap_or(0.0)
    } else if kind.contains("min") {
        scales.iter().copied().reduce(f64::min).unwrap_or(0.0)
    } else if kind.contains("mode") {
        // Values are compared, and averaged if there are several modes, as strings of 15 digits.
        let mut count: BTreeMap<SmolStr, usize> = BTreeMap::new();
        for s in &scales {
            *count.entry(fmt_num(*s)).or_default() += 1;
        }
        let max_count = count.values().copied().max().unwrap_or(0);
        let modes: Vec<f64> = count
            .into_iter()
            .filter(|c| c.1 == max_count)
            .map(|c| V::Str(c.0).num())
            .collect();
        average(&modes)
    } else if kind.contains("average") || kind.contains("avg") {
        average(&scales)
    } else {
        return Err(bad());
    };
    if !adjacent {
        cx.geometry.multiplier.set(Some(m));
    }
    Ok(m)
}

// ---- properties of ideograms -------------------------------------------------------------

/// `chromosomes_scale`: scale multipliers, or fractions of the circle (`0.25r`; `1rn` is divided
/// by the number of matching ideograms). Regular expressions are applied first.
fn register_chromosomes_scale(cx: &Ctx) -> Result<()> {
    let scale_str = conf_either(cx, "chromosomes_scale", "chromosome_scale");
    if !scale_str.truthy() {
        return Ok(());
    }
    let scale_table = make_parameter_list_hash(cx, &scale_str.str())?;
    let ideograms = cx.ideograms.borrow().clone();
    for is_rx in [true, false] {
        for chr_tag in scale_table.keys() {
            let rx = parse_as_rx(&V::from(&chr_tag))?;
            if is_rx != rx.is_some() {
                continue;
            }
            let chr_scale = scale_table.get(&chr_tag);
            let text = chr_scale.str();
            let matching: Vec<&V> = ideograms
                .iter()
                .filter(|i| matches(&i.get("tag"), &rx, &chr_tag))
                .collect();
            for ideogram in &matching {
                let prefix = |suffix| text.strip_suffix(suffix).filter(|p: &&str| !p.is_empty());
                let (key, scale) = if let Some(r) = prefix("rn") {
                    let share = V::from(r).num() / matching.len() as f64;
                    ("scale_relative", V::Num(share))
                } else if let Some(r) = prefix("r") {
                    ("scale_relative", V::from(r))
                } else {
                    ("scale", chr_scale.clone())
                };
                ideogram.set(key, &scale);
                dbg_group!(
                    cx,
                    "scale",
                    &chr_tag,
                    "rx",
                    is_rx,
                    "tag",
                    ideogram.get("tag"),
                    "scale",
                    scale
                );
            }
        }
    }
    Ok(())
}

/// `chromosomes_reverse`: tags of reversed ideograms; `-tag` restores the normal orientation.
/// Regular expressions are applied first.
fn register_chromosomes_direction(cx: &Ctx) -> Result<()> {
    let direction_str = conf_either(cx, "chromosomes_reverse", "chromosome_reverse");
    if !direction_str.truthy() {
        return Ok(());
    }
    let direction_table = make_parameter_list_hash(cx, &direction_str.str())?;
    let mut entries = Vec::new();
    for key in direction_table.keys() {
        entries.push((parse_as_rx(&V::from(&key))?, key));
    }
    // Among equals `-tag` is applied last, regardless of its place in the list.
    entries.sort_by_key(|(rx, key)| (rx.is_none(), key.starts_with('-')));
    for (rx, key) in &entries {
        let (tag, reverse) = match key.strip_prefix('-') {
            Some(tag) => (tag, false),
            None => (key.as_str(), true),
        };
        for ideogram in cx.ideograms.borrow().iter() {
            if matches(&ideogram.get("tag"), rx, tag) {
                ideogram.set("reverse", reverse as u8);
                let what = if reverse {
                    "reverse orientation"
                } else {
                    "normal orientation"
                };
                dbg_group!(cx, "ideogram", key, what, ideogram.get("tag"));
            }
        }
    }
    Ok(())
}

pub(crate) fn register_chromosomes_radius(cx: &Ctx, _chromosomes_radius: &V) -> Result<()> {
    let conf = cx.conf.get("ideogram");
    let dims = &cx.dims;
    let image_radius = dims.path(&["image", "radius"]).num();
    // A value in pixels may be an expression, like dims(image,radius)-35p.
    let to_pixels = |value: &V, param: &str, rp: f64| -> Result<V> {
        let value = unit_validate(cx, value, param, &["r", "p"])?;
        let (x, unit) = unit_split(cx, &value, param)?;
        Ok(if unit == "p" {
            x
        } else {
            unit_convert(cx, &value, "p", &[("rp", rp)])?.into()
        })
    };
    let parse_label_radius = |ideogram: Option<&V>| -> Result<V> {
        let value = conf.get("label_radius");
        Ok(if value.defined() {
            unit_parse(cx, &value, ideogram, None, None)?.into()
        } else {
            V::Undef
        })
    };

    // Default position, for ideograms not mentioned in chromosomes_radius.
    let radius = to_pixels(&conf.get("radius"), "ideogram/radius", image_radius)?;
    let radius = unit_parse(cx, &radius, None, None, None)?;
    let thickness = to_pixels(&conf.get("thickness"), "ideogram/thickness", image_radius)?.num();
    for (key, value) in [
        ("radius", radius),
        ("thickness", thickness),
        ("radius_inner", radius - thickness),
        ("radius_middle", radius - thickness / 2.0),
        ("radius_outer", radius),
    ] {
        dims.set_path(&["ideogram", "default", key], value);
    }
    dims.set_path(
        &["ideogram", "default", "label", "radius"],
        parse_label_radius(None)?,
    );
    dims.set_path(&["ideogram", "thickness"], thickness);

    let ideograms = cx.ideograms.borrow().clone();
    let radius_conf_str = conf_either(cx, "chromosomes_radius", "chromosome_radius");
    if radius_conf_str.truthy() {
        let radius_list = make_parameter_list_array(cx, &radius_conf_str.str())?;
        for is_rx in [true, false] {
            for radius_pair in &radius_list {
                let (key, value) = parse_var_value(cx, &radius_pair.str())?;
                let r = to_pixels(&value.into(), "ideogram/radius", radius)?.num();
                let rx = parse_as_rx(&V::from(&key))?;
                if is_rx != rx.is_some() {
                    continue;
                }
                for ideogram in &ideograms {
                    let tag = ideogram.get("tag");
                    if matches(&tag, &rx, &key) || matches(&ideogram.get("chr"), &rx, &key) {
                        dims.set_path(&["ideogram", &tag.str(), "radius"], r);
                        ideogram.set("radius", r);
                        ideogram.set("radius_outer", r);
                        ideogram.set("radius_middle", r - thickness / 2.0);
                        ideogram.set("radius_inner", r - thickness);
                    }
                }
            }
        }
    }

    for ideogram in &ideograms {
        let tag = ideogram.get("tag").str();
        for key in [
            "radius",
            "radius_outer",
            "radius_inner",
            "radius_middle",
            "thickness",
        ] {
            let default = dims.path(&["ideogram", "default", key]);
            let value = ideogram.get(key).or(default);
            ideogram.set(key, &value);
            let current = dims.path(&["ideogram", &tag, key]);
            dims.set_path(&["ideogram", &tag, key], current.or(value));
        }
        let mut label_radius = dims.path(&["ideogram", &tag, "label", "radius"]);
        if !label_radius.truthy() {
            label_radius = parse_label_radius(Some(ideogram))?;
            dims.set_path(&["ideogram", &tag, "label", "radius"], &label_radius);
        }
        ideogram.set("label_radius", label_radius);
    }
    Ok(())
}

pub(crate) fn get_ideogram_radius(cx: &Ctx, ideogram: &V) -> Result<f64> {
    let dims = cx.dims.get("ideogram");
    let own = dims.get(&ideogram.get("tag").str());
    let own = own.dor(dims.get("default"));
    unit_parse(cx, &own.get("radius"), Some(ideogram), None, None)
}

/// Append an ideogram for region `set` of chromosome `chrname` to `@IDEOGRAMS`.
fn push_ideogram(
    cx: &Ctx,
    chrname: &SmolStr,
    tag: &SmolStr,
    set: IntSpan,
    tag_count: &mut HashMap<SmolStr, usize>,
    colors: &[ColorOverride],
) -> Result<()> {
    let count = tag_count.entry(chrname.clone()).or_default();
    // Chromosomes without an explicit tag are given a unique one if autotag=yes.
    let idtag = if tag == chrname && cx.conf.get("autotag").truthy() {
        SmolStr::from(format!("{chrname}__{count}"))
    } else {
        tag.clone()
    };
    *count += 1;
    let chr = kchr(cx, chrname);
    let label = chr.get("label");
    let chr_with_tag = if idtag == *chrname {
        label.clone()
    } else {
        format!("{}{idtag}", label.str()).into()
    };
    let ideogram = V::hash_of([
        ("chr", chrname.into()),
        ("chrlength", chr.get("size")),
        ("label", label),
        ("chr_with_tag", chr_with_tag),
        ("param", chr.get("options")),
        ("scale", 1.0.into()),
        ("reverse", 0.0.into()),
        ("tag", (&idtag).into()),
        ("idx", cx.ideograms.borrow().len().into()),
        ("start", set.min().into()),
        ("end", set.max().into()),
        ("size", set.cardinality().into()),
        ("set", set.into()),
    ]);

    for (key, rx, value) in colors {
        if !matches(&V::from(&idtag), rx, key) {
            continue;
        }
        let color_name = if value.contains(['(', ')']) {
            let datum = V::hash_of([("data", vec![ideogram.clone()].into())]);
            eval_expression_noquote(cx, &datum, &value.into())?.str()
        } else {
            value.into()
        };
        ideogram.set("color", strip_quotes(&color_name.to_lowercase()));
    }
    cx.ideograms.borrow_mut().push(ideogram);
    // The expression above may have looked up ideograms.
    cx.geometry.layout.take();
    Ok(())
}

/// Fill `@IDEOGRAMS`: one for each contiguous part of each displayed region.
fn create_ideogram_set(cx: &Ctx, chrs: &[V]) -> Result<()> {
    cx.ideograms.borrow_mut().clear();
    let mut tag_count = HashMap::new();
    let colors = color_overrides(cx)?;
    let mut seen = HashSet::new();
    for chr in chrs.iter().filter(|c| c.get("accept").truthy()) {
        let chrname = chr.get("chr").str();
        let accept = span_of(&kchr(cx, &chrname).get("display_region"), "accept");
        let region = span_of(chr, "set").intersect(&accept);
        if region.is_empty() {
            continue;
        }
        kchr(cx, &chrname).set("ideogram", 1.0);
        let tag = chr.get("tag").str();
        if tag == "default" {
            let args = ["default".into()];
            return Err(fatal_error(cx, "ideogram", "reserved_tag", &args));
        }
        for &(lo, hi) in region.runs() {
            let set = IntSpan::from_range(lo, hi);
            push_ideogram(cx, &chrname, &tag, set, &mut tag_count, &colors)?;
        }
        seen.insert(chrname);
    }

    // Chromosomes that are displayed only because part of them is hidden, such as hs2 in
    // chromosomes=hs1;-hs2:10-20 with chromosomes_display_default=no.
    for chrname in cx.karyotype.keys() {
        let chr = kchr(cx, &chrname);
        let accept = span_of(&chr.get("display_region"), "accept");
        if seen.contains(&chrname) || accept.is_empty() {
            continue;
        }
        chr.set("ideogram", 1.0);
        if chrname == "default" {
            let args = ["default".into()];
            return Err(fatal_error(cx, "ideogram", "reserved_chr", &args));
        }
        for &(lo, hi) in accept.runs() {
            let set = IntSpan::from_range(lo, hi);
            push_ideogram(cx, &chrname, &chrname, set, &mut tag_count, &colors)?;
        }
    }
    Ok(())
}

/// Confine the regions found by `parse_chromosomes` to the extent of the chromosomes and remove
/// the rejected ones from those accepted. Sets `display_region` and `display` of all
/// chromosomes.
fn refine_display_regions(cx: &Ctx) {
    for name in karyotype_by_display_order(cx) {
        let chr = kchr(cx, &name);
        let full = span_of(&chr, "set");
        if !chr.get("display_region").is_hash() {
            chr.set("display_region", V::hash());
        }
        let region = chr.get("display_region");
        // An empty set is false, i.e. like one that is not given.
        let reject = span_of(&region, "reject").intersect(&full);
        let given = span_of(&region, "accept");
        let accept = if !given.is_empty() {
            given.intersect(&full).diff(&reject)
        } else if !span_of(&region, "reject").is_empty()
            || cx.conf.get("chromosomes_display_default").truthy()
        {
            full.diff(&reject)
        } else {
            IntSpan::new()
        };
        let display = !accept.is_empty();
        dbg_group!(
            cx,
            "karyotype",
            "chromosome ranges",
            &name,
            "display",
            display as u8,
            "region_display",
            accept.run_list(),
            "region_explicit_reject",
            reject.run_list()
        );
        region.set("accept", accept);
        region.set("reject", reject);
        chr.set("display", display as u8);
    }
}

// ---- positions ---------------------------------------------------------------------------

/// The lookup tables, built on first use.
fn layout(cx: &Ctx) -> Result<Rc<Layout>> {
    if let Some(l) = &*cx.geometry.layout.borrow() {
        return Ok(l.clone());
    }
    let ideograms = cx.ideograms.borrow().clone();
    let mut chrs: HashMap<SmolStr, ChrLayout> = HashMap::new();
    let mut pos = 0.0;
    let mut spacing = 0.0;
    for (i, ideogram) in ideograms.iter().enumerate() {
        let length = ideogram.path(&["length", "scale"]).num();
        let reverse = ideogram.get("reverse").truthy();
        let chr = chrs.entry(ideogram.get("chr").str()).or_default();
        chr.ideograms.push(ideogram.clone());
        chr.segments.push(Segment {
            idx: ideogram.get("idx").int(),
            set: span_of(ideogram, "set"),
            reverse,
            start: if reverse { pos + length } else { pos },
            covers: ideogram
                .get("covers")
                .list()
                .iter()
                .map(|c| (span_of(c, "set"), c.get("scale").num()))
                .collect(),
        });
        pos += length;
        let next = ideogram.get("next");
        if next.truthy() {
            // Upstream looks up the spacing by unordered pair. This matters for the last of two
            // ideograms, and there only for `end`.
            if i != 1 || ideograms.len() != 2 {
                spacing = ideogram_spacing(cx, ideogram, &next)?;
            }
            pos += spacing;
        }
    }
    let accept = cx
        .karyotype
        .keys()
        .into_iter()
        .filter_map(|name| {
            let chr = kchr(cx, &name);
            let accept = span_of(&chr.get("display_region"), "accept");
            chr.get("display").truthy().then_some((name, accept))
        })
        .collect();
    let l = Rc::new(Layout {
        chrs,
        by_idx: ideograms
            .into_iter()
            .map(|i| (i.get("idx").int(), i))
            .collect(),
        accept,
        end: pos,
        counterclockwise: is_counterclockwise(cx),
        angle_offset: cx.conf.path(&["image", "angle_offset"]).num(),
        debug_angle: debug_or_group(cx, "angle"),
    });
    *cx.geometry.layout.borrow_mut() = Some(l.clone());
    Ok(l)
}

/// Angle in degrees of a sequence position. Zero is at 3 o'clock and angles increase clockwise.
pub(crate) fn getanglepos(cx: &Ctx, pos: f64, chr: &str) -> Result<f64> {
    let l = layout(cx)?;
    let relpos = relpos_scaled(cx, &l, pos, chr)?;
    let mut angle = if l.counterclockwise {
        360.0 * (1.0 - relpos / cx.gcircum.get())
    } else {
        cx.gcircum360.get() * relpos
    };
    angle += l.angle_offset;
    if !(-360.0..=360.0).contains(&angle) {
        angle = angle.rem_euclid(360.0);
    }
    if l.debug_angle {
        dbg_group!(cx, "angle", chr, pos, angle);
    }
    Ok(angle)
}

/// `idx` of the ideogram containing `pos`, if displayed.
pub(crate) fn get_ideogram_idx(cx: &Ctx, pos: f64, chr: &str) -> Option<i64> {
    Some(layout(cx).ok()?.segment(pos, chr)?.idx)
}

pub(crate) fn get_ideogram_by_idx(cx: &Ctx, idx: Option<i64>) -> Result<V> {
    let Some(idx) = idx else {
        return Ok(V::Undef);
    };
    let l = layout(cx)?;
    l.by_idx
        .get(&idx)
        .cloned()
        .ok_or_else(|| fatal_error(cx, "ideogram", "no_such_idx", &[idx.into()]))
}

pub(crate) fn get_ideograms_by_name(cx: &Ctx, name: &str) -> Vec<V> {
    layout(cx)
        .ok()
        .and_then(|l| l.chrs.get(name).map(|c| c.ideograms.clone()))
        .unwrap_or_default()
}

/// Scaled distance of a sequence position from the start of the first ideogram.
pub(crate) fn getrelpos_scaled(cx: &Ctx, pos: f64, chr: &str) -> Result<f64> {
    relpos_scaled(cx, &*layout(cx)?, pos, chr)
}

fn relpos_scaled(cx: &Ctx, l: &Layout, pos: f64, chr: &str) -> Result<f64> {
    let Some(segment) = l.segment(pos, chr) else {
        return Ok(l.end);
    };
    let direction = if segment.reverse { -1.0 } else { 1.0 };
    let mut relpos = segment.start;
    for (set, scale) in &segment.covers {
        if member(set, pos) {
            return Ok(relpos + direction * (pos - smin(set) as f64) * scale);
        }
        relpos += direction * set.cardinality() as f64 * scale;
    }
    Err(fatal_error(
        cx,
        "ideogram",
        "bad_scaled_position",
        &[chr.into(), pos.into()],
    ))
}

pub(crate) fn is_counterclockwise(cx: &Ctx) -> bool {
    cx.conf
        .path(&["image", "angle_orientation"])
        .eq_str("counterclockwise")
}

/// `check_data_range($set,$type,$chr)`: `None` if the datum is to be skipped.
pub(crate) fn check_data_range(
    cx: &Ctx,
    set: &IntSpan,
    track_type: &str,
    chr: &str,
) -> Result<Option<IntSpan>> {
    let l = layout(cx)?;
    let Some(accept) = l.accept.get(chr) else {
        return Ok(None);
    };
    let int = accept.intersect(set);
    let overlap = int.cardinality();
    if overlap == set.cardinality() {
        // data completely within ideogram
        return Ok(Some(int));
    }
    let action = cx.conf.get("data_out_of_range").str();
    let trim = action.contains("trim") || action.contains("clip");
    let args = |outcome: &str| -> [V; 5] {
        [
            track_type.into(),
            set.run_list().into(),
            chr.into(),
            accept.run_list().into(),
            outcome.into(),
        ]
    };
    if action.contains("warn") {
        let outcome = if trim && overlap != 0 {
            "trimmed"
        } else {
            "hidden"
        };
        warning(cx, "data_range_exceeded", &args(outcome));
    } else if action.contains("fatal") {
        return Err(fatal_error(
            cx,
            "data",
            "data_range_exceeded",
            &args("")[..4],
        ));
    }
    Ok((trim && overlap != 0).then_some(int))
}

pub(crate) fn get_set_middle(set: &IntSpan) -> f64 {
    (smin(set) as f64 + smax(set) as f64) / 2.0
}

#[cfg(test)]
#[allow(clippy::excessive_precision)] // as printed by Perl
mod tests {
    use super::*;

    /// Chromosomes c1..c8 of size 1000 i + 37 and the settings of etc/housekeeping.conf.
    /// `reject` are the rejected regions; expected values are from Circos 0.69-10.
    fn arrange(conf: &[(&str, &str)], reject: &[(&str, &str)]) -> Result<Ctx> {
        let cx = Ctx::new(Default::default(), false);
        for (k, v) in [
            ("units_ok", "bupr"),
            ("units_nounit", "n"),
            ("list_record_delim", r"\s*[;,]\s*"),
            ("list_field_delim", r"\s*[:=]\s*"),
            ("chromosomes_units", "100"),
            ("chromosomes_display_default", "1"),
            ("max_ideograms", "200"),
            ("relative_scale_iterations", "10"),
            ("relative_scale_spacing", "mode"),
            ("data_out_of_range", "trim"),
            ("ideogram.spacing.default", "20u"),
            ("ideogram.spacing.break", "5u"),
            ("ideogram.radius", "0.9r"),
            ("ideogram.thickness", "20p"),
            ("image.radius", "1500p"),
            ("image.angle_offset", "-90"),
        ]
        .iter()
        .chain(conf)
        {
            cx.conf.set_path(&k.split('.').collect::<Vec<_>>(), *v);
        }
        if cx.conf.path(&["zooms", "zoom"]).is_hash() {
            let zooms = cx.conf.path(&["zooms", "zoom"]);
            let list: Vec<V> = zooms.keys().iter().map(|k| zooms.get(k)).collect();
            cx.conf.set_path(&["zooms", "zoom"], list);
        }
        let mut chrs = Vec::new();
        for i in 1..=8 {
            let name = format!("c{i}");
            let set = IntSpan::from_range(0, 1000 * i + 37);
            let chr = V::hash_of([
                ("chr", (&name).into()),
                ("label", format!("L{i}").into()),
                ("size", set.cardinality().into()),
                ("display_order", i.into()),
                ("set", set.clone().into()),
            ]);
            for (_, r) in reject.iter().filter(|r| r.0 == name) {
                let r = IntSpan::from_runlist(r).unwrap();
                chr.set_path(&["display_region", "reject"], r);
            }
            cx.karyotype.set_path(&[&name, "chr"], chr);
            chrs.push(V::hash_of([
                ("chr", (&name).into()),
                ("tag", (&name).into()),
                ("accept", 1.0.into()),
                ("set", set.into()),
            ]));
        }
        arrange_ideograms(&cx, &chrs)?;
        Ok(cx)
    }
    fn order(cx: &Ctx) -> String {
        let ideograms = cx.ideograms.borrow();
        let names: Vec<_> = ideograms.iter().map(|i| i.get("chr").str()).collect();
        names.join(" ")
    }
    fn close(a: f64, b: f64) {
        assert!((a - b).abs() <= 1e-9 * b.abs(), "{a} {b}");
    }

    #[test]
    fn zooms_breaks_and_relative_scale() {
        let conf = [
            ("zooms.smooth_distance", "2u"),
            ("zooms.smooth_steps", "5"),
            ("zooms.zoom.1.chr", "c4"),
            ("zooms.zoom.1.start", "10u"),
            ("zooms.zoom.1.end", "15u"),
            ("zooms.zoom.1.scale", "5"),
            ("zooms.zoom.2.chr", "c4"),
            ("zooms.zoom.2.start", "13u"),
            ("zooms.zoom.2.end", "25u"),
            ("zooms.zoom.2.scale", "0.2"),
            ("zooms.zoom.2.smooth_distance", "0.5r"),
            ("zooms.zoom.2.smooth_steps", "7"),
            ("zooms.zoom.3.chr", "c8"),
            ("zooms.zoom.3.start", "0u"),
            ("zooms.zoom.3.end", "5u"),
            ("zooms.zoom.3.scale", "10"),
            ("chromosomes_reverse", "c4"),
            ("chromosomes_scale", "c8=0.4r,c4=2"),
        ];
        let cx = arrange(&conf, &[("c4", "1201-1398")]).unwrap();
        close(cx.gcircum.get(), 585.25441581226346);
        assert_eq!(cx.gsize_noscale.get(), 36106.0);
        for (chr, pos, idx, angle) in [
            ("c4", 1399.0, 4, -19.034029385814108),
            ("c4", 2718.0, 4, -22.820599066314841),
            ("c4", 1399.5, 4, -19.045213724426176),
            ("c4", 147.0, 3, -3.3267442390300204),
            ("c8", 988.0, 8, 185.60663136956327),
        ] {
            assert_eq!(get_ideogram_idx(&cx, pos, chr), Some(idx));
            close(getanglepos(&cx, pos, chr).unwrap(), angle);
        }
        // not on an ideogram
        assert_eq!(get_ideogram_idx(&cx, 1300.0, "c4"), None);
        assert!(get_ideogram_by_idx(&cx, None).unwrap().is_undef());
        assert_eq!(get_ideograms_by_name(&cx, "c4").len(), 2);
        let c4 = get_ideogram_by_idx(&cx, Some(3)).unwrap();
        let covers: Vec<String> = c4
            .get("covers")
            .list()
            .iter()
            .map(|c| span_of(c, "set").run_list())
            .collect();
        assert_eq!(
            covers.join(" "),
            "0-799 800-839 840-879 880-919 920-959 960-999 1000-1200"
        );
        assert_eq!(c4.path(&["break", "end"]).str(), "5u");
    }

    #[test]
    fn pairwise_spacing_and_radius() {
        let conf = [
            ("ideogram.spacing.pairwise.c1 c2.spacing", "50u"),
            ("ideogram.spacing.pairwise.c3,c4.spacing", "3r"),
            ("ideogram.spacing.pairwise./c[56]/ /c[67]/.spacing", "0.5r"),
            ("ideogram.spacing.pairwise.c8.spacing", "7u"),
            ("chromosomes_radius", "/c[12]/=0.8r;c2=0.5r;c3:900p"),
        ];
        let cx = arrange(&conf, &[]).unwrap();
        close(cx.gcircum.get(), 54696.0);

        register_chromosomes_radius(&cx, &V::Undef).unwrap();
        let radius: Vec<f64> = cx.ideograms.borrow()[..4]
            .iter()
            .map(|i| get_ideogram_radius(&cx, i).unwrap())
            .collect();
        assert_eq!(radius, [1080.0, 675.0, 900.0, 1350.0]);
    }

    #[test]
    fn chromosomes_order() {
        for (tags, expected) in [
            ("c3,c1", "c2 c4 c3 c1 c5 c6 c7 c8"),
            ("c3,-,-,c1,$", "c5 c6 c7 c8 c3 c2 c4 c1"),
            ("c5,c1,|,c2,-,c8", "c4 c2 c3 c8 c5 c1 c6 c7"),
            ("^,c5,c6,|,c1,-,|,c2,|,c8,c7,$", "c5 c6 c1 c3 c2 c4 c8 c7"),
            ("c5,|", "c1 c2 c3 c4 c5 c6 c7 c8"),
            // Upstream does not try the last position and fails.
            ("^,c8,c7,c6,c5,c4,c3,c2,|,c1", "c8 c7 c6 c5 c4 c3 c2 c1"),
        ] {
            let cx = arrange(&[("chromosomes_order", tags)], &[]).unwrap();
            assert_eq!(order(&cx), expected, "{tags}");
        }
        for (tags, id) in [
            ("c2,c2", "multiple_tag"),
            ("zz", "orphan_tag"),
            ("^,c1,$", "start_and_end_anchors"),
            ("^,c1,|,^", "multiple_start_anchors"),
        ] {
            let e = arrange(&[("chromosomes_order", tags)], &[]).err().unwrap();
            assert_eq!(e.id, id, "{tags}");
        }
    }

    #[test]
    fn parts_of_reversed_chromosomes_are_swapped() {
        let conf = [("chromosomes_reverse", "c3,c4")];
        let cx = arrange(&conf, &[("c3", "501-900,1400-1898"), ("c4", "1001-1998")]).unwrap();
        // Upstream mirrors c3 and c4 together, which also exchanges the chromosomes.
        assert_eq!(order(&cx), "c1 c2 c3 c3 c3 c4 c4 c5 c6 c7 c8");
        let starts: Vec<i64> = cx.ideograms.borrow()[2..7]
            .iter()
            .map(|i| i.get("start").int())
            .collect();
        assert_eq!(starts, [1899, 901, 0, 1999, 0]);

        let conf = [("chromosomes_reverse", "/c/,-c2")];
        let cx = arrange(&conf, &[]).unwrap();
        assert!(!cx.ideograms.borrow()[1].get("reverse").truthy());
        assert!(cx.ideograms.borrow()[2].get("reverse").truthy());
    }

    #[test]
    fn out_of_range_data() {
        let cx = arrange(&[], &[]).unwrap();
        let check = |a, b, chr| {
            check_data_range(&cx, &IntSpan::from_range(a, b), "link", chr)
                .unwrap()
                .map(|s| s.run_list())
        };
        assert_eq!(check(5, 9, "c1").unwrap(), "5-9");
        assert_eq!(check(1000, 2000, "c1").unwrap(), "1000-1037");
        assert_eq!(check(2000, 2001, "c1"), None);
        assert_eq!(check(5, 9, "c9"), None);
    }

    #[test]
    fn unusable_scales_are_errors() {
        for conf in [
            [("chromosomes_scale", "c1=0"), ("x", "")],
            [("chromosomes_scale", "c1=1.5r"), ("x", "")],
            [
                ("chromosomes_scale", "c1=0.1r"),
                ("relative_scale_iterations", "1e12"),
            ],
            [
                ("zooms.smooth_steps", "1e12"),
                ("relative_scale_spacing", "foo"),
            ],
        ] {
            assert!(arrange(&conf, &[]).is_err());
        }
    }
}
