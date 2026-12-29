//! Circos.pm: draw_ticks, process_tick_structure and the ideogram filters of tick blocks.
use super::ctx::Ctx;
use super::debug::dbg_group;
use super::error::{Error, Result, fatal_error};
use super::text::DrawText;
use super::{constants::DEG2RAD, draw, font, geometry, layout, svg, text, unit, url, utils};
use crate::perl::num::cmp_num;
use crate::perl::{IntSpan, V, fmt_num, sprintf, str_to_num};
use smol_str::SmolStr;
use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;
use std::sync::LazyLock;
use utils::{match_string, seek_parameter};

/// Most tick positions generated on one ideogram. Upstream loops forever, or until memory is
/// exhausted, when the spacing is too small.
const MAX_POSITIONS: usize = 1_000_000;

/// Longest number accepted by [`Dec::parse`], and its largest decimal exponent.
const MAX_DIGITS: usize = 400;

/// Signed decimal number `±0.d1d2d3... * 10^k`, stored as digits and exponent of the last digit.
/// Does what upstream needs from `Math::BigFloat`: relative tick positions are exact, and `%s`
/// labels show all their digits.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Dec {
    neg: bool,
    /// Decimal digits, most significant first, without leading or trailing zeros. Empty is 0.
    m: Vec<u8>,
    e: i32,
}

fn mag_cmp(a: &[u8], b: &[u8]) -> Ordering {
    a.len().cmp(&b.len()).then_with(|| a.cmp(b))
}

/// `a -= b` for `a >= b`; `a` keeps its length.
fn mag_sub(a: &mut [u8], b: &[u8]) {
    let mut borrow = 0;
    let n = a.len();
    for i in 0..n {
        let y = borrow + if i < b.len() { b[b.len() - 1 - i] } else { 0 };
        let x = &mut a[n - 1 - i];
        if *x < y {
            *x += 10 - y;
            borrow = 1;
        } else {
            *x -= y;
            borrow = 0;
        }
    }
}

/// Quotient and remainder of digit strings; `b` is not zero.
fn mag_divrem(a: &[u8], b: &[u8]) -> (Vec<u8>, Vec<u8>) {
    let mut q = Vec::with_capacity(a.len());
    let mut r: Vec<u8> = Vec::with_capacity(b.len() + 1);
    for &d in a {
        if !(r.is_empty() && d == 0) {
            r.push(d);
        }
        let mut k = 0;
        while mag_cmp(&r, b) != Ordering::Less {
            mag_sub(&mut r, b);
            let z = r.iter().take_while(|&&x| x == 0).count();
            r.drain(..z);
            k += 1;
        }
        q.push(k);
    }
    (q, r)
}

impl Dec {
    fn new(neg: bool, mut m: Vec<u8>, mut e: i32) -> Dec {
        while m.last() == Some(&0) {
            m.pop();
            e += 1;
        }
        let z = m.iter().take_while(|&&x| x == 0).count();
        m.drain(..z);
        if m.is_empty() {
            return Dec {
                neg: false,
                m,
                e: 0,
            };
        }
        Dec { neg, m, e }
    }

    fn parse(s: &str) -> Option<Dec> {
        static RX: LazyLock<regex::Regex> = LazyLock::new(|| {
            regex::Regex::new(r"^\s*([+-]?)([0-9]*)(?:\.([0-9]*))?(?:[eE]([+-]?[0-9]{1,4}))?\s*$")
                .expect("valid pattern")
        });
        let c = RX.captures(s)?;
        let part = |i| c.get(i).map_or("", |m| m.as_str());
        let (int, frac) = (part(2), part(3));
        let n = int.len() + frac.len();
        let e: i32 = if part(4).is_empty() {
            0
        } else {
            part(4).parse().ok()?
        };
        if n == 0 || n > MAX_DIGITS || e.unsigned_abs() as usize > MAX_DIGITS {
            return None;
        }
        let m = int.bytes().chain(frac.bytes()).map(|b| b - b'0').collect();
        Some(Dec::new(part(1) == "-", m, e - frac.len() as i32))
    }
    /// The decimal that Perl prints for `x`.
    fn from_f64(x: f64) -> Option<Dec> {
        Dec::parse(&fmt_num(x))
    }
    fn is_zero(&self) -> bool {
        self.m.is_empty()
    }
    /// Digits when the exponent is lowered to `e`.
    fn digits_at(&self, e: i32) -> Vec<u8> {
        let mut m = self.m.clone();
        if !m.is_empty() {
            m.resize(m.len() + (self.e - e).max(0) as usize, 0);
        }
        m
    }
    fn add(&self, o: &Dec) -> Dec {
        let e = self.e.min(o.e);
        let (mut a, mut b) = (self.digits_at(e), o.digits_at(e));
        let mut neg = self.neg;
        if mag_cmp(&a, &b) == Ordering::Less {
            std::mem::swap(&mut a, &mut b);
            neg = o.neg;
        }
        if self.neg != o.neg {
            mag_sub(&mut a, &b);
            return Dec::new(neg, a, e);
        }
        let mut carry = 0;
        let mut out = Vec::with_capacity(a.len() + 1);
        for i in 0..a.len() {
            let y = if i < b.len() { b[b.len() - 1 - i] } else { 0 };
            let s = a[a.len() - 1 - i] + y + carry;
            out.push(s % 10);
            carry = s / 10;
        }
        out.push(carry);
        out.reverse();
        Dec::new(neg, out, e)
    }
    fn mul(&self, o: &Dec) -> Dec {
        let mut acc = vec![0u32; self.m.len() + o.m.len()];
        for (i, &x) in self.m.iter().enumerate() {
            for (j, &y) in o.m.iter().enumerate() {
                acc[i + j + 1] += u32::from(x) * u32::from(y);
            }
        }
        for i in (1..acc.len()).rev() {
            acc[i - 1] += acc[i] / 10;
            acc[i] %= 10;
        }
        let m = acc.into_iter().map(|d| d as u8).collect();
        Dec::new(self.neg != o.neg, m, self.e + o.e)
    }
    /// `bdiv` with the default `div_scale` of 40 digits; `None` for division by zero.
    fn div(&self, o: &Dec) -> Option<Dec> {
        const DIV_SCALE: usize = 40;
        if o.is_zero() {
            return None;
        }
        let (lx, ly) = (self.m.len(), o.m.len());
        let scale = (DIV_SCALE + 4).max(lx).max(ly) + ly.saturating_sub(lx);
        let mut a = self.m.clone();
        a.resize(lx + scale, 0);
        let (q, _) = mag_divrem(&a, &o.m);
        let mut d = Dec::new(self.neg != o.neg, q, self.e - o.e - scale as i32);
        if d.m.len() > DIV_SCALE {
            // Round half to even, looking only at the digits computed.
            let half = d.m[DIV_SCALE..].iter().enumerate();
            let up = half
                .map(|(i, x)| x.cmp(if i == 0 { &5 } else { &0 }))
                .find(|c| *c != Ordering::Equal)
                .unwrap_or(if d.m[DIV_SCALE - 1] % 2 == 1 {
                    Ordering::Greater
                } else {
                    Ordering::Less
                });
            let e = d.e + (d.m.len() - DIV_SCALE) as i32;
            d.m.truncate(DIV_SCALE);
            let ulp = Dec::new(d.neg, vec![u8::from(up == Ordering::Greater)], e);
            d = Dec::new(d.neg, d.m, e).add(&ulp);
        }
        Some(d)
    }
    /// Remainder with the sign of `o`; `None` for division by zero.
    fn rem(&self, o: &Dec) -> Option<Dec> {
        if o.is_zero() {
            return None;
        }
        let e = self.e.min(o.e);
        let (_, r) = mag_divrem(&self.digits_at(e), &o.digits_at(e));
        let r = Dec::new(o.neg, r, e);
        Some(if self.neg != o.neg && !r.is_zero() {
            o.add(&Dec { neg: !o.neg, ..r })
        } else {
            r
        })
    }
    fn cmp(&self, o: &Dec) -> Ordering {
        let d = self.add(&Dec {
            neg: !o.neg,
            ..o.clone()
        });
        match (d.is_zero(), d.neg) {
            (true, _) => Ordering::Equal,
            (_, true) => Ordering::Less,
            _ => Ordering::Greater,
        }
    }
    /// `bstr`: never in exponent notation.
    fn bstr(&self) -> String {
        if self.is_zero() {
            return "0".into();
        }
        let mut s = String::new();
        if self.neg {
            s.push('-');
        }
        let digits = |m: &[u8]| m.iter().map(|d| char::from(b'0' + d)).collect::<String>();
        let point = self.m.len() as i32 + self.e;
        if self.e >= 0 {
            s += &digits(&self.m);
            s.extend(std::iter::repeat_n('0', self.e as usize));
        } else if point <= 0 {
            s += "0.";
            s.extend(std::iter::repeat_n('0', -point as usize));
            s += &digits(&self.m);
        } else {
            let (a, b) = self.m.split_at(point as usize);
            s += &digits(a);
            s.push('.');
            s += &digits(b);
        }
        s
    }
}

