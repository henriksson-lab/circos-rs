//! Circos.pm run: the plot tracks section.
// Negated comparisons are deliberate: they are also true for NaN.
#![allow(clippy::neg_cmp_op_on_partial_ord)]
use super::colors::{color_to_list, is_color, rgb_color, rgb_color_opacity};
use super::constants::{DEG2RAD, SQRT3_HALF};
use super::ctx::Ctx;
use super::debug::{dbg_group, debug_or_group, printinfo};
use super::division::{make_divisions, make_ranges};
use super::draw::{MIN_ANGLE_STEP, Slice, report_image_map, rotate_xy, slice};
use super::error::{Error, Result, fatal_error};
use super::geometry::getxypos;
use super::heatmap::{encode_mapping, report_mapping};
use super::io::read_data_file;
use super::layout::{check_data_range, get_ideogram_by_idx, get_ideogram_idx, getanglepos};
use super::rule::{apply_rules_to_track, make_rule_list};
use super::svg::{draw_circle, draw_line, draw_polygon, draw_polyline};
use super::text::{DrawText, draw_text};
use super::text_track::{place_text, split_link_dims};
use super::track::{
    assign_defaults, calculate_track_statistics, get_track_types, make_tracks_v2, parse_parameters,
    track_type_ok,
};
use super::unit::{unit_convert, unit_parse, unit_split, unit_strip, unit_validate};
use super::url::format_url;
use super::utils::{
    defined_and_zero, exists_parameter, is_number, locate_file, make_set, match_string,
    not_defined_or_one, seek_parameter, seek_parameter_glob, show, use_set,
};
use crate::perl::V;
use crate::perl::num::cmp_num;
use crate::perl::num::round;
use smol_str::SmolStr;
use std::cell::{OnceCell, RefCell};
use std::collections::{BTreeMap, HashMap};

/// Limits on what a single number in the configuration can request.
const MAX_LAYERS: f64 = 1e6;
const MAX_CONNECTOR_STEPS: f64 = 1e6;
const MAX_GLYPH_SIDES: f64 = 1e4;

/// Parameters of a track (`@param_path`: the track, then the defaults of its parent block).
/// The path does not change while the track is drawn, so lookups in it are remembered.
pub(super) struct Params {
    path: [V; 2],
    cache: RefCell<HashMap<&'static str, Option<V>>>,
    svg: OnceCell<V>,
}

/// Does `h` or its `param` have the key, as tested by `seek_parameter`?
fn own_parameter(h: &V, name: &str) -> Option<V> {
    let V::Hash(h) = h else { return None };
    let h = h.borrow();
    if let Some(V::Hash(p)) = h.get("param")
        && let Some(v) = p.borrow().get(name)
    {
        return Some(v.clone());
    }
    h.get(name).cloned()
}

fn has_svg_parameter(h: &V) -> bool {
    let V::Hash(h) = h else { return false };
    let h = h.borrow();
    let nested = match h.get("param") {
        Some(V::Hash(p)) => p.borrow().keys().any(|k| k.starts_with("svg")),
        _ => false,
    };
    nested || h.keys().any(|k| k.starts_with("svg"))
}

impl Params {
    pub(super) fn new(track: &V, default: &V) -> Params {
        Params {
            path: [track.clone(), default.clone()],
            cache: Default::default(),
            svg: OnceCell::new(),
        }
    }
    /// `seek_parameter($name, @$local, @param_path)`
    pub(super) fn seek(&self, name: &'static str, local: &[&V]) -> V {
        for n in name.split('|') {
            if let Some(v) = local.iter().find_map(|d| own_parameter(d, n)) {
                return v;
            }
            let v = self
                .cache
                .borrow_mut()
                .entry(n)
                .or_insert_with(|| self.path.iter().find_map(|d| own_parameter(d, n)))
                .clone();
            if let Some(v) = v {
                return v;
            }
        }
        V::Undef
    }
    /// `fill_color`, unless the track has a `color` and `fill_color` only is a default for all.
    fn fill_before_color(&self) -> Option<V> {
        let block = |name| {
            self.path
                .iter()
                .position(|d| own_parameter(d, name).is_some())
        };
        let fill = block("fill_color")?;
        let first = own_parameter(&self.path[0], "__default_color").is_some()
            || block("color").is_none_or(|color| fill <= color);
        first.then(|| self.get("fill_color")).filter(V::truthy)
    }
    /// `seek_parameter($name, @param_path)`
    pub(super) fn get(&self, name: &'static str) -> V {
        self.seek(name, &[])
    }
    /// `(@$local, @param_path)`
    pub(super) fn with(&self, local: &[&V]) -> Vec<V> {
        local.iter().copied().chain(&self.path).cloned().collect()
    }
    /// `seek_parameter_glob("^svg.*", qr/^svg/, $datum, @param_path)`
    pub(super) fn svg(&self, datum: &V) -> V {
        if has_svg_parameter(datum) {
            return seek_parameter_glob("^svg.*", Some("^svg"), &self.with(&[datum]));
        }
        self.svg
            .get_or_init(|| seek_parameter_glob("^svg.*", Some("^svg"), &self.path))
            .clone()
    }
}

/// One range of a color or pattern mapping.
struct Mapping {
    min: Option<f64>,
    max: Option<f64>,
    value: V,
}

/// `rescaled`: use the limits adjusted to `color_mapping_boundaries`, which upstream computes
/// but does not use (CIRCOS-B079).
fn legend_from(mapping: &V, rescaled: bool) -> Vec<Mapping> {
    let (min, max) = if rescaled {
        ("min_remap", "max_remap")
    } else {
        ("min", "max")
    };
    mapping
        .list()
        .iter()
        .map(|m| Mapping {
            min: m.get(min).opt_num(),
            max: m.get(max).opt_num(),
            value: m.get("value"),
        })
        .collect()
}

/// Color or pattern assigned to `value` by the track's legend.
fn map_value(legend: &[Mapping], value: f64) -> V {
    legend
        .iter()
        .find(|m| {
            m.min.is_none_or(|x| value >= x) && m.max.is_none_or(|x| value < x) && m.value.defined()
        })
        .map(|m| m.value.clone())
        .unwrap_or_default()
}

/// A layer of a tile track: the occupied positions as sorted disjoint intervals.
#[derive(Default, Clone, Debug)]
struct TileLayer {
    runs: Vec<(i64, i64)>,
}

impl TileLayer {
    /// Runs that overlap `lo..=hi`.
    fn overlapping(&self, lo: i64, hi: i64) -> std::ops::Range<usize> {
        let a = self.runs.partition_point(|r| r.1 < lo);
        let b = self.runs.partition_point(|r| r.0 <= hi);
        a..b.max(a)
    }
    fn is_free(&self, lo: i64, hi: i64) -> bool {
        self.overlapping(lo, hi).is_empty()
    }
    fn add(&mut self, mut lo: i64, mut hi: i64) {
        let r = self.overlapping(lo, hi);
        if let Some([first, .., last] | [first @ last]) = self.runs.get(r.clone()) {
            lo = lo.min(first.0);
            hi = hi.max(last.1);
        }
        self.runs.splice(r, [(lo, hi)]);
    }
}

/// The layers of an ideogram. Those that are empty are not stored.
#[derive(Default, Debug)]
struct TileLayers {
    used: BTreeMap<usize, TileLayer>,
    len: usize,
}

impl TileLayers {
    fn first_free(&self, lo: i64, hi: i64) -> Option<usize> {
        let free = |(i, (&k, l)): (usize, (&usize, &TileLayer))| i != k || l.is_free(lo, hi);
        let i = self.used.iter().enumerate().position(free);
        i.or((self.used.len() < self.len).then_some(self.used.len()))
    }
}

/// Inner radius of the tiles of layer `idx` of `nlayers`; thickness `t`, padding `p`.
#[allow(clippy::too_many_arguments)]
fn tile_radius(
    orientation: &V,
    r0: f64,
    r1: f64,
    idx: usize,
    nlayers: i64,
    t: f64,
    p: f64,
    off: f64,
) -> f64 {
    let fidx = idx as f64;
    if orientation.eq_str("out") {
        return r0 + fidx * (t + p) + off;
    } else if orientation.eq_str("in") {
        return r1 - fidx * (t + p) + off;
    }
    let midradius = (r1 + r0) / 2.0;
    let m = (idx / 2) as f64;
    if nlayers % 2 == 0 {
        // even number of layers
        if idx == 0 {
            // first layer lies below mid-point
            midradius - p / 2.0 - t - off
        } else if idx % 2 == 1 {
            // 1,3,5,... layer - above mid-point
            midradius + p / 2.0 + m * (t + p) + off
        } else {
            // 2,4,6,... layer - below mid-point
            midradius - p / 2.0 - m * (t + p) - t - off
        }
    } else if idx == 0 {
        midradius - t / 2.0 - off
    } else if idx % 2 == 1 {
        midradius + t / 2.0 + m * (p + t) + p + off
    } else {
        midradius - t / 2.0 - m * (p + t) - off
    }
}