/// Perl `%`: integer modulus with the sign of the right operand; `None` for modulus zero.
fn perl_mod(l: f64, r: f64) -> Option<f64> {
    let (l, r) = (l.trunc(), r.trunc());
    if r == 0.0 || !l.is_finite() || r.is_nan() {
        return None;
    }
    let m = l.abs() % r.abs();
    let m = if (l < 0.0) != (r < 0.0) && m != 0.0 {
        r.abs() - m
    } else {
        m
    };
    Some(if r < 0.0 { -m } else { m })
}

/// Tick position: exact for relative ticks (`Math::BigFloat` upstream), else a plain number.
#[derive(Clone)]
enum Pos {
    Num(f64),
    Big(Dec),
}

impl Pos {
    fn v(&self) -> V {
        match self {
            Pos::Num(x) => V::Num(*x),
            Pos::Big(d) => V::from(d.bstr()),
        }
    }
    fn mul(&self, x: f64) -> Pos {
        match self {
            Pos::Num(p) => Pos::Num(p * x),
            Pos::Big(d) => Dec::from_f64(x).map_or(Pos::Num(f64::NAN), |x| Pos::Big(d.mul(&x))),
        }
    }
    fn sub(&self, x: f64) -> Pos {
        match self {
            Pos::Num(p) => Pos::Num(p - x),
            Pos::Big(d) => Dec::from_f64(-x).map_or(Pos::Num(f64::NAN), |x| Pos::Big(d.add(&x))),
        }
    }
    /// Zero if the divisor is, which happens for ideograms of one base.
    fn div(&self, x: f64) -> Pos {
        match self {
            _ if x == 0.0 => Pos::Num(0.0),
            Pos::Num(p) => Pos::Num(p / x),
            Pos::Big(d) => Dec::from_f64(x)
                .and_then(|x| d.div(&x))
                .map_or(Pos::Num(f64::NAN), Pos::Big),
        }
    }
    /// `$pos % $x`
    fn rem(&self, x: f64) -> Option<Pos> {
        match self {
            Pos::Num(p) => perl_mod(*p, x).map(Pos::Num),
            Pos::Big(d) => d.rem(&Dec::from_f64(x)?).map(Pos::Big),
        }
    }
}

/// `$set->member($x)`. A fraction belongs to the base that follows it, as in Set::IntSpan.
fn member(set: &IntSpan, x: f64) -> bool {
    x.is_finite() && set.member(x.ceil() as i64)
}

/// `Math::Round::nearest`
fn nearest(target: f64, x: f64) -> f64 {
    const HALF: f64 = 0.500_000_000_000_08;
    let t = target.abs();
    if x >= 0.0 {
        t * ((x + HALF * t) / t).trunc()
    } else {
        t * ((x - HALF * t) / t).ceil()
    }
}

fn bad_tick(message: String) -> Error {
    Error {
        category: "ticks".into(),
        id: "bad_tick".into(),
        message,
    }
}

/// Count one more position, failing when there are too many.
fn count_position(cx: &Ctx, spacing: &V, chr: &str) -> Result<()> {
    let n = cx.tick_positions.get() + 1;
    cx.tick_positions.set(n);
    if n > MAX_POSITIONS {
        return Err(Error {
            category: "ticks".into(),
            id: "too_many".into(),
            message: format!(
                "Tick spacing [{}] gives more than {MAX_POSITIONS} ticks, counted up to ideogram [{chr}]. Make sure that the chromosomes_units parameter is set.",
                spacing.str()
            ),
        });
    }
    Ok(())
}

fn ideogram_set(ideogram: &V) -> Result<(Rc<IntSpan>, f64, f64)> {
    let set = ideogram.get("set").span();
    match set.map(|s| (s.min(), s.max(), s)) {
        Some((Some(min), Some(max), s)) => Ok((s, min as f64, max as f64)),
        _ => Err(Error::other(
            "ideogram_set",
            format!("ideogram [{}] has no extent", ideogram.get("chr").str()),
        )),
    }
}

/// Settings of the labels of one tick block.
struct LabelStyle {
    multiplier: f64,
    rmultiplier: f64,
    modulus: Option<f64>,
    relative: bool,
    rdivisor_ideogram: bool,
    format: SmolStr,
    thousands_sep: bool,
    suffix: SmolStr,
    prefix: SmolStr,
    label: V,
    fontkey: SmolStr,
    fontfile: String,
    size: f64,
    offset: f64,
    separation: V,
    is_parallel: V,
    is_rotated: bool,
    color: V,
}

struct Label {
    style: Rc<LabelStyle>,
    text: V,
    radius: f64,
    start_a: f64,
    end_a: f64,
    do_not_draw: bool,
}

/// Element of `@ticks`
struct Tick {
    /// Index of its <tick> block
    block: usize,
    tickdata: V,
    do_not_draw: f64,
    r0: f64,
    r1: f64,
    a: f64,
    pos: V,
    coordinates: [f64; 4],
    grid: Option<[f64; 4]>,
    label: Option<Label>,
}

fn label_style(cx: &Ctx, tickdata: &V, ideogram: &V, size: f64) -> Result<LabelStyle> {
    let conf_ticks = cx.conf.get("ticks");
    let path = [tickdata.clone(), conf_ticks.clone()];
    let seek = |name: &str| seek_parameter(name, &path);

    let multiplier = match seek("multiplier|label_multiplier") {
        V::Undef => V::Undef,
        m => unit::parse_suffixed_number(cx, &m.str())?,
    };
    let multiplier = unit::unit_parse(cx, &multiplier.or(1.0), None, None, None)?;
    let rmultiplier = match seek("rmultiplier|label_rmultiplier") {
        V::Undef => 0.0,
        m => unit::unit_parse(cx, &m, None, None, None)?,
    };
    let modulus = match seek("mod") {
        V::Undef => None,
        m => Some(unit::unit_parse(cx, &m, None, None, None)?),
    };

    let fontkey = seek("tick_label_font")
        .or(seek("label_font"))
        .or(cx.conf.get("default_font"))
        .or("default")
        .str();
    let fontfile = cx.conf.path(&["fonts", &fontkey]);
    if !fontfile.truthy() {
        return Err(fatal_error(
            cx,
            "font",
            "no_def",
            &[(&fontkey).into(), "tick font file".into()],
        ));
    }
    let fontfile = utils::locate_file(cx, &fontfile.str(), "tick font file")?;
    let label_size = unit::unit_validate(
        cx,
        &seek("label_size"),
        "ticks/tick/label_size",
        &["p", "r", "n"],
    )?;
    let label_size = unit::unit_convert(cx, &label_size, "p", &[("rp", size)])?;

    let mut offset = 0.0;
    for from in [&conf_ticks, tickdata] {
        let o = seek_parameter("label_offset", std::slice::from_ref(from));
        if o.truthy() {
            offset += unit::unit_parse(cx, &o, Some(ideogram), None, Some(size))?;
        }
    }
    Ok(LabelStyle {
        multiplier,
        rmultiplier: if rmultiplier == 0.0 { 1.0 } else { rmultiplier },
        modulus,
        relative: seek("label_relative").truthy(),
        rdivisor_ideogram: match_string(&seek("rdivisor|label_rdivisor"), "ideogram"),
        format: seek("format").or("%s").str(),
        thousands_sep: seek("thousands_sep|thousands_separator").truthy(),
        suffix: seek("suffix").str(),
        prefix: seek("prefix").str(),
        label: seek_parameter("label", std::slice::from_ref(tickdata)),
        fontkey,
        fontfile,
        size: label_size,
        offset,
        separation: seek("label_separation"),
        is_parallel: seek("label_parallel"),
        is_rotated: utils::not_defined_or_one(&seek("label_rotated")),
        color: seek("tick_label_color|label_color|color"),
    })
}

/// Label of the tick at `pos`.
fn label_text(style: &LabelStyle, pos: &Pos, ideogram: &V) -> Result<V> {
    if style.label.defined() {
        return Ok(style.label.clone());
    }
    let value = if let Some(m) = style.modulus {
        let r = pos
            .rem(m)
            .ok_or_else(|| bad_tick(format!("Tick label mod [{}] is not valid.", fmt_num(m))))?;
        if style.relative {
            r.div(m).mul(style.rmultiplier)
        } else {
            r.mul(style.multiplier)
        }
    } else if style.relative {
        // 1 is subtracted so that the last base is at 1.
        let relative = if style.rdivisor_ideogram {
            let (set, min, _) = ideogram_set(ideogram)?;
            pos.sub(min).div(set.cardinality() as f64 - 1.0)
        } else {
            pos.div(ideogram.get("chrlength").num() - 1.0)
        };
        relative.mul(style.rmultiplier)
    } else {
        pos.mul(style.multiplier)
    };
    let mut s = sprintf(&style.format, &[value.v()]);
    if style.thousands_sep {
        s = utils::add_thousands_separator(&s);
    }
    Ok(format!("{}{s}{}", style.prefix, style.suffix).into())
}