/// Radius of a value: (`$radius0`: radius of the axis floor, `$radius`, `$value_outofbounds`).
/// A value outside of the plot range is replaced in `data_point` by the limit.
#[allow(clippy::too_many_arguments)]
fn check_value_limit(
    value: &V,
    r0: f64,
    r1: f64,
    orientation: &V,
    plot_min: &V,
    plot_max: &V,
    track_type: &str,
    data_point: &V,
) -> (Option<f64>, Option<f64>, bool) {
    if !value.defined() || !(plot_min.defined() || plot_max.defined()) || track_type == "text" {
        return (None, None, false);
    }
    let mut value = value.clone();
    let mut value_outofbounds = false;
    let (min, max) = (plot_min.num(), plot_max.num());
    if plot_min.defined() && value.num() < min {
        value = plot_min.clone();
        value_outofbounds = true;
    }
    if plot_max.defined() && value.num() > max {
        value = plot_max.clone();
        value_outofbounds = true;
    }
    let v = value.num();
    if value_outofbounds {
        data_point.set("value", value);
    }
    // value floor is the axis end closer to zero
    let valuefloor = if min <= 0.0 && max >= 0.0 {
        0.0
    } else if min.abs() < max.abs() {
        min
    } else {
        max
    };
    // orientation refers to the direction of the y-axis
    //
    // in  - y-axis is oriented towards the center of the circle
    // out - y-axis is oriented towards the outside of the circle
    let rd = (r1 - r0).abs();
    let dd = max - min;
    let (radius0, radius) = if dd == 0.0 {
        (r1, r1)
    } else if match_string(orientation, "in") {
        (
            r1 - rd * (valuefloor - min) / dd,
            r1 - rd * (v - min).abs() / dd,
        )
    } else {
        (r0 + rd * (valuefloor - min) / dd, r0 + rd * (v - min) / dd)
    };
    (Some(radius0), Some(radius), value_outofbounds)
}

/// Sorted copy of the data points, in the order in which they are drawn.
fn sort_track_data(track_data: &[V], p: &Params, track_type: &str) -> Result<Vec<V>> {
    let sort = p.get("sort");
    let order = if sort.truthy() {
        let dir = p.get("sort_direction").or("asc").str();
        let dir = if dir.contains("asc") { "asc" } else { "desc" };
        format!("{}_{dir}", sort.str())
    } else {
        match track_type {
            "text" | "heatmap" => track_type.to_string(),
            _ => "default".to_string(),
        }
    };
    // Sort key: z, chromosome, number. `z` is not used for text.
    let size = |d: &V| d.get("end").num() - d.get("start").num();
    let key: &dyn Fn(&V) -> (SmolStr, f64) = match order.as_str() {
        "text" => &|d| (SmolStr::default(), -d.get("w").num()),
        "default" => &|d| (d.get("chr").str(), d.get("start").num()),
        "value_asc" => &|d| (SmolStr::default(), d.get("value").num()),
        "value_desc" => &|d| (SmolStr::default(), -d.get("value").num()),
        "size_asc" => &|d| (SmolStr::default(), size(d)),
        "size_desc" | "heatmap" => &|d| (SmolStr::default(), -size(d)),
        _ => {
            return Err(Error::other(
                "bad_sort",
                format!("Unknown value of the [sort] parameter [{}]", sort.str()),
            ));
        }
    };
    let mut keyed: Vec<(f64, (SmolStr, f64), &V)> = track_data
        .iter()
        .map(|datum| {
            let z = if order == "text" {
                0.0
            } else {
                datum.get("param").get("z").num()
            };
            (z, key(&datum.get("data").at(0)), datum)
        })
        .collect();
    keyed.sort_by(|a, b| {
        cmp_num(a.0, b.0)
            .then_with(|| a.1.0.cmp(&b.1.0))
            .then_with(|| cmp_num(a.1.1, b.1.1))
    });
    Ok(keyed.into_iter().map(|k| k.2.clone()).collect())
}

/// Corners of a scatter glyph other than a circle, before rotation.
fn glyph_points(glyph: &str, x: f64, y: f64, size_half: f64) -> Result<Vec<(f64, f64)>> {
    let h = size_half;
    Ok(match glyph {
        "rectangle" | "square" => vec![
            (x - h, y - h),
            (x + h, y - h),
            (x + h, y + h),
            (x - h, y + h),
        ],
        "triangle" => vec![
            (x, y - h * SQRT3_HALF),
            (x + h, y + h * SQRT3_HALF),
            (x - h, y + h * SQRT3_HALF),
        ],
        "cross" => vec![
            (x, y - h),
            (x, y),
            (x + h, y),
            (x, y),
            (x, y + h),
            (x, y),
            (x - h, y),
            (x, y),
        ],
        _ => {
            // ngonN or Ngon, by default a pentagon
            let sides = if let Some((_, n)) = glyph.split_once("ngon") {
                let end = n.find(|c: char| !c.is_ascii_digit()).unwrap_or(n.len());
                &n[..end]
            } else if let Some(n) = glyph.strip_suffix("gon") {
                &n[n.trim_end_matches(|c: char| c.is_ascii_digit()).len()..]
            } else {
                return Ok(Vec::new());
            };
            let sides = V::from(sides).or(5).num();
            if sides > MAX_GLYPH_SIDES {
                return Err(Error::other(
                    "glyph",
                    format!("The glyph [{glyph}] has too many sides"),
                ));
            }
            (0..sides as u32)
                .map(|side| {
                    let angle = 360.0 * f64::from(side) / sides * DEG2RAD;
                    (x + h * angle.cos(), y + h * angle.sin())
                })
                .collect()
        }
    })
}

/// State of the track being drawn.
struct Plot<'a> {
    cx: &'a Ctx,
    p: Params,
    track_type: SmolStr,
    orientation: V,
    /// -1 if the y-axis points inwards, otherwise 1.
    orientation_direction: f64,
    plot_min: V,
    plot_max: V,
    legend_color: Vec<Mapping>,
    /// Colors from the `fill_color` of round glyphs, if that is not to give way to `color`.
    legend_fill: Option<Vec<Mapping>>,
    legend_pattern: Vec<Mapping>,
    /// Margin between tiles, in bases.
    margin: f64,
    /// Tile layers by ideogram index.
    tilelayers: HashMap<i64, TileLayers>,
    link_dims: OnceCell<[f64; 4]>,
}

/// A data point being drawn.
struct Point<'a> {
    datum: &'a V,
    data_point: &'a V,
    /// Preceding data point of the track (`$datum_prev`, `$data_point_prev`).
    prev: Option<&'a (V, V)>,
    next: Option<V>,
    ideogram: V,
    ideogram_idx: i64,
    chr: SmolStr,
    angle: f64,
    /// Radius of the track's inner and outer edge.
    r0: f64,
    r1: f64,
    /// Radius of the axis floor.
    radius0: Option<f64>,
    value: V,
}

/// `run` from `$track_default->{plots} = ...` through the last data track.
pub(crate) fn run_plots(cx: &Ctx) -> Result<()> {
    let plots = cx.fetch_conf(&["plots"]);
    let track_default = parse_parameters(cx, &plots, "plot", false, &[])?;

    let mut plot_tracks = Vec::new();
    for t in make_tracks_v2(cx, &plots, &track_default, None)? {
        let track = parse_parameters(cx, &t, "plot", false, &[])?;
        // keep only those tracks which are shown
        if show(&[track.clone(), track_default.clone()]) {
            plot_tracks.push(track);
        }
    }
    for track in &plot_tracks {
        read_track(cx, track, &track_default)?;
    }

    plot_tracks.sort_by(|a, b| cmp_num(a.get("z").num(), b.get("z").num()));
    for (plotid, track) in plot_tracks.iter().enumerate() {
        draw_track(cx, track, &track_default, plotid)?;
    }
    Ok(())
}