/// Draw ticks, their labels and grids, and register their image map areas.
pub(crate) fn draw_ticks(cx: &Ctx, ideogram: &V) -> Result<()> {
    let chr = ideogram.get("chr").str();
    let conf_ticks = cx.conf.get("ticks");
    if conf_ticks.defined() && !conf_ticks.is_hash() {
        return Err(bad_tick(
            "The configuration must have a single <ticks> block.".into(),
        ));
    }

    let mut requested_ticks = utils::make_list(&conf_ticks.get("tick"));
    if requested_ticks.len() as f64 > cx.conf.get("max_ticks").num() {
        return Err(fatal_error(
            cx,
            "ticks",
            "too_many",
            &[requested_ticks.len().into(), (&chr).into()],
        ));
    }

    // Ticks are drawn on each ideogram unless chromosomes_display_default=no, and can be shown
    // or suppressed with chromosomes=hs1;-hs2:10-20, in <ticks> and in each <tick>.
    for tick in &requested_ticks {
        if !tick.is_hash() {
            return Err(bad_tick(format!(
                "Expected a <tick> block, but found the value [{}].",
                tick.str()
            )));
        }
        if tick.get("_ideogram").defined() {
            continue;
        }
        let show_default = seek_parameter(
            "chromosomes_display_default",
            &[tick.clone(), conf_ticks.clone()],
        );
        let filters = [&conf_ticks, tick].map(|from| {
            parse_ideogram_filter(
                cx,
                &seek_parameter("chromosomes", std::slice::from_ref(from)),
            )
        });
        let [a, b] = filters;
        tick.set(
            "_ideogram",
            V::hash_of([
                (
                    "show_default",
                    utils::not_defined_or_one(&show_default).into(),
                ),
                ("filter", merge_ideogram_filters(&[a?, b?])),
            ]),
        );
    }

    for tick in &mut requested_ticks {
        if show_element(tick) {
            *tick = process_tick_structure(cx, tick, ideogram)?;
        }
    }

    // Whether ticks have been drawn at a given radius and position.
    let mut pos_ticked: HashMap<(SmolStr, SmolStr), HashMap<SmolStr, u32>> = HashMap::new();

    let mut max_tick_length = V::Undef;
    for tick in &requested_ticks {
        let size = unit::unit_strip(cx, &tick.get("size"), "p")?;
        if size.truthy() && (!max_tick_length.defined() || size.num() > max_tick_length.num()) {
            max_tick_length = size;
        }
    }
    cx.dims
        .set_path(&["tick", "max_tick_length"], max_tick_length);

    let mut ticks: Vec<Tick> = Vec::new();
    let mut tick_groups: BTreeMap<(SmolStr, SmolStr), Vec<usize>> = BTreeMap::new();

    let mut by_spacing = Vec::with_capacity(requested_ticks.len());
    for tick in &requested_ticks {
        let spacing = unit::unit_strip(cx, &tick.get("spacing").or(0.0), "ticks/tick/spacing")?;
        by_spacing.push((spacing.num(), tick));
    }
    by_spacing.sort_by(|a, b| cmp_num(b.0, a.0));

    let (set, set_min, set_max) = ideogram_set(ideogram)?;
    let tag = ideogram.get("tag").str();
    let thickness = ideogram.get("thickness").opt_num();
    let mut edge_angles = None;

    for (block, (_, tickdata)) in by_spacing.into_iter().enumerate() {
        if !show_element(tickdata) {
            continue;
        }
        let show_default = tickdata.path(&["_ideogram", "show_default"]).truthy();
        let filter = tickdata.path(&["_ideogram", "filter"]);
        let hidden = if show_default {
            filter
                .path(&[&chr, "hide"])
                .span()
                .is_some_and(|h| h.cardinality() < 1)
        } else {
            !filter.get(&chr).truthy()
        };
        if hidden {
            dbg_group!(cx, "tick", "skipping", &chr, tickdata.get("spacing"));
            continue;
        }
        let hide_set = filter.path(&[&tag, "hide"]).span();
        let show_set = filter.path(&[&tag, "combined"]).span();

        let path = [tickdata.clone(), conf_ticks.clone()];
        let path_conf = [tickdata.clone(), conf_ticks.clone(), cx.conf.clone()];
        let seek = |name: &str| seek_parameter(name, &path);
        let spacing = tickdata.get("spacing");
        let spacing_type = seek("spacing_type");
        let is_relative = match_string(&spacing_type, "relative");
        let force_display = seek("force_display").truthy();
        let tick_separation = seek("tick_separation");
        let min_distance_to_edge = seek("min_distance_to_edge");
        let orientation_in = match_string(&seek("orientation"), "in");
        let show_label = cx.conf.get("show_tick_labels").truthy() && seek("show_label").truthy();
        let show_grid = cx.conf.get("show_grid").truthy() && seek("grid").truthy();

        for tick_radius in tickdata.get("_radius").list() {
            let radius_key = tick_radius.str();
            let tick_radius = tick_radius.num();
            dbg_group!(
                cx,
                "tick",
                "drawing ticks",
                &chr,
                "radius",
                tick_radius,
                "type",
                tickdata.get("spacing_type").or("absolute"),
                "spacing",
                &spacing
            );

            let mut mb_pos: Vec<Pos> = Vec::new();
            let dims_key: SmolStr;
            if seek("spacing").truthy() {
                dims_key = format!("{}:{radius_key}", spacing.str()).into();
                let step = spacing.num();
                if !(step.is_finite() && step > 0.0) {
                    return Err(bad_tick(format!(
                        "Tick spacing [{}] on ideogram [{chr}] is not a positive number.",
                        spacing.str()
                    )));
                }
                if is_relative {
                    let (start, end) = if match_string(&seek("rdivisor|label_rdivisor"), "ideogram")
                    {
                        (set_min, set_max + 1.0)
                    } else {
                        // Relative to the chromosome, whatever part of it is displayed.
                        (0.0, ideogram.get("chrlength").num() - 1.0)
                    };
                    let (Some(mut pos), Some(end), Some(step)) = (
                        Dec::from_f64(start),
                        Dec::from_f64(end),
                        Dec::parse(&spacing.str()),
                    ) else {
                        return Err(bad_tick(format!(
                            "Tick spacing [{}] on ideogram [{chr}] is not a number.",
                            spacing.str()
                        )));
                    };
                    while pos.cmp(&end) != Ordering::Greater {
                        count_position(cx, &spacing, &chr)?;
                        let next = pos.add(&step);
                        mb_pos.push(Pos::Big(pos));
                        pos = next;
                    }
                } else {
                    let mut pos = nearest(step, set_min);
                    let end = nearest(step, set_max);
                    while pos <= end {
                        count_position(cx, &spacing, &chr)?;
                        mb_pos.push(Pos::Num(pos));
                        pos += step;
                    }
                }
            } else {
                let position = tickdata.get("_position").list();
                dims_key = format!("{}:{radius_key}", join_str(&position)).into();
                for p in &position {
                    count_position(cx, &spacing, &chr)?;
                    mb_pos.push(match (is_relative, Dec::parse(&p.str())) {
                        (true, Some(d)) => Pos::Big(d),
                        _ => Pos::Num(p.num()),
                    });
                }
                mb_pos.sort_by(|a, b| cmp_num(a.v().num(), b.v().num()));
            }
            dbg_group!(cx, "tick", "spacing", &spacing, "positions", mb_pos.len());

            let dims = tickdata.path(&["_dims", &dims_key]);
            let size = dims.get("size").num();
            let min_label_distance_to_edge = dims.get("min_label_distance_to_edge").num();

            let ticked = pos_ticked
                .entry((radius_key.clone(), spacing_type.clone().or("default").str()))
                .or_default();
            let mut this_radius = None;
            let mut min_sep = None;
            let mut min_edge = None;
            let mut grid_radius = None;
            let mut style: Option<Rc<LabelStyle>> = None;

            for mb_pos in mb_pos {
                let pos = mb_pos.v();
                let p = pos.num();
                if !member(&set, p) {
                    continue;
                }
                // Normally a tick is not drawn over another one at the same radius and position
                // (10 Mb ticks do not cover 100 Mb ticks), unless force_display is set. Such a
                // tick still takes part in the image map.
                let mut do_not_draw = 0.0;
                if !force_display {
                    let n = ticked.entry(pos.str()).or_insert(0);
                    do_not_draw = f64::from(*n);
                    *n += 1;
                }

                let is_suppressed = if show_default {
                    hide_set.as_ref().is_some_and(|s| member(s, p))
                } else {
                    !show_set.as_ref().is_some_and(|s| member(s, p))
                };
                if is_suppressed {
                    continue;
                }

                let tick_angle = layout::getanglepos(cx, p, &chr)?;
                let this_tick_radius = match this_radius {
                    Some(r) => r,
                    None => {
                        let mut r = tick_radius;
                        for from in [tickdata, &conf_ticks] {
                            let o = from.get("offset").or(0.0);
                            r += unit::unit_parse(cx, &o, Some(ideogram), None, thickness)?;
                        }
                        *this_radius.insert(r)
                    }
                };

                if tick_separation.defined() && spacing.truthy() {
                    // Average distance between the ticks in the neighbourhood, to cope with
                    // local scale changes.
                    let step = spacing.num();
                    let mut angle = [None; 5];
                    for (i, a) in angle.iter_mut().enumerate() {
                        let x = p + step * (i as f64 - 2.0);
                        if member(&set, x) {
                            *a = Some(layout::getanglepos(cx, x, &chr)?);
                        }
                    }
                    let (mut sum, mut n) = (0.0, 0.0);
                    for w in angle.windows(2) {
                        if let [Some(a), Some(b)] = w {
                            sum += this_tick_radius * DEG2RAD * (a - b).abs();
                            n += 1.0;
                        }
                    }
                    let pix_sep = (n > 0.0).then(|| sum / n);
                    tickdata.set("pix_sep", pix_sep);
                    let min_sep = match min_sep {
                        Some(s) => s,
                        None => *min_sep.insert(pixels(
                            cx,
                            &tick_separation,
                            "ticks/tick/tick_separation",
                        )?),
                    };
                    if pix_sep.is_some_and(|s| s < min_sep) {
                        continue;
                    }
                }

                let (a_min, a_max) = match edge_angles {
                    Some(a) => a,
                    None => *edge_angles.insert((
                        layout::getanglepos(cx, set_min, &chr)?,
                        layout::getanglepos(cx, set_max, &chr)?,
                    )),
                };
                let edge_d_start = this_tick_radius * DEG2RAD * (tick_angle - a_min).abs();
                let edge_d_end = this_tick_radius * DEG2RAD * (tick_angle - a_max).abs();
                let edge_d_min = edge_d_start.min(edge_d_end).trunc();

                if min_distance_to_edge.truthy() {
                    let edge_d = match min_edge {
                        Some(e) => e,
                        None => *min_edge.insert(pixels(
                            cx,
                            &min_distance_to_edge,
                            "ticks/tick/min_distance_to_edge",
                        )?),
                    };
                    if edge_d_min < edge_d {
                        continue;
                    }
                }
                dbg_group!(
                    cx,
                    "tick",
                    &chr,
                    "tick_spacing",
                    &spacing,
                    "tick_radius",
                    this_tick_radius,
                    "tick_angle",
                    format!("{tick_angle:.1}"),
                    "d_edge",
                    edge_d_min,
                    "size",
                    size
                );

                let (r0, r1) = if orientation_in {
                    (this_tick_radius - size, this_tick_radius)
                } else {
                    (this_tick_radius, this_tick_radius + size)
                };
                let radial = |r0: f64, r1: f64| -> Result<[f64; 4]> {
                    let (x0, y0) = geometry::getxypos(cx, tick_angle, r0)?;
                    let (x1, y1) = geometry::getxypos(cx, tick_angle, r1)?;
                    Ok([x0, y0, x1, y1])
                };

                let mut tick = Tick {
                    block,
                    tickdata: tickdata.clone(),
                    do_not_draw,
                    r0,
                    r1,
                    a: tick_angle,
                    pos,
                    coordinates: radial(r0, r1)?,
                    grid: None,
                    label: None,
                };

                if show_label && edge_d_min >= min_label_distance_to_edge {
                    let style = match &style {
                        Some(s) => s.clone(),
                        None => style
                            .insert(Rc::new(label_style(cx, tickdata, ideogram, size)?))
                            .clone(),
                    };
                    let text = label_text(&style, &mb_pos, ideogram)?;
                    let (label_width, label_height) =
                        font::get_label_size(cx, &style.fontfile, style.size, &text.str())?;
                    let radius = if orientation_in {
                        r0 - style.offset - label_width
                    } else {
                        r1 + style.offset
                    };
                    dbg_group!(
                        cx,
                        "tick",
                        "ticklabel",
                        &text,
                        "tickpos",
                        &tick.pos,
                        "angle",
                        tick_angle,
                        "radius",
                        radius,
                        "size",
                        label_width,
                        label_height
                    );
                    tick.label = Some(Label {
                        style,
                        text,
                        radius,
                        start_a: tick_radius * tick_angle * DEG2RAD - label_height / 2.0,
                        end_a: tick_radius * tick_angle * DEG2RAD + label_height / 2.0,
                        do_not_draw: false,
                    });
                }

                if show_grid {
                    let (g0, g1) = match grid_radius {
                        Some(g) => g,
                        None => {
                            let edge = |name: &str| match seek_parameter(name, &path_conf) {
                                V::Undef => Err(fatal_error(
                                    cx,
                                    "configuration",
                                    "undefined_parameter",
                                    &[name.into(), "ticks".into()],
                                )),
                                r => unit::unit_parse(cx, &r, Some(ideogram), None, None),
                            };
                            *grid_radius.insert((edge("grid_start")?, edge("grid_end")?))
                        }
                    };
                    tick.grid = Some(radial(g0, g1)?);
                }
                if spacing.defined() {
                    tick_groups
                        .entry((spacing.str(), radius_key.clone()))
                        .or_default()
                        .push(ticks.len());
                }
                ticks.push(tick);
            }
        }
    }

    // Suppress the first and last label of each spacing group (skip_first_label,
    // skip_last_label) and labels that are too close to a neighbour (label_separation).
    for group in tick_groups.into_values() {
        let labelled: Vec<usize> = group
            .into_iter()
            .filter(|&i| ticks[i].label.is_some())
            .collect();
        let (Some(&first), Some(&last)) = (labelled.first(), labelled.last()) else {
            continue;
        };
        for (i, name) in [(first, "skip_first_label"), (last, "skip_last_label")] {
            if seek_parameter(name, &[ticks[i].tickdata.clone(), conf_ticks.clone()]).truthy()
                && let Some(l) = &mut ticks[i].label
            {
                l.do_not_draw = true;
            }
        }
        let sep = ticks[first]
            .label
            .as_ref()
            .map_or(V::Undef, |l| l.style.separation.clone());
        if !sep.truthy() {
            continue;
        }
        let sep = pixels(cx, &sep, "ticks/label_separation")?;
        if sep == 0.0 {
            continue;
        }
        let spans: Vec<(f64, f64)> = labelled
            .iter()
            .filter_map(|&i| ticks[i].label.as_ref().map(|l| (l.start_a, l.end_a)))
            .collect();
        let far = |a: Option<&(f64, f64)>, b: &(f64, f64)| {
            a.is_none_or(|a| utils::span_distance(b.0, b.1, a.0, a.1) >= sep)
        };
        for (k, &i) in labelled.iter().enumerate() {
            let prev = k.checked_sub(1).and_then(|k| spans.get(k));
            if !(far(prev, &spans[k]) && far(spans.get(k + 1), &spans[k]))
                && let Some(l) = &mut ticks[i].label
            {
                l.do_not_draw = true;
            }
        }
    }

    let mut tick_idx: Vec<usize> = (0..ticks.len()).collect();
    tick_idx.sort_by(|&a, &b| cmp_num(ticks[a].pos.num(), ticks[b].pos.num()));

    // Image map regions: ticks with a url, grouped by inner radius, spacing and block.
    let mut tick_idx_map: BTreeMap<(SmolStr, SmolStr, usize), Vec<usize>> = BTreeMap::new();
    for &i in &tick_idx {
        let tick = &ticks[i];
        if tick.tickdata.get("url").truthy() {
            tick_idx_map
                .entry((
                    fmt_num(tick.r0),
                    tick.tickdata.get("spacing").str(),
                    tick.block,
                ))
                .or_default()
                .push(i);
        }
    }
    let mut groups: Vec<_> = tick_idx_map.into_iter().collect();
    groups.sort_by(|((r1, s1, _), _), ((r2, s2, _), _)| {
        cmp_num(str_to_num(r1), str_to_num(r2)).then(cmp_num(str_to_num(s1), str_to_num(s2)))
    });
    for (_, group) in groups {
        for (k, &i) in group.iter().enumerate() {
            let tick = &ticks[i];
            let tickdata = &tick.tickdata;
            // Each area spans the interval from the previous tick. The first and last areas
            // extend to the ends of the ideogram.
            let mut pos_pairs: Vec<(V, V)> = Vec::new();
            match k.checked_sub(1).and_then(|k| group.get(k)) {
                Some(&prev) => pos_pairs.push((ticks[prev].pos.clone(), tick.pos.clone())),
                None if tick.pos.num() > set_min => {
                    pos_pairs.push((set_min.into(), tick.pos.clone()));
                }
                None => {}
            }
            if k + 1 == group.len() && tick.pos.num() < set_max {
                pos_pairs.push((tick.pos.clone(), set_max.into()));
            }
            for (start, end) in pos_pairs {
                let path = [tickdata.clone(), conf_ticks.clone()];
                let entry = V::hash_of([
                    ("do_not_draw", tick.do_not_draw.into()),
                    (
                        "skip_first_label",
                        seek_parameter("skip_first_label", &path),
                    ),
                    ("skip_last_label", seek_parameter("skip_last_label", &path)),
                    ("tickdata", tickdata.clone()),
                    ("color", V::Undef),
                    ("r0", tick.r0.into()),
                    ("r1", tick.r1.into()),
                    ("a", tick.a.into()),
                    ("pos", tick.pos.clone()),
                ]);
                let (from, to) = (start.num(), end.num());
                let range = V::hash_of([("start", start), ("end", end)]);
                let href = url::format_url(
                    cx,
                    &seek_parameter("url", &path),
                    &[ideogram.clone(), tickdata.clone(), entry, range],
                )?;
                let inner = tickdata.get("map_radius_inner");
                let r0 = if inner.truthy() {
                    unit::unit_parse(cx, &inner, Some(ideogram), None, None)?
                } else {
                    tick.r0
                };
                let outer = tickdata.get("map_radius_outer");
                let map_size = tickdata.get("map_size");
                let r1 = if outer.truthy() {
                    unit::unit_parse(cx, &outer, Some(ideogram), None, None)?
                } else if map_size.truthy() {
                    let s = unit::unit_validate(cx, &map_size, "ticks/tick/map_size", &["p"])?;
                    r0 + unit::unit_strip(cx, &s, "ticks/tick/map_size")?.num()
                } else {
                    tick.r1
                };
                draw::slice(
                    cx,
                    draw::Slice {
                        start: Some(from),
                        end: Some(to),
                        chr: chr.clone(),
                        radius_from: r0,
                        radius_to: r1,
                        url: href,
                        ..Default::default()
                    },
                )?;
            }
        }
    }

    let guides = cx
        .conf
        .path(&["guides", "object", "tick_label"])
        .or(cx.conf.path(&["guides", "object", "all"]));
    for &i in &tick_idx {
        let tick = &ticks[i];
        let tickdata = &tick.tickdata;
        if tick.do_not_draw != 0.0 {
            continue;
        }
        let path = [tickdata.clone(), conf_ticks.clone(), cx.conf.clone()];
        let color = seek_parameter("color", &path[..2]);
        let thickness = tickdata
            .path(&["_dims", &tickdata.get("dims_key").str(), "thickness"])
            .or(1.0);
        svg::draw_line(cx, tick.coordinates, &thickness, &color, &V::Undef)?;
        if let Some(grid) = tick.grid {
            svg::draw_line(
                cx,
                grid,
                &seek_parameter("grid_thickness", &path),
                &seek_parameter("grid_color", &path).or(color),
                &V::Undef,
            )?;
        }
        if let Some(label) = tick.label.as_ref().filter(|l| !l.do_not_draw) {
            text::draw_text(
                cx,
                &DrawText {
                    text: label.text.clone(),
                    font: (&label.style.fontkey).into(),
                    size: label.style.size.into(),
                    color: label.style.color.clone(),
                    angle: tick.a,
                    radius: label.radius,
                    is_rotated: label.style.is_rotated.into(),
                    is_parallel: label.style.is_parallel.clone(),
                    guides: guides.clone(),
                    ..Default::default()
                },
            )?;
        }
    }
    Ok(())
}

/// `unit_strip(unit_validate($value, $param, "p", "n"))`
fn pixels(cx: &Ctx, value: &V, param: &str) -> Result<f64> {
    let v = unit::unit_validate(cx, value, param, &["p", "n"])?;
    Ok(unit::unit_strip(cx, &v, param)?.num())
}

/// `join("", @list)`
fn join_str(list: &[V]) -> String {
    list.iter().map(|p| p.str().to_string()).collect()
}

/// Copy of a tick block with units resolved for `ideogram`. Sizes go to `$DIMS->{tick}`, keyed
/// by spacing (or positions) and radius.
fn process_tick_structure(cx: &Ctx, tick: &V, ideogram: &V) -> Result<V> {
    let tick = tick.deep_clone();
    let conf_ticks = cx.conf.get("ticks");
    let seek = |name: &str| seek_parameter(name, &[tick.clone(), conf_ticks.clone()]);
    let (set, min, max) = ideogram_set(ideogram)?;
    let decimal = |x: f64| Dec::from_f64(x).unwrap_or_else(|| Dec::new(false, Vec::new(), 0));

    // Not reused between ideograms, because the copy is made from the configuration.
    let processed = ideogram.get("idx").str();
    let is_processed = tick.path(&["_processed", &processed]).truthy();

    if match_string(&seek("spacing_type"), "relative") {
        // Spacing (e.g. every 0.1) or positions relative to the chromosome (default) or, for
        // rdivisor=ideogram, to the ideogram.
        let by_ideogram = match_string(&seek("rdivisor|label_rdivisor"), "ideogram");
        let length = if by_ideogram {
            set.cardinality() as f64
        } else {
            ideogram.get("chrlength").num()
        };
        let parse = |x: &str, param: &str| -> Result<Dec> {
            let x = unit::unit_validate(cx, &x.into(), param, &["n"])?.str();
            Dec::parse(&x)
                .ok_or_else(|| bad_tick(format!("The value [{x}] of [{param}] is not a number.")))
        };
        let (rspacing, rposition) = (seek("rspacing"), seek("rposition"));
        if rspacing.truthy() {
            // 1 is subtracted so that the end point is included.
            let s = parse(&rspacing.str(), "ticks/tick/rspacing")?;
            tick.set("spacing", s.mul(&decimal(length - 1.0)).bstr());
        } else if rposition.defined() {
            let mut pos = Vec::new();
            for r in split_list(&rposition.str()) {
                let r = parse(r, "ticks/tick/rposition")?;
                let x = V::from(r.mul(&decimal(length)).bstr());
                // The end point is the last base.
                let end = length - 1.0;
                pos.push(if x.num() > end && x.num() <= length {
                    end.into()
                } else {
                    x
                });
            }
            tick.set("_position", pos);
        } else {
            return Err(bad_tick(
                "This tick's spacing_type is set to relative, but no rspacing or rposition parameter is set."
                    .into(),
            ));
        }
    } else if !is_processed {
        let units = cx.conf.get("chromosomes_units").num();
        let bases = |v: &str, param: &str| -> Result<f64> {
            let v = unit::parse_suffixed_number(cx, v)?;
            let v = unit::unit_validate(cx, &v, param, &["u", "n", "b"])?;
            unit::unit_convert(cx, &v, "b", &[("ub", units)])
        };
        let (spacing, position) = (seek("spacing"), seek("position"));
        if spacing.truthy() {
            tick.set("spacing", bases(&spacing.str(), "ticks/tick/spacing")?);
        } else if position.defined() {
            let mut pos = Vec::new();
            for p in split_list(&position.str()) {
                pos.push(V::from(match p {
                    "start" => min,
                    "end" => max,
                    p => bases(p, "ticks/tick/position")?,
                }));
            }
            tick.set("_position", pos);
        } else {
            return Err(bad_tick(
                "This tick's spacing_type is set to absolute, but no spacing or position parameter is set."
                    .into(),
            ));
        }
    }

    if !is_processed && seek("grid").truthy() {
        let param = "ticks/*/grid_thickness";
        let t = unit::unit_validate(cx, &seek("grid_thickness"), param, &["p"])?;
        tick.set("grid_thickness", unit::unit_strip(cx, &t, param)?);
    }

    let dims_key = match tick.get("spacing") {
        s if s.truthy() => s.str().to_string(),
        s => match tick.get("_position") {
            V::Undef => {
                return Err(bad_tick(format!(
                    "Tick spacing [{}] is not a positive number.",
                    s.str()
                )));
            }
            p => join_str(&p.list()),
        },
    };

    let mut tick_radius = Vec::new();
    for r in utils::make_list(&tick.get("radius").or(conf_ticks.get("radius"))) {
        let r = unit::unit_parse(cx, &r, Some(ideogram), None, None)?;
        tick_radius.push(V::Num(r));
    }

    let tag = ideogram.get("tag").str();
    let ideogram_thickness = cx.dims.path(&["ideogram", &tag, "thickness"]).num();
    let units = ["n", "r", "p"];
    let tick_size = || -> Result<f64> {
        let s = unit::unit_validate(cx, &seek("size"), "ticks/tick/size", &units)?;
        unit::unit_convert(cx, &s, "p", &[("rp", ideogram_thickness)])
    };
    let undefined = |name: &str| {
        let args = [name.into(), "ticks".into()];
        fatal_error(cx, "configuration", "undefined_parameter", &args)
    };

    // Read before the loop, which replaces it by a value without unit.
    let min_distance = seek("min_label_distance_to_edge");
    for r in &tick_radius {
        let dims_key = format!("{dims_key}:{}", r.str());
        tick.set("dims_key", &dims_key);
        for name in ["size", "thickness"] {
            if !seek(name).defined() {
                return Err(undefined(name));
            }
        }
        // Kept in the block, as another one can have the same spacing and radius.
        if tick.get("_dims").exists(&dims_key) {
            continue;
        }
        let dims = V::hash();
        tick.set_path(&["_dims", &dims_key], dims.clone());
        let size = tick_size()?;
        dims.set("size", size);
        let t = unit::unit_validate(cx, &seek("thickness"), "ticks/tick/thickness", &units)?;
        let thickness = unit::unit_convert(cx, &t, "p", &[("rp", size)])?;
        dims.set("thickness", thickness);
        tick.set("thickness", thickness);

        if seek("show_label").truthy() && !seek("label_size").defined() {
            return Err(undefined("label_size"));
        }

        if min_distance.defined() {
            let param = "ticks/tick/min_label_distance_to_edge";
            let d = unit::unit_validate(cx, &min_distance, param, &["p"])?;
            let d = unit::unit_strip(cx, &d, param)?;
            dims.set("min_label_distance_to_edge", &d);
            tick.set("min_label_distance_to_edge", d);
        } else {
            dims.set("min_label_distance_to_edge", 0.0);
        }
    }

    tick.set("size", tick_size()?);
    tick.set("_radius", tick_radius);
    tick.set_path(&["_processed", &processed], 1.0);
    Ok(tick)
}