/// Read the data of a track and apply its rules.
fn read_track(cx: &Ctx, track: &V, track_default: &V) -> Result<()> {
    let param_path = [track.clone(), track_default.clone()];
    let seek = |name: &str| seek_parameter(name, &param_path);
    let track_type = seek("type");
    if !track_type_ok(&track_type)
        && !track.get("axes").truthy()
        && !track.get("backgrounds").truthy()
    {
        return Err(fatal_error(
            cx,
            "track",
            "bad_type",
            &[
                track_type,
                get_track_types().join(",").into(),
                format!("{track:?}").into(),
            ],
        ));
    }
    let track_type = track_type.str();
    let track_id = track.get("id").str();

    let track_file = seek("file");
    if track_file.defined() {
        let track_file = locate_file(
            cx,
            &track_file.str(),
            &format!("{track_type} track id {track_id}"),
        )?;
        dbg_group!(
            cx,
            "summary",
            "processing",
            &track_id,
            &track_type,
            &track_file
        );
        let options = V::hash();
        for name in [
            "record_limit",
            "minsize",
            "file_rx",
            "padding",
            "skip_run",
            "min_value_change",
        ] {
            options.set(name, seek(name));
        }
        if track_type == "histogram" {
            for name in ["fill_color", "pattern", "thickness", "color"] {
                options.set_path(&["param", name], seek(name));
            }
            for name in ["sort_bin_values", "normalize_bin_values", "bin_values_num"] {
                options.set(name, seek(name));
            }
        }
        track.set(
            "__data",
            read_data_file(cx, &track_file, &track_type, &options)?,
        );
    } else {
        track.set("__data", V::Undef);
    }

    if ["scatter", "text", "line", "histogram", "heatmap"]
        .iter()
        .any(|t| track_type.contains(t))
        && cx.conf.get("calculate_track_statistics").truthy()
    {
        calculate_track_statistics(cx, track)?;
    }

    // pick out only those rules that are used
    let rule_block = track.get("rules");
    let mut rules = make_rule_list(cx, &rule_block.get("rule"))?;
    rules.retain(|r| use_set(&with_block(r, &rule_block)));

    if track.get("__data").truthy() {
        if !rules.is_empty() {
            apply_rules_to_track(cx, track, &rules, &param_path)?;
        }
        let mut data = track.get("__data").list();
        data.retain(|d| show(std::slice::from_ref(d)));
        // register this ideogram with the track
        let ideograms = V::hash();
        for datum in &data {
            for data_point in datum.get("data").list() {
                let start = data_point.get("start");
                let chr = data_point.get("chr").str();
                if let Some(i) = get_ideogram_idx(cx, start.num(), &chr) {
                    let i = i.to_string();
                    ideograms.set(&i, ideograms.get(&i).num() + 1.0);
                }
            }
            // compute z values for each data point
            let z = seek_parameter("z", std::slice::from_ref(datum)).or(0);
            datum.set_path(&["param", "z"], z);
        }
        track.set("ideogram", ideograms);
        track.set("__data", data);
    }
    track.set("z", seek("z").or(0));
    Ok(())
}

/// `($rule, $track->{rules})`, without the block if there is none.
pub(super) fn with_block(rule: &V, block: &V) -> Vec<V> {
    let mut path = vec![rule.clone()];
    if block.is_hash() || block.is_arr() {
        path.push(block.clone());
    }
    path
}