/// `split(/,/, $s)`, which drops trailing empty fields.
fn split_list(s: &str) -> Vec<&str> {
    let s = s.trim_end_matches(',');
    if s.is_empty() {
        Vec::new()
    } else {
        s.split(',').collect()
    }
}

/// Parse a filter in the format of the `chromosomes` parameter into
/// `{chr => {show => set, hide => set}}`.
fn parse_ideogram_filter(cx: &Ctx, filter_string: &V) -> Result<V> {
    static CHR: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"(-)?([^:]+):?(.*)").expect("valid pattern"));
    static NUMBER: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"[.0-9]+").expect("valid pattern"));

    let filter = V::hash();
    let units = cx.conf.get("chromosomes_units");
    for chr in filter_string.str().split(';') {
        let Some(c) = CHR.captures(chr) else {
            continue;
        };
        let part = |i| c.get(i).map_or("", |m| m.as_str());
        let mut runlist = part(3).to_string();
        if units.truthy() {
            let u = units.num();
            runlist = NUMBER
                .replace_all(&runlist, |n: &regex::Captures| {
                    fmt_num(str_to_num(&n[0]) * u).to_string()
                })
                .into_owned();
        }
        if runlist.is_empty() {
            runlist = "(-)".into();
        }
        let set = IntSpan::from_runlist(&runlist)
            .map_err(|e| bad_tick(format!("Cannot parse the tick filter [{chr}]: {e}")))?;
        let kind = if part(1).is_empty() { "show" } else { "hide" };
        filter.set_path(&[part(2), kind], set);
    }
    Ok(filter)
}