fn draw_track(cx: &Ctx, track: &V, track_default: &V, plotid: usize) -> Result<()> {
    let p = Params::new(track, track_default);
    cx.printsvg(&format!(r#"<g id="plot{plotid}">"#));

    let track_data = track.get("__data").list();
    let track_type = p.get("type").str();
    let type_has = |types: &[&str]| types.iter().any(|t| track_type.contains(t));

    // global properties of the plot
    let orientation = p.get("orientation");
    let orientation_direction = if match_string(&orientation, "in") {
        -1.0
    } else {
        1.0
    };

    let inside_ideogram = p.get("inside_ideogram").truthy();
    let track_radius = |name: &'static str, side: &str| -> Result<f64> {
        let expr = if inside_ideogram {
            V::from(format!("dims(ideogram,radius_{side})"))
        } else {
            p.get(name)
        };
        Ok(round(unit_parse(cx, &expr, None, None, None)?))
    };
    let (r0, r1) = (track_radius("r0", "inner")?, track_radius("r1", "outer")?);
    let p = if inside_ideogram {
        track.set("r0", r0);
        track.set("r1", r1);
        Params::new(track, track_default)
    } else {
        p
    };
    let file = track.get("file");
    dbg_group!(
        cx,
        "summary",
        "drawing",
        track.get("id"),
        &track_type,
        "z",
        track.get("z"),
        if file.truthy() {
            let f = file.str();
            f.rsplit('/').next().unwrap_or_default().to_string()
        } else {
            "no_file".to_string()
        },
        if orientation.defined() {
            format!("orient {}", orientation.str())
        } else {
            String::new()
        }
    );

    let ideograms = cx.ideograms.borrow().clone();
    let mut tilelayers = HashMap::new();
    let mut margin = 0.0;
    if track_type == "tile" {
        // the margin must be in bases
        let m = unit_validate(cx, &p.get("margin"), "margin", &["u", "b"])?;
        margin = unit_convert(cx, &m, "b", &[])?;
        let layers = p.get("layers").num() - 1.0;
        if !(layers <= MAX_LAYERS) {
            return Err(Error::other(
                "layers",
                format!("Too many layers [{}] in tile track", p.get("layers").str()),
            ));
        }
        let n = if layers.trunc() < 0.0 {
            0
        } else {
            layers as usize + 1
        };
        for ideogram in &ideograms {
            let layers = TileLayers {
                len: n,
                ..Default::default()
            };
            tilelayers.insert(ideogram.get("idx").int(), layers);
        }
    }

    let mut plot_min = p.get("min");
    let mut plot_max = p.get("max");

    let max_points = cx.conf.get("max_points_per_track");
    if track_data.len() as f64 > max_points.num() {
        return Err(fatal_error(
            cx,
            "track",
            "max_number",
            &[
                track_data.len().into(),
                (&track_type).into(),
                file,
                max_points,
            ],
        ));
    }

    // the range of the values is the default for undefined limits
    if type_has(&["scatter", "text", "tile", "line", "histogram", "heatmap"])
        && (!plot_min.defined() || !plot_max.defined())
    {
        let mut range: Option<(V, V)> = None;
        for datum in &track_data {
            if !show(std::slice::from_ref(datum)) {
                continue;
            }
            let value = datum.get("data").at(0).get("value");
            if !value.defined() || !is_number(cx, &value, "real", false, None, None)? {
                continue;
            }
            range = Some(match range {
                None => (value.clone(), value),
                Some((min, max)) => (
                    if value.num() < min.num() {
                        value.clone()
                    } else {
                        min
                    },
                    if value.num() > max.num() { value } else { max },
                ),
            });
        }
        if let Some((min, max)) = range {
            plot_min = plot_min.dor(min.or(0));
            plot_max = plot_max.dor(max.or(0));
            dbg_group!(
                cx,
                "layer",
                format!("track {track_type} {} auto min/max", track.get("id").str()),
                &plot_min,
                &plot_max
            );
        }
    }
    if plot_max.defined() && plot_min.defined() && plot_max.num() < plot_min.num() {
        return Err(fatal_error(
            cx,
            "track",
            "min_larger_than_max",
            &[plot_min, plot_max],
        ));
    }

    ////////////////////////////////////////////////////////////////
    // create a color and/or pattern legend for heatmaps
    let (mut legend_color, mut legend_pattern) = (Vec::new(), Vec::new());
    let mut legend_fill = None;
    if type_has(&["heatmap", "scatter", "tile"]) {
        let color_mapping = p.get("color_mapping").or(0);
        let boundaries = p.get("color_mapping_boundaries");
        let colors = color_to_list(cx, &p.get("color"))?;
        let base = p.get("scale_log_base").opt_num();
        if base.is_some_and(|b| b <= 0.0) {
            return Err(Error::other(
                "scale_log_base",
                format!(
                    "The scale_log_base parameter [{}] for a heat map cannot be zero or negative. Please change it to a non-zero positive value or remove it.",
                    p.get("scale_log_base").str()
                ),
            ));
        }
        let (min, max) = (plot_min.opt_num(), plot_max.opt_num());
        let mapping = encode_mapping(cx, min, max, &colors, &color_mapping, base, &boundaries)?;
        report_mapping(cx, &mapping, &track.get("id"));
        legend_color = legend_from(&mapping, boundaries.truthy());
        if track_type.contains("scatter")
            && let Some(fill) = p.fill_before_color()
        {
            let fills = color_to_list(cx, &fill)?;
            if !fills.is_empty() && fills.iter().all(|c| is_color(cx, &c.str())) {
                let mapping =
                    encode_mapping(cx, min, max, &fills, &color_mapping, base, &boundaries)?;
                legend_fill = Some(legend_from(&mapping, boundaries.truthy()));
            }
        }
        let patterns = p.get("pattern");
        if patterns.truthy() {
            let method = p.get("pattern_mapping").dor(color_mapping);
            let patterns: Vec<V> = patterns.str().split(',').map(V::from).collect();
            let mapping = encode_mapping(cx, min, max, &patterns, &method, base, &V::Undef)?;
            report_mapping(cx, &mapping, &track.get("id"));
            legend_pattern = legend_from(&mapping, false);
        }
    }

    if track_type.contains("text") {
        place_text(cx, &track_data, &p.path, r0, r1)?;
    }

    let mut plot = Plot {
        cx,
        p,
        track_type,
        orientation,
        orientation_direction,
        plot_min,
        plot_max,
        legend_color,
        legend_fill,
        legend_pattern,
        margin,
        tilelayers,
        link_dims: OnceCell::new(),
    };

    cx.printsvg(&format!(r#"<g id="plot{plotid}-axis">"#));
    let axis_defaults = V::hash_of([("type", "axis".into())]);
    assign_defaults(cx, std::slice::from_ref(&axis_defaults), &V::hash())?;
    for ideogram in &ideograms {
        plot.draw_axes(track, ideogram, &axis_defaults)?;
    }
    cx.printsvg("</g>");

    plot.draw_data(&track_data)?;
    cx.printsvg("</g>");
    Ok(())
}

impl Plot<'_> {
    /// Radii of the track on an ideogram.
    fn radii(&self, ideogram: &V) -> Result<(f64, f64)> {
        let r = |name| unit_parse(self.cx, &self.p.get(name), Some(ideogram), None, None);
        Ok((r("r0")?, r("r1")?))
    }

    /// `format_url` of the datum's `url` parameter.
    fn url(&self, pt: &Point) -> Result<V> {
        let local = [pt.data_point, pt.datum];
        let url = self.p.seek("url", &local);
        if !url.defined() {
            return Ok(url);
        }
        format_url(self.cx, &url, &self.p.with(&local))
    }

    /// Backgrounds and axes of the track on one ideogram.
    fn draw_axes(&self, track: &V, ideogram: &V, axis_defaults: &V) -> Result<()> {
        let cx = self.cx;
        let (r0, r1) = self.radii(ideogram)?;
        let set = ideogram.get("set").span().unwrap_or_default();
        let (start, end) = (set.min().map(|x| x as f64), set.max().map(|x| x as f64));
        let chr = ideogram.get("chr").str();
        let has_data = track
            .get("ideogram")
            .get(&ideogram.get("idx").str())
            .defined();
        let limits = (self.plot_min.opt_num(), self.plot_max.opt_num());

        let bg = self.p.get("backgrounds");
        if bg.truthy() {
            let bg_param_path = [bg.clone()];
            if match_string(&seek_parameter("show", &bg_param_path), "data") && !has_data {
                return Ok(());
            }
            let (bound_min, bound_max) = match limits {
                (Some(a), Some(b)) => (a, b),
                _ => (r0, r1),
            };
            let divisions = make_ranges(
                cx,
                &bg.get("background"),
                &bg_param_path,
                Some(bound_min),
                Some(bound_max),
            )?;
            for division in divisions {
                cx.check_svg_size()?;
                let path = [division.get("block"), bg.clone()];
                let color = seek_parameter("color", &path);
                let (y0, y1) = (division.get("y0").opt_num(), division.get("y1").opt_num());
                let (radius1, radius2) = if let (Some(y0), Some(y1)) = (y0, y1) {
                    let radius = |y: f64| {
                        let f = if bound_max - bound_min != 0.0 {
                            (y - bound_min) / (bound_max - bound_min)
                        } else {
                            bound_min
                        };
                        self.axis_radius(r0, r1, f)
                    };
                    (radius(y0), radius(y1))
                } else {
                    (r0, r1)
                };
                dbg_group!(cx, "background", &chr, radius1, radius2, &color);
                slice(
                    cx,
                    Slice {
                        start,
                        end,
                        chr: chr.clone(),
                        radius_from: radius1,
                        radius_to: radius2,
                        fillcolor: color,
                        edgecolor: seek_parameter("stroke_color", &path),
                        edgestroke: seek_parameter("stroke_thickness", &path),
                        ..Default::default()
                    },
                )?;
            }
        }

        let axes = self.p.get("axes");
        if axes.truthy() {
            let axis_param_path = [axes.clone(), axis_defaults.clone()];
            if match_string(&seek_parameter("show", &axis_param_path), "data") && !has_data {
                return Ok(());
            }
            let divisions = make_divisions(
                cx,
                &axes.get("axis"),
                &axis_param_path,
                limits.0,
                limits.1,
                r0,
                r1,
            )?;
            for division in divisions {
                cx.check_svg_size()?;
                let path = [division.get("block"), axes.clone(), axis_defaults.clone()];
                let color = seek_parameter("color", &path);
                let thickness = seek_parameter("thickness", &path);
                let pos = division.get("pos").num();
                let radiusf = if let (Some(min), Some(max)) = limits {
                    if max - min != 0.0 {
                        (pos - min) / (max - min)
                    } else {
                        min
                    }
                } else if r1 - r0 != 0.0 {
                    (pos - r0) / (r1 - r0).abs()
                } else {
                    r0
                };
                let radius = self.axis_radius(r0, r1, radiusf);
                dbg_group!(
                    cx,
                    "axis",
                    &chr,
                    division.get("spacing"),
                    pos,
                    radius,
                    &color,
                    &thickness
                );
                slice(
                    cx,
                    Slice {
                        start,
                        end,
                        chr: chr.clone(),
                        radius_from: radius,
                        radius_to: radius,
                        edgecolor: color,
                        edgestroke: thickness,
                        ..Default::default()
                    },
                )?;
            }
        }
        Ok(())
    }

    /// Radius of the fraction `f` of the axis.
    fn axis_radius(&self, r0: f64, r1: f64, f: f64) -> f64 {
        if self.orientation_direction == 1.0 {
            r0 + (r1 - r0) * f
        } else {
            r1 - (r1 - r0) * f
        }
    }

    fn draw_data(&mut self, track_data: &[V]) -> Result<()> {
        let cx = self.cx;
        let is_connector = self.track_type == "connector";
        let data = sort_track_data(track_data, &self.p, &self.track_type)?;
        let mut radii: HashMap<i64, (f64, f64)> = HashMap::new();
        let mut prev: Option<(V, V)> = None;

        for (datum_idx, datum) in data.iter().enumerate() {
            cx.check_svg_size()?;
            let data_point = &datum.get("data").at(0);
            let chr = data_point.get("chr").str();
            let mut data_point_set = None;
            if !is_connector {
                // adjust this data point so that its start/end is trimmed to the chromosome
                let set = make_set(cx, &data_point.get("start"), &data_point.get("end"), false)?;
                let Some(set) = check_data_range(cx, &set, &self.track_type, &chr)? else {
                    continue;
                };
                data_point.set("start", set.min());
                data_point.set("end", set.max());
                data_point_set = Some(set);
            }
            let start = data_point.get("start").num();
            let end = data_point.get("end").num();

            // the span of the data point must fall on the same ideogram
            let Some(ideogram_idx) = get_ideogram_idx(cx, start, &chr) else {
                continue;
            };
            if get_ideogram_idx(cx, end, &chr) != Some(ideogram_idx) {
                continue;
            }
            let ideogram = get_ideogram_by_idx(cx, Some(ideogram_idx))?;
            data_point.set("ideogram_idx", ideogram_idx);
            data_point.set("ideogram", &ideogram);
            let on_ideogram = ideogram
                .get("set")
                .span()
                .is_some_and(|s| match &data_point_set {
                    Some(d) => !s.intersect(d).is_empty(),
                    None => s.member(start as i64) && s.member(end as i64),
                });
            if !on_ideogram {
                continue;
            }

            // define the next data point, if on the same ideogram possible
            let next = data.get(datum_idx + 1).map(|d| d.get("data").at(0));
            if let Some(next) = &next {
                let i = get_ideogram_idx(cx, next.get("start").num(), &next.get("chr").str());
                next.set("ideogram_idx", i);
            }

            let (r0, r1) = match radii.get(&ideogram_idx) {
                Some(&r) => r,
                None => {
                    let r = self.radii(&ideogram)?;
                    radii.insert(ideogram_idx, r);
                    r
                }
            };
            let mut pt = Point {
                datum,
                data_point,
                prev: prev.as_ref(),
                next,
                ideogram,
                ideogram_idx,
                chr,
                angle: 0.0,
                r0,
                r1,
                radius0: None,
                value: V::Undef,
            };
            self.draw_point(&mut pt)?;
            prev = Some((datum.clone(), data_point.clone()));
        }
        Ok(())
    }

    /// Draw one data point. Returning early corresponds to `goto SKIPDATUM`.
    fn draw_point(&mut self, pt: &mut Point) -> Result<()> {
        let cx = self.cx;
        let track_type = self.track_type.clone();
        let data_point = pt.data_point;

        if track_type == "connector" {
            self.draw_connector(pt)?;
        }
        if track_type == "highlight" {
            self.draw_highlight(pt)?;
        }

        let (start, end) = (data_point.get("start").num(), data_point.get("end").num());
        pt.angle = getanglepos(cx, (start + end) / 2.0, &pt.chr)?;
        pt.value = data_point.get("value");
        data_point.set("value_orig", &pt.value);

        let (radius0, radius, value_outofbounds) = check_value_limit(
            &pt.value,
            pt.r0,
            pt.r1,
            &self.orientation,
            &self.plot_min,
            &self.plot_max,
            &track_type,
            data_point,
        );
        pt.radius0 = radius0;
        if track_type != "text" {
            data_point.set("angle", pt.angle);
            data_point.set("radius", radius);
        }
        if value_outofbounds {
            let data_out_of_range = self
                .p
                .get("range")
                .or(cx.fetch_conf(&["data_out_of_range"]));
            if !data_out_of_range.truthy() {
                data_point.set("value", &pt.value);
            } else if data_out_of_range.eq_str("hide") {
                return Ok(());
            }
        }
        if radius.is_none() && ["scatter", "line", "histogram"].contains(&track_type.as_str()) {
            return Err(Error::other(
                "undefined_value",
                format!(
                    "The data point at [{}:{}-{}] of a {track_type} track cannot be placed, because it has no value or the track has no numerical values. Check the data file and rules that change the value.",
                    data_point.get("chr").str(),
                    data_point.get("start").str(),
                    data_point.get("end").str()
                ),
            ));
        }

        match track_type.as_str() {
            "text" => self.draw_text(pt),
            "scatter" => self.draw_scatter(pt),
            "line" | "histogram" => self.draw_line_or_histogram(pt),
            "tile" => self.draw_tile(pt),
            "heatmap" => self.draw_heatmap(pt),
            _ => Ok(()),
        }
    }

    fn draw_connector(&self, pt: &Point) -> Result<()> {
        let cx = self.cx;
        let seek = |name| self.p.seek(name, &[pt.datum]);
        let radius = |name| unit_parse(cx, &seek(name), Some(&pt.ideogram), None, None);
        let (r0, r1) = (radius("r0")?, radius("r1")?);
        let rd = (r0 - r1).abs();
        let mut angle0 = getanglepos(cx, pt.data_point.get("start").num(), &pt.chr)?;
        let mut angle1 = getanglepos(cx, pt.data_point.get("end").num(), &pt.chr)?;
        let svg = self.p.svg(pt.datum);
        // In read_data_file, coordinates with start>end have the positions reversed and 'rev' key set
        if pt.data_point.get("rev").truthy() {
            std::mem::swap(&mut angle0, &mut angle1);
        }
        let connector_dims = seek("connector_dims").str();
        let mut dims = connector_dims.split(',').map(|d| V::from(d).num());
        let mut dim = || dims.next().unwrap_or(0.0);
        // Radii where the segments of the connector meet.
        let (d0, d1, d2, d3) = (dim(), dim(), dim(), dim());
        let ra = r0 + d0 * rd;
        let rinit = r0 + (d0 + d1) * rd;
        let rfinal = r0 + (d0 + d1 + d2) * rd;
        let rb = r0 + (d0 + d1 + d2 + d3) * rd;

        let thickness = seek("thickness");
        let color = seek("color");
        let transparent = color.truthy() && rgb_color_opacity(cx, &color)? < 1.0;
        let mut points = Vec::new();
        let mut line = |a0: f64, r0: f64, a1: f64, r1: f64| -> Result<()> {
            let (x0, y0) = getxypos(cx, a0, r0)?;
            let (x1, y1) = getxypos(cx, a1, r1)?;
            if transparent {
                if points.is_empty() {
                    points.push((x0, y0));
                }
                points.push((x1, y1));
                return Ok(());
            }
            draw_line(cx, [x0, y0, x1, y1], &thickness, &color, &svg)
        };

        line(angle0, ra, angle0, rinit)?;
        if angle0 != angle1 {
            let anglestep = cx.conf.get("anglestep").num();
            let adiff = angle1 - angle0;
            if !(anglestep >= MIN_ANGLE_STEP && adiff.abs() / anglestep <= MAX_CONNECTOR_STEPS) {
                return Err(Error::other(
                    "anglestep",
                    format!("The value of anglestep [{anglestep}] is out of range"),
                ));
            }
            let step = anglestep.copysign(adiff);
            let rdiff = (rfinal - rinit).abs();
            let r = |a: f64| rinit + rdiff * (a - angle0) / adiff;
            let ahead = |a: f64| (angle1 - a) * step.signum();
            let mut acurr = angle0;
            while if step > 0.0 {
                acurr + step <= angle1
            } else {
                acurr + step >= angle1
            } {
                line(acurr, r(acurr), acurr + step, r(acurr + step))?;
                acurr += step;
            }
            if ahead(acurr) > 0.0 {
                line(acurr, r(acurr), angle1, rfinal)?;
            }
        } else {
            line(angle0, rinit, angle1, rfinal)?;
        }
        line(angle1, rfinal, angle1, rb)?;
        if transparent {
            draw_polyline(cx, &points, &thickness, &color, &svg)?;
        }
        Ok(())
    }

    fn draw_highlight(&self, pt: &Point) -> Result<()> {
        let cx = self.cx;
        let seek = |name| self.p.seek(name, &[pt.datum]);
        let radius = |name| unit_parse(cx, &seek(name), Some(&pt.ideogram), None, None);
        slice(
            cx,
            Slice {
                start: pt.data_point.get("start").opt_num(),
                end: pt.data_point.get("end").opt_num(),
                chr: pt.chr.clone(),
                radius_from: radius("r0")?,
                radius_to: radius("r1")?,
                edgecolor: seek("stroke_color|color"),
                edgestroke: seek("stroke_thickness"),
                fillcolor: seek("fill_color"),
                attr: self.p.svg(pt.datum),
                url: self.url(pt)?,
                ..Default::default()
            },
        )
    }

    fn draw_text(&self, pt: &Point) -> Result<()> {
        let cx = self.cx;
        let (p, datum, data_point) = (&self.p, pt.datum, pt.data_point);
        let seek = |name| p.seek(name, &[datum]);
        let placed = data_point.get("layer").defined();
        let report = |status: &str| {
            dbg_group!(
                cx,
                "textplace",
                status,
                &pt.chr,
                data_point.get("start"),
                data_point.get("end"),
                data_point.get("value")
            );
        };
        if placed {
            report("placed");
        } else if p.get("overflow").truthy() {
            // Catch text that has not been placed, if 'overflow' is set.
            // For now, place the text at r0 of the track.
            for (name, overflow) in [
                ("color", "overflow_color"),
                ("label_size", "overflow_size"),
                ("label_font", "overflow_font"),
            ] {
                datum.set_path(&["param", name], p.get(overflow).dor(seek(name)));
            }
            data_point.set("layer", 0);
            data_point.set("radius", pt.r0);
            data_point.set("radius_shift", 0);
            report("not_placed,overflow");
        } else {
            report("not_placed");
            return Ok(());
        }

        let radius_new = data_point.get("radius").num() + data_point.get("radius_shift").num();
        let radius_new_label = radius_new + data_point.get("rpadding").num();
        let angle = data_point.get("angle").num();
        let angle_new = data_point.get("angle_new").opt_num().unwrap_or(angle);
        data_point.set("radius_new", radius_new);
        data_point.set("radius_new_label", radius_new_label);
        data_point.set("angle_new", angle_new);

        let yoffset = seek("yoffset");
        if yoffset.truthy() {
            unit_validate(cx, &yoffset, "plots/plot/yoffset", &["p"])?;
        }
        let font = seek("label_font")
            .or(cx.fetch_conf(&["default_font"]))
            .or("default");
        let size = unit_validate(
            cx,
            &seek("label_size"),
            "plots/plot/label_size",
            &["p", "n"],
        )?;

        if p.get("show_links").truthy() {
            let d = match self.link_dims.get() {
                Some(d) => d,
                None => {
                    let mut dims = [0.0; 4];
                    for (i, d) in split_link_dims(&p.get("link_dims"))?.iter().enumerate() {
                        let d = unit_validate(cx, d, "plots/plot/link_dims", &["p"])?;
                        let d = unit_strip(cx, &d, "")?.num();
                        if let Some(x) = dims.get_mut(i) {
                            *x = d;
                        }
                    }
                    self.link_dims.get_or_init(|| dims)
                }
            };
            //
            //      00112223344 (link dims)
            // LABEL  --\
            //           \
            //            \--  LABEL
            //
            let link_thickness = unit_validate(
                cx,
                &seek("link_thickness"),
                "plots/plot/link_thickness",
                &["p", "n"],
            )?;
            let link_thickness = unit_strip(cx, &link_thickness, "")?;
            let line_colors = seek("link_color").or(seek("color"));
            let (astart, aend) = if p.get("link_orientation").eq_str("out") {
                (angle_new, angle)
            } else {
                (angle, angle_new)
            };
            let line = |a0: f64, r0: f64, a1: f64, r1: f64| -> Result<()> {
                let (x0, y0) = getxypos(cx, a0, radius_new + r0)?;
                let (x1, y1) = getxypos(cx, a1, radius_new + r1)?;
                draw_line(
                    cx,
                    [x0, y0, x1, y1],
                    &link_thickness,
                    &line_colors,
                    &V::Undef,
                )
            };
            let (r1, r2) = (d[0] + d[1], d[0] + d[1] + d[2]);
            line(astart, d[0], astart, r1)?;
            line(astart, r1, aend, r2)?;
            line(aend, r2, aend, r2 + d[3])?;
        }

        draw_text(
            cx,
            &DrawText {
                text: data_point.get("value"),
                font,
                size: unit_strip(cx, &size, "")?,
                color: seek("color"),
                angle: angle_new,
                radius: radius_new_label,
                is_rotated: p.get("label_rotate"),
                is_parallel: p.get("label_parallel"),
                rotation: p.get("rotation"),
                guides: p.get("guides"),
                attr: p.svg(datum),
                url: self.url(pt)?,
            },
        )
    }

    fn draw_scatter(&self, pt: &Point) -> Result<()> {
        let cx = self.cx;
        let datum = pt.datum;
        let seek = |name| self.p.seek(name, &[datum]);
        let url = self.url(pt)?;
        let glyph = seek("glyph").str();
        let radius = pt.data_point.get("radius").num();
        let size = unit_strip(cx, &seek("glyph_size"), "")?.num();

        // Scale and shift of the image map.
        let image = cx.conf.get("image");
        let to_map = |(x, y): (f64, f64)| {
            [
                x * image.get("image_map_xfactor").or(1).num()
                    + image.get("image_map_xshift").num(),
                y * image.get("image_map_yfactor").or(1).num()
                    + image.get("image_map_yshift").num(),
            ]
        };

        let color = || {
            let own = [pt.data_point.clone(), datum.clone()];
            if exists_parameter("fill_color|color", &own) {
                seek_parameter("fill_color|color", &own)
            } else {
                let legend = match &self.legend_fill {
                    Some(fill) if glyph == "circle" => fill,
                    _ => &self.legend_color,
                };
                map_value(legend, pt.value.num())
            }
        };
        if glyph == "circle" {
            if size == 0.0 {
                return Ok(());
            }
            let point = getxypos(cx, pt.angle, radius)?;
            draw_circle(
                cx,
                point,
                size / 2.0,
                &unit_strip(cx, &seek("stroke_thickness"), "")?,
                &seek("stroke_color"),
                &color(),
                &self.p.svg(datum),
            )?;
            if url.truthy() {
                let [x, y] = to_map(point);
                let r = size / 2.0 * image.get("image_map_xfactor").or(1).num();
                report_image_map(cx, "circle", &[x, y, r], &url)?;
            }
        } else if matches!(
            glyph.as_str(),
            "rectangle" | "square" | "triangle" | "cross"
        ) || glyph.contains("gon")
        {
            if size == 0.0 {
                return Ok(());
            }
            let (x, y) = getxypos(cx, pt.angle, radius)?;
            let angle_offset = image.get("angle_offset").num();
            let angle = pt.angle + seek("angle_shift|glyph_rotation").num() - angle_offset;
            let poly: Vec<(f64, f64)> = glyph_points(&glyph, x, y, size / 2.0)?
                .into_iter()
                .map(|(px, py)| rotate_xy(px, py, x, y, angle))
                .collect();
            if url.truthy() {
                let coords: Vec<f64> = poly.iter().flat_map(|&v| to_map(v)).collect();
                report_image_map(cx, "poly", &coords, &url)?;
            }
            let fill_color = if glyph == "cross" {
                V::Undef
            } else if self.legend_color.len() > 1 && seek("fill_color").is_undef() {
                color()
            } else {
                seek("fill_color|color")
            };
            draw_polygon(
                cx,
                &poly,
                &unit_strip(cx, &seek("stroke_thickness|thickness"), "p")?,
                &seek("stroke_color"),
                &fill_color,
                &seek("stroke_linecap|linecap"),
                &self.p.svg(datum),
            )?;
        }
        Ok(())
    }

    fn draw_line_or_histogram(&self, pt: &Point) -> Result<()> {
        let cx = self.cx;
        let (datum, data_point) = (pt.datum, pt.data_point);
        let seek = |name| self.p.seek(name, &[datum]);
        let url = self.url(pt)?;
        let is_line = self.track_type == "line";

        // Check whether adjacent data points should be fused. First, we check
        // whether they pass a gap test, set by max_gap. If max_gap is not defined,
        // then by default this test passes.
        let mut gap_pass = true;
        let mut gap_size = None;
        // The previous point, if on the same ideogram.
        let prev = pt
            .prev
            .filter(|p| p.1.get("ideogram_idx").int() == pt.ideogram_idx);
        if let Some((_, prev)) = prev {
            let max_gap = self.p.get("max_gap");
            let gap = data_point.get("start").num() - prev.get("end").num();
            gap_size = Some(gap);
            if gap > 1.0 && max_gap.defined() {
                // test gap if the points are further than one unit apart on the scale and if max_gap is defined
                let param = "plots/plot/max_gap";
                unit_validate(cx, &max_gap, param, &["u", "n", "p", "b"])?;
                let (value, unit) = unit_split(cx, &max_gap, param)?;
                gap_pass = match unit.as_str() {
                    "u" => gap <= unit_convert(cx, &max_gap, "b", &[])?,
                    "b" | "n" => gap <= value.num(),
                    _ => {
                        let pos = |d: &V| getxypos(cx, d.get("angle").num(), d.get("radius").num());
                        let ((xp, yp), (x, y)) = (pos(prev)?, pos(data_point)?);
                        ((xp - x).powi(2) + (yp - y).powi(2)).sqrt() <= value.num()
                    }
                };
            }
            if !gap_pass && is_line {
                return Ok(());
            }
        } else {
            gap_pass = false;
        }

        let color1 = self.p.seek("color", &[pt.prev.map_or(datum, |p| &p.0)]);
        let color2 = seek("color");
        if !is_line {
            return self.draw_histogram(
                pt,
                &url,
                prev.map(|p| &p.1),
                gap_pass,
                gap_size,
                [color1, color2],
            );
        }
        let Some((datum_prev, prev)) = prev else {
            return Ok(());
        };
        self.draw_line_segment(pt, &url, datum_prev, prev, [color1, color2])
    }

    fn draw_line_segment(
        &self,
        pt: &Point,
        url: &V,
        datum_prev: &V,
        prev: &V,
        [color1, color2]: [V; 2],
    ) -> Result<()> {
        let cx = self.cx;
        let (datum, data_point) = (pt.datum, pt.data_point);
        let thickness = self.p.seek("thickness|stroke_thickness", &[datum]);
        let thickness = unit_strip(cx, &thickness, "p")?;
        let pos = |d: &V| getxypos(cx, d.get("angle").num(), d.get("radius").num());
        let (xp, yp) = pos(prev)?;
        let (x, y) = pos(data_point)?;
        let (xm, ym) = ((x + xp) / 2.0, (y + yp) / 2.0);

        let fill_color1 = self.p.seek("fill_color", &[datum_prev]);
        let fill_color2 = self.p.seek("fill_color", &[datum]);
        let mid = |d: &V| (d.get("start").num() + d.get("end").num()) / 2.0;
        let (start, end) = (mid(prev), mid(data_point));
        let (y0, y1) = (prev.get("radius").num(), data_point.get("radius").num());
        let svg = self.p.svg(datum);
        let reverse = pt.ideogram.get("reverse").truthy();
        let fill = |start: f64, end: f64, y0: f64, y1: f64, color: &V| {
            // The first radius belongs to the end with the smaller angle.
            let (y0, y1) = if reverse { (y1, y0) } else { (y0, y1) };
            slice(
                cx,
                Slice {
                    start: Some(start),
                    end: Some(end),
                    chr: pt.chr.clone(),
                    radius_from: pt.radius0.unwrap_or(0.0),
                    radius_to_y0: Some(y0),
                    radius_to_y1: Some(y1),
                    edgestroke: 0.into(),
                    edgecolor: color.clone(),
                    fillcolor: color.clone(),
                    attr: svg.clone(),
                    url: url.clone(),
                    ..Default::default()
                },
            )
        };
        let line = |x0: f64, y0: f64, x1: f64, y1: f64, color: &V, svg: &V| {
            draw_line(cx, [x0, y0, x1, y1], &thickness, color, svg)
        };

        if fill_color1.truthy() && fill_color2.truthy() {
            if fill_color1.str() != fill_color2.str() {
                line(xp, yp, xm, ym, &color1, &V::Undef)?;
                line(xm, ym, x, y, &color2, &V::Undef)?;
                let mid = (start + end) / 2.0;
                let ymid = (y1 + y0) / 2.0;
                fill(start, mid, y0, ymid, &fill_color1)?;
                fill(mid, end, ymid, y1, &fill_color2)?;
            } else {
                fill(start, end, y0, y1, &fill_color1)?;
            }
        } else if fill_color2.truthy() {
            fill(start, end, y0, y1, &fill_color2)?;
        }

        if color1.str() != color2.str() {
            line(xp, yp, xm, ym, &color1, &svg)?;
            line(xm, ym, x, y, &color2, &svg)
        } else {
            line(xp, yp, x, y, &color1, &V::Undef)
        }
    }

    /// `prev` is the previous bin on the same ideogram.
    fn draw_histogram(
        &self,
        pt: &Point,
        url: &V,
        prev: Option<&V>,
        gap_pass: bool,
        gap_size: Option<f64>,
        [color1, color2]: [V; 2],
    ) -> Result<()> {
        let cx = self.cx;
        let (datum, data_point) = (pt.datum, pt.data_point);
        let seek = |name| self.p.seek(name, &[datum]);
        let last_in_series = pt.next.as_ref().is_none_or(|n| {
            let i = n.get("ideogram_idx");
            !i.defined() || i.int() != pt.ideogram_idx
        });

        // present bin will be joined to previous one if
        // - previous bin exists, and
        //   - bin extension has not been explicitly defined to "no", or
        //   - previous bin end is within 1 bp of the current bin start
        let float = seek("float").truthy();
        let own = std::slice::from_ref(datum);
        let join_bins = if seek_parameter("stacked", own).truthy() || float {
            false
        } else if defined_and_zero(&seek("extend_bin")) {
            gap_size.is_some_and(|g| g <= 1.0)
        } else {
            gap_pass
        };
        // Change the base of the bin to radius associated with 'valuebase'
        let mut radius0 = pt.radius0;
        if float {
            let valuebase = seek_parameter("valuebase", own);
            if valuebase.defined() {
                (_, radius0, _) = check_value_limit(
                    &valuebase,
                    pt.r0,
                    pt.r1,
                    &self.orientation,
                    &self.plot_min,
                    &self.plot_max,
                    &self.track_type,
                    data_point,
                );
            }
        }
        let radius0 = radius0.unwrap_or(0.0);

        let fill_color = seek("fill_color");
        let pattern = seek("pattern");
        let fill_under = fill_color.truthy() && not_defined_or_one(&seek("fill_under"));
        let mut thickness = seek("thickness|stroke_thickness");
        if !seek("color").defined() {
            thickness = 0.into();
        }
        let stroke_type = seek("stroke_type").or("outline").str();
        let stroke = |t: &str| {
            if stroke_type == t || stroke_type == "both" {
                thickness.clone()
            } else {
                0.into()
            }
        };
        let (bin_stroke, outline_stroke) = (stroke("bin"), stroke("outline"));

        let start = data_point.get("start").num();
        let end = data_point.get("end").num();
        let radius = data_point.get("radius").num();
        let svg = self.p.svg(datum);

        // Outline of (part of) a bin.
        let outline = |start: f64, end: f64, from: f64, to: f64, color: &V| {
            slice(
                cx,
                Slice {
                    start: Some(start),
                    end: Some(end),
                    chr: pt.chr.clone(),
                    radius_from: from,
                    radius_to: to,
                    edgecolor: color.clone(),
                    edgestroke: outline_stroke.clone(),
                    attr: svg.clone(),
                    ..Default::default()
                },
            )
        };
        // The bin itself, from the floor to `to`.
        let bin = |start: f64, end: f64, to: f64, color: &V| {
            let (fillcolor, pattern) = if fill_under {
                (fill_color.clone(), pattern.clone())
            } else {
                Default::default()
            };
            slice(
                cx,
                Slice {
                    start: Some(start),
                    end: Some(end),
                    chr: pt.chr.clone(),
                    radius_from: radius0,
                    radius_to: to,
                    fillcolor,
                    pattern,
                    edgecolor: color.clone(),
                    edgestroke: bin_stroke.clone(),
                    attr: svg.clone(),
                    url: url.clone(),
                    ..Default::default()
                },
            )
        };

        let prev = prev.map(|p| (p.get("end").num(), p.get("radius").num()));
        let Some((prev_end, prev_radius)) = prev.filter(|_| join_bins) else {
            // bins are not joined
            if fill_under || bin_stroke.truthy() {
                bin(start, end, radius, &color2)?;
            }
            if outline_stroke.truthy() {
                // draw drop end of previous bin
                if let Some((prev_end, prev_radius)) = prev {
                    outline(prev_end, prev_end, prev_radius, radius0, &color1)?;
                }
                // draw drop end of current bin, if last on ideogram
                if last_in_series {
                    outline(end, end, radius, radius0, &color2)?;
                }
                // draw drop start of current bin
                outline(start, start, radius, radius0, &color2)?;
                // draw roof of current bin
                outline(start, end, radius, radius, &color2)?;
            }
            return Ok(());
        };

        // bins are joined
        let pos_start = if prev_end == start - 1.0 {
            start
        } else {
            (prev_end + start) / 2.0
        };
        if fill_under {
            if prev_end != pos_start - 1.0 {
                bin(prev_end, pos_start, prev_radius, &color1)?;
            }
            bin(pos_start, end, radius, &color2)?;
        } else if bin_stroke.truthy() {
            if prev_end != pos_start {
                bin(prev_end, pos_start, prev_radius, &color1)?;
            }
            bin(pos_start, end, radius, &color2)?;
        }
        if outline_stroke.truthy() {
            if prev_end != pos_start {
                outline(prev_end, pos_start, prev_radius, prev_radius, &color1)?;
            }
            let join =
                |from: f64, to: f64, color: &V| outline(pos_start, pos_start, from, to, color);
            if !match_string(&color1, &color2.str()) {
                let (r_min, r_max, join_color) =
                    if (prev_radius - radius0).abs() < (radius - radius0).abs() {
                        (prev_radius, radius, &color2)
                    } else {
                        (radius, prev_radius, &color1)
                    };
                if (r_min < radius0 && r_max > radius0) || (r_max < radius0 && r_min > radius0) {
                    join(prev_radius, radius0, &color1)?;
                    join(radius0, radius, &color2)?;
                } else {
                    join(r_min, r_max, join_color)?;
                }
            } else {
                join(prev_radius, radius, &color2)?;
            }
            outline(pos_start, end, radius, radius, &color2)?;
        }

        // draw drop end of the last bin on the ideogram
        if last_in_series {
            outline(end, end, radius, radius0, &color2)?;
        }
        Ok(())
    }

    fn draw_tile(&mut self, pt: &Point) -> Result<()> {
        let cx = self.cx;
        let (p, datum, data_point) = (&self.p, pt.datum, pt.data_point);
        let seek = |name| p.seek(name, &[data_point, datum]);
        let own = [data_point.clone(), datum.clone()];
        let set = make_set(cx, &data_point.get("start"), &data_point.get("end"), false);
        let Some((start, end)) = set.ok().and_then(|s| Some((s.min()?, s.max()?))) else {
            printinfo(cx, &["error - badtileset".into(), datum.get("pos")]);
            return Ok(());
        };

        let value = pt.value.num();
        let mut color = seek_parameter("color", &own);
        if !color.defined() {
            color = map_value(&self.legend_color, value);
        }
        let mut pattern = seek_parameter("pattern", &own);
        if !pattern.defined() {
            pattern = map_value(&self.legend_pattern, value);
        }
        let mut markup = p.get("layers_overflow_color").truthy();

        let lo = (start as f64 - self.margin) as i64;
        let hi = (end as f64 + self.margin) as i64;
        if lo > hi {
            return Err(fatal_error(
                cx,
                "data",
                "malformed_span",
                &[lo.into(), hi.into()],
            ));
        }
        let layers = self.tilelayers.entry(pt.ideogram_idx).or_default();
        let mut freelayer = layers.first_free(lo, hi);

        let nlayers = p.get("layers");
        let layer_param = p.get("layer");
        let overflow = p.get("layers_overflow").str();
        let t = unit_strip(cx, &seek("thickness"), "p")?.num();
        let st = unit_strip(cx, &seek("stroke_thickness"), "p")?;
        let padding = unit_strip(cx, &seek("padding"), "p")?.num();
        let off = seek("offset").num();

        // `TILEPLACE`; a tile whose layer is outside of the track gets a second chance.
        let radius = loop {
            // force the layer based on "layer" parameter value
            if layer_param.truthy() {
                let layer = seek_parameter(&layer_param.str(), &own).int();
                let layer = if layer < 0 {
                    layer.saturating_add(layers.len as i64)
                } else {
                    layer
                };
                if (0..layers.len as i64).contains(&layer) {
                    freelayer = Some(layer as usize);
                }
            }
            if freelayer.is_none() {
                match overflow.as_str() {
                    // not plotting this data point
                    "hide" => return Ok(()),
                    "collapse" => {}
                    _ => layers.len += 1,
                }
                freelayer = Some(if overflow == "collapse" {
                    0
                } else {
                    layers.len - 1
                });
                if markup {
                    color = seek("layers_overflow_color");
                }
            }
            let idx = freelayer.unwrap_or(0);
            if idx as f64 >= nlayers.num() && markup {
                color = seek("layers_overflow_color");
            }
            if idx >= layers.len {
                return Err(Error::other("layers", "The tile track has no layers"));
            }
            layers.used.entry(idx).or_default().add(lo, hi);

            let radius = tile_radius(
                &self.orientation,
                pt.r0,
                pt.r1,
                idx,
                nlayers.int(),
                t,
                padding,
                off,
            );
            if !(radius < pt.r0 || radius > pt.r1) {
                break radius;
            }
            if overflow != "collapse" {
                // not plotting this data point
                return Ok(());
            }
            freelayer = Some(0);
            color = p.seek("layers_overflow_color", &[datum]).or("red");
            markup = true;
            if data_point.get("seen").truthy() {
                return Ok(());
            }
            data_point.set("seen", 1);
        };

        if debug_or_group(cx, "tile") {
            self.report_color("tile", &pt.value, &color, &pattern);
        }
        slice(
            cx,
            Slice {
                start: Some(start as f64),
                end: Some(end as f64),
                chr: pt.chr.clone(),
                radius_from: radius,
                radius_to: radius + self.orientation_direction * t,
                edgecolor: seek("stroke_color"),
                edgestroke: st,
                url: self.url(pt)?,
                attr: p.svg(datum),
                fillcolor: color,
                // Upstream does not draw it (CIRCOS-B080)
                pattern,
                ..Default::default()
            },
        )
    }

    fn report_color(&self, group: &str, value: &V, color: &V, pattern: &V) {
        let rgb = rgb_color(self.cx, color).map(|c| c.map(|x| x.to_string()).join(" "));
        dbg_group!(
            self.cx,
            group,
            group,
            value,
            "min",
            &self.plot_min,
            "max",
            &self.plot_max,
            "color",
            color,
            "rgb",
            rgb.ok(),
            "pattern",
            pattern
        );
    }

    fn draw_heatmap(&self, pt: &Point) -> Result<()> {
        let cx = self.cx;
        let (p, datum, data_point) = (&self.p, pt.datum, pt.data_point);
        let seek = |name| p.seek(name, &[data_point, datum]);
        let own = [data_point.clone(), datum.clone()];
        let value = pt.value.num();
        let mut color = seek_parameter("color", &own);
        if !color.defined() {
            color = map_value(&self.legend_color, value);
        }
        let mut pattern = seek_parameter("pattern", &own);
        if !pattern.defined() {
            pattern = map_value(&self.legend_pattern, value);
        }
        if debug_or_group(cx, "heatmap") {
            self.report_color("heatmap", &pt.value, &color, &pattern);
        }
        let mut url = seek("url");
        if url.defined() {
            let mut path = vec![V::hash_of([("color", color.clone())])];
            path.extend(p.with(&[data_point, datum]));
            url = format_url(cx, &url, &path)?;
        }
        let min_size = seek("min_size");
        if min_size.truthy() {
            let (start, end) = (data_point.get("start").num(), data_point.get("end").num());
            let size = end - start;
            if size < min_size.num() {
                let grow = ((min_size.num() - size) / 2.0).trunc();
                let set = pt.ideogram.get("set").span().unwrap_or_default();
                let limit = |x: Option<i64>| x.unwrap_or(0) as f64;
                data_point.set("start", limit(set.min()).max(start - grow));
                data_point.set("end", limit(set.max()).min(end + grow));
            }
        }
        slice(
            cx,
            Slice {
                start: data_point.get("start").opt_num(),
                end: data_point.get("end").opt_num(),
                chr: pt.chr.clone(),
                radius_from: pt.r0,
                radius_to: pt.r1,
                edgecolor: seek("stroke_color").or(&color),
                edgestroke: seek("stroke_thickness"),
                attr: p.svg(datum),
                url,
                fillcolor: color,
                pattern,
                ..Default::default()
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn value_limits_match_perl() {
        // Circos::check_value_limit with r0=100, r1=200
        let u = V::Undef;
        let n = |x: f64| V::from(x);
        let show = |x: Option<f64>| x.map_or("-".into(), crate::perl::fmt_num);
        for (value, orientation, min, max, expected) in [
            (n(5.0), "out", n(0.0), n(10.0), "100 150 0 5"),
            (n(12.0), "out", n(0.0), n(10.0), "100 200 1 10"),
            (n(12.0), "in", n(2.0), n(10.0), "200 100 1 10"),
            (n(-3.0), "in", n(-10.0), n(-2.0), "100 112.5 0 -3"),
            (
                n(-3.0),
                "",
                n(-10.0),
                n(5.0),
                "166.666666666667 146.666666666667 0 -3",
            ),
            (n(4.0), "out", n(3.0), n(3.0), "200 200 1 3"),
            (n(4.0), "in", u.clone(), n(3.0), "200 100 1 3"),
            (n(4.0), "out", n(1.0), u.clone(), "200 -200 0 4"),
            ("abc".into(), "out", n(-1.0), n(1.0), "150 150 0 abc"),
            (u.clone(), "out", n(0.0), n(1.0), "- - 0 "),
            (n(1.0), "out", u.clone(), u.clone(), "- - 0 1"),
        ] {
            let d = V::hash_of([("value", value.clone())]);
            let o = V::from(orientation);
            let r = check_value_limit(&value, 100.0, 200.0, &o, &min, &max, "line", &d);
            let got = format!(
                "{} {} {} {}",
                show(r.0),
                show(r.1),
                i32::from(r.2),
                d.get("value").str()
            );
            assert_eq!(got, expected);
        }
    }

    #[test]
    fn empty_tile_layers_are_not_stored() {
        let mut l = TileLayers {
            len: 3,
            ..Default::default()
        };
        assert_eq!(l.first_free(1, 5), Some(0));
        l.used.entry(1).or_default().add(1, 5);
        assert_eq!(l.first_free(1, 5), Some(0));
        l.used.entry(0).or_default().add(1, 5);
        assert_eq!(l.first_free(1, 5), Some(2));
        assert_eq!(l.first_free(6, 7), Some(0));
        l.used.entry(2).or_default().add(1, 5);
        assert_eq!(l.first_free(1, 5), None);
    }

    #[test]
    fn tile_layers_keep_disjoint_runs() {
        let mut l = TileLayer::default();
        for (lo, hi) in [(10, 20), (40, 50), (30, 35), (1, 2)] {
            assert!(l.is_free(lo, hi));
            l.add(lo, hi);
        }
        assert!(!l.is_free(20, 25) && !l.is_free(5, 10) && !l.is_free(0, 100));
        assert!(l.is_free(21, 29) && l.is_free(3, 9) && l.is_free(51, 60));
        l.add(15, 41);
        assert_eq!(l.runs, [(1, 2), (10, 50)]);
    }

    #[test]
    fn glyphs() {
        let n = |g: &str| glyph_points(g, 0.0, 0.0, 1.0).map(|p| p.len());
        for (g, sides) in [
            ("ngon", 5),
            ("ngon7", 7),
            ("12gon", 12),
            ("polygon", 5),
            ("gonzo", 0),
        ] {
            assert_eq!(n(g), Ok(sides), "{g}");
        }
        assert!(n("ngon999999999999").is_err());
    }

    #[test]
    fn numbers_have_a_total_order() {
        let mut x = [f64::NAN, 1.0, -0.0, f64::NAN, 0.0, -1.0];
        x.sort_by(|a, b| cmp_num(*a, *b));
        assert_eq!(x[..4], [-1.0, 0.0, 0.0, 1.0]);
    }
}