/// Union of the `show` and `hide` sets of several filters, plus `combined`: what is shown and
/// not hidden.
fn merge_ideogram_filters(filters: &[V]) -> V {
    let merged = V::hash();
    for filter in filters {
        for chr in filter.keys() {
            for kind in ["show", "hide"] {
                let Some(set) = filter.path(&[&chr, kind]).span() else {
                    continue;
                };
                let set = match merged.path(&[&chr, kind]).span() {
                    Some(m) => Rc::new(m.union(&set)),
                    None => set,
                };
                merged.set_path(&[&chr, kind], set);
            }
        }
    }
    for chr in merged.keys() {
        let sets = merged.get(&chr);
        let show = sets
            .get("show")
            .span()
            .unwrap_or_else(|| Rc::new(IntSpan::new().complement()));
        let combined = match sets.get("hide").span() {
            Some(hide) => Rc::new(show.diff(&hide)),
            None => show,
        };
        sets.set("combined", combined);
    }
    merged
}

/// `hide` overrides `show`; shown by default.
fn show_element(param: &V) -> bool {
    !param.get("hide").truthy() && (!param.exists("show") || param.get("show").truthy())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dec(s: &str) -> Dec {
        Dec::parse(s).unwrap()
    }

    #[test]
    fn decimals_match_math_bigfloat() {
        for (a, b, q) in [
            ("1", "3", "0.3333333333333333333333333333333333333333"),
            ("2", "3", "0.6666666666666666666666666666666666666667"),
            (
                "247249718.75",
                "247249718",
                "1.000000003033370497110132194367153939484",
            ),
            (
                "-1.5",
                "0.007",
                "-214.2857142857142857142857142857142857143",
            ),
            (
                "12345678901234567890123",
                "9.7e-5",
                "127275040218913071032195876.2886597938144",
            ),
        ] {
            assert_eq!(dec(a).div(&dec(b)).unwrap().bstr(), q);
        }
        for (a, b, r) in [
            ("12.5", "5", "2.5"),
            ("-12.5", "5", "2.5"),
            ("12.5", "-5", "-2.5"),
            ("7e3", "0.3", "0.1"),
        ] {
            assert_eq!(dec(a).rem(&dec(b)).unwrap().bstr(), r);
        }
        assert_eq!(dec("0.333").mul(&dec("247249718")).bstr(), "82334156.094");
        assert_eq!(dec("1e-3").mul(&dec("-25e4")).bstr(), "-250");
        assert_eq!(dec("0.1").add(&dec("-0.35")).bstr(), "-0.25");
        assert_eq!(dec("99.9").add(&dec("0.1")).bstr(), "100");
        assert!(dec("1").div(&dec("0")).is_none());
        for bad in ["", ".", "nan", "5u", "1e999999999", "1e401"] {
            assert!(Dec::parse(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn rounding_and_modulus_match_perl() {
        for (t, x, r) in [
            (5.0, 12.0, 10.0),
            (5.0, -13.0, -15.0),
            (2.5, 3.76, 5.0),
            (1e6, 2.5e6, 3e6),
        ] {
            assert_eq!(nearest(t, x), r);
        }
        for (l, r, m) in [(12.7, 5.0, 2.0), (-12.0, 5.0, 3.0), (12.0, -5.0, -3.0)] {
            assert_eq!(perl_mod(l, r), Some(m));
        }
        assert_eq!(perl_mod(3.0, 0.5), None);
    }

    #[test]
    fn filters_are_merged() {
        let cx = Ctx::new(Default::default(), false);
        cx.conf.set("chromosomes_units", "1000000");
        let parse = |s: &str| parse_ideogram_filter(&cx, &s.into());
        let m = merge_ideogram_filters(&[
            parse("hs1:0-50;-hs2").unwrap(),
            parse("-hs1:10.5-20;hs1:60-);hs3").unwrap(),
        ]);
        for (chr, kind, runs) in [
            ("hs1", "combined", "0-10499999,20000001-50000000,60000000-)"),
            ("hs1", "hide", "10500000-20000000"),
            ("hs2", "combined", "-"),
            ("hs2", "hide", "(-)"),
            ("hs3", "combined", "(-)"),
        ] {
            assert_eq!(m.path(&[chr, kind]).span().unwrap().run_list(), runs);
        }
        assert!(parse("hs1:x-y").is_err());
    }

    fn setup() -> (Ctx, V) {
        let cx = Ctx::new(Default::default(), false);
        for (k, v) in [
            ("units_ok", "bupr"),
            ("units_nounit", "n"),
            ("chromosomes_units", "1000"),
            ("max_ticks", "5000"),
        ] {
            cx.conf.set(k, v);
        }
        for (k, v) in [("size", "10p"), ("thickness", "2p"), ("radius", "1000p")] {
            cx.conf.set_path(&["ticks", k], v);
        }
        cx.dims.set_path(&["ideogram", "hs1", "thickness"], 50.0);
        let ideogram = V::hash_of([
            ("chr", "hs1".into()),
            ("tag", "hs1".into()),
            ("idx", 0.0.into()),
            ("chrlength", 5001.0.into()),
            ("set", IntSpan::from_range(1000, 2000).into()),
        ]);
        (cx, ideogram)
    }

    fn tick(kv: &[(&str, &str)]) -> V {
        let t = V::hash();
        for (k, v) in kv {
            t.set(k, *v);
        }
        t
    }

    #[test]
    fn tick_blocks_are_resolved() {
        let (cx, ideogram) = setup();
        let relative = ("spacing_type", "relative");
        for (kv, spacing, position, dims_key, size) in [
            (
                vec![relative, ("rspacing", "0.1")],
                "500",
                "",
                "500:1000",
                10.0,
            ),
            (
                vec![relative, ("rspacing", "0.1"), ("rdivisor", "ideogram")],
                "100",
                "",
                "100:1000",
                10.0,
            ),
            (
                vec![relative, ("rposition", "0.25,0.3333")],
                "",
                "1250.25 1666.8333",
                "1250.251666.8333:1000",
                10.0,
            ),
            (
                vec![("position", "start,1.5u,2kb,end"), ("size", "0.5r")],
                "",
                "1000 1500 2000 2000",
                "1000150020002000:1000",
                25.0,
            ),
            (vec![("spacing", "0.25u")], "250", "", "250:1000", 10.0),
        ] {
            let t = process_tick_structure(&cx, &tick(&kv), &ideogram).unwrap();
            let p: Vec<_> = t.get("_position").list().iter().map(V::str).collect();
            assert_eq!(t.get("spacing").str(), spacing);
            assert_eq!(p.join(" "), position);
            assert_eq!(t.get("dims_key").str(), dims_key);
            assert_eq!(t.get("size").num(), size);
        }
    }

    #[test]
    fn unusable_spacing_is_an_error() {
        let (cx, ideogram) = setup();
        for (kv, id) in [
            (vec![("spacing", "0.0000001")], "too_many"),
            (vec![("spacing", "0.0")], "bad_tick"),
            (vec![("spacing", "-5")], "bad_tick"),
            (vec![("spacing", "nan")], "bad_tick"),
            (
                vec![("spacing_type", "relative"), ("rspacing", "1e-12")],
                "too_many",
            ),
            (
                vec![("spacing_type", "relative"), ("rspacing", "-0.1")],
                "bad_tick",
            ),
            (vec![], "bad_tick"),
        ] {
            cx.conf.set_path(&["ticks", "tick"], tick(&kv));
            assert_eq!(draw_ticks(&cx, &ideogram).unwrap_err().id, id, "{kv:?}");
        }
    }
}
