//! Circos.pm drawing subs: slice, ribbon, bezier, axis breaks, image map.
use super::colors::{rgb_color, rgb_color_opacity};
use super::constants::DEG2RAD;
use super::ctx::Ctx;
use super::error::{Error, Result, fatal_error};
use super::geometry::getxypos;
use super::layout::{getanglepos, is_counterclockwise};
use super::svg::{PatternColors, attr_string_without, draw_line, draw_slice, tinted_pattern};
use super::unit::{unit_convert, unit_parse, unit_split, unit_strip, unit_validate};
use super::utils::{locate_file, seek_parameter};
use crate::perl::V;
use crate::perl::num::round;
use smol_str::SmolStr;
use std::cell::RefCell;
use std::collections::{BTreeMap, HashSet};
use std::fmt::Write;

/// Private caches/tables of this module.
#[derive(Default)]
pub(crate) struct State {
    /// Names of fill patterns known to have an image file.
    fill_patterns: RefCell<HashSet<SmolStr>>,
    /// Definitions of the colored patterns in use
    pub tinted: RefCell<BTreeMap<String, String>>,
}

/// Limit on the points computed for one image map area.
const MAX_MAP_POINTS: usize = 100_000;
/// Greatest number of positions sampled for the whole image map
const MAX_MAP_STEPS: f64 = 2e8;
/// Limit on `beziersamples`.
const MAX_BEZIER_SAMPLES: f64 = 100_000.0;

/// `rotate_xy($x,$y,$x0,$y0,$angle)`; `angle` must already have `$CONF{image}{angle_offset}`
/// subtracted.
pub(crate) fn rotate_xy(x: f64, y: f64, x0: f64, y0: f64, angle: f64) -> (f64, f64) {
    let (sa, ca) = (angle * DEG2RAD).sin_cos();
    let xd = x - x0;
    let yd = y - y0;
    let xr = xd * ca - yd * sa;
    let yr = xd * sa + yd * ca;
    (round(xr + x0), round(yr + y0))
}

/// Given a string "pmin,pmax", perturb the value within the range value*pmin ... value*pmax,
/// sampling from the range uniformly.
pub(crate) fn perturb_value(cx: &Ctx, value: f64, perturb: &V) -> f64 {
    if !perturb.truthy() || value == 0.0 {
        return value;
    }
    let s = perturb.str();
    // Like /[\s,]+/, with an empty first field for leading separators.
    let is_sep = |c: char| c == ',' || c.is_ascii_whitespace();
    let (pmin, rest) = s.split_once(is_sep).unwrap_or((&s, ""));
    let rest = rest.trim_start_matches(is_sep);
    let pmax = rest.split(is_sep).next().unwrap_or("");
    let pmin = crate::perl::str_to_num(pmin);
    let pmax = crate::perl::str_to_num(pmax);
    value * (pmin + (pmax - pmin) * cx.rand())
}

fn draw_guide(cx: &Ctx, r0: f64, r1: f64, angle: f64) -> Result<()> {
    let color = cx.fetch_conf(&["guides", "color", "default"]).or("lgrey");
    let (x0, y0) = getxypos(cx, angle, r0)?;
    let (x1, y1) = getxypos(cx, angle, r1)?;
    let thickness = cx.fetch_conf(&["guides", "thickness"]).or(1.0);
    draw_line(cx, [x0, y0, x1, y1], &thickness, &color, &V::Undef)
}

/// Spacing in bases of a break value with unit u or r.
fn ideogram_spacing_helper(cx: &Ctx, value: &V) -> Result<f64> {
    const PARAM: &str = "ideogram/spacing/pairwise";
    unit_validate(cx, value, PARAM, &["u", "r"])?;
    let (number, unit) = unit_split(cx, value, PARAM)?;
    Ok(match unit.as_str() {
        "u" => number.num() * cx.conf.get("chromosomes_units").num(),
        "r" => number.num() * cx.dims.path(&["ideogram", "spacing", "default"]).num(),
        _ => 0.0,
    })
}

pub(crate) fn draw_axis_break(cx: &Ctx, ideogram: &V) -> Result<()> {
    let spacing = cx.fetch_conf(&["ideogram", "spacing"]);
    if !spacing.get("axis_break").truthy() {
        return Ok(());
    }
    let next = ideogram.get("next");
    let prev = ideogram.get("prev");
    let style_id = spacing.get("axis_break_style");
    let style_data = spacing.get("break_style").get(&style_id.str());
    if !style_data.truthy() {
        return Err(fatal_error(
            cx,
            "ideogram",
            "undefined_axis_break_style",
            &[style_id.clone(), style_id],
        ));
    }
    let id_dims = cx.dims.get("ideogram");
    let radius = |id: &V| id_dims.get(&id.get("tag").str()).get("radius").num();
    let radius_change = radius(ideogram) != radius(&next);

    let thickness = unit_validate(
        cx,
        &seek_parameter("thickness", std::slice::from_ref(&style_data)),
        "ideogram/spacing/break_style/thickness",
        &["r", "p"],
    )?;
    let thickness = unit_convert(
        cx,
        &thickness,
        "p",
        &[("rp", ideogram.get("thickness").num())],
    )?;

    // First and last position of an ideogram in drawing direction.
    let ends = |id: &V| {
        let set = id.get("set").span();
        let min = set.as_ref().and_then(|s| s.min()).map(|x| x as f64);
        let max = set.as_ref().and_then(|s| s.max()).map(|x| x as f64);
        if id.get("reverse").truthy() {
            (max, min)
        } else {
            (min, max)
        }
    };
    let (first, last) = ends(ideogram);
    let (next_first, _) = ends(&next);
    let chr = ideogram.get("chr").str();
    let break_start = ideogram.path(&["break", "start"]);
    let break_end = ideogram.path(&["break", "end"]);
    let starts_chr = break_start.truthy() && !prev.get("chr").eq_str(&chr);
    let ends_chr = break_end.truthy() && !next.get("chr").eq_str(&chr);
    let chr_continues = next.get("chr").eq_str(&chr);

    let base = Break {
        ideogram,
        start: None,
        end: None,
        start_offset: None,
        end_offset: None,
        fillcolor: V::Undef,
        thickness,
        style_data: &style_data,
    };

    if style_id.num() == 1.0 {
        // slice connecting the ideograms
        let base = Break {
            fillcolor: style_data.get("fill_color"),
            ..base
        };
        if starts_chr {
            draw_break(
                cx,
                Break {
                    start: first,
                    end: first,
                    start_offset: Some(ideogram_spacing_helper(cx, &break_start)?),
                    ..base.clone()
                },
            )?;
        }
        if ends_chr {
            draw_break(
                cx,
                Break {
                    start: last,
                    end: last,
                    end_offset: Some(ideogram_spacing_helper(cx, &break_end)?),
                    ..base.clone()
                },
            )?;
        }
        if chr_continues {
            let base = Break {
                start: last,
                end: next_first,
                ..base
            };
            if radius_change {
                // Each ideogram's radius is used for half of the space between them.
                let half = match (last, next_first) {
                    (Some(a), Some(b)) if cx.gcircum360.get() != 0.0 => {
                        let gap = (getanglepos(cx, a, &chr)? - getanglepos(cx, b, &chr)?).abs();
                        gap.min(360.0 - gap) / cx.gcircum360.get() / 2.0
                    }
                    _ => 0.0,
                };
                draw_break(
                    cx,
                    Break {
                        end_offset: Some(-half),
                        ..base.clone()
                    },
                )?;
                draw_break(
                    cx,
                    Break {
                        ideogram: &next,
                        start_offset: Some(-half),
                        ..base
                    },
                )?;
            } else {
                draw_break(cx, base)?;
            }
        }
    } else if style_id.num() == 2.0 {
        // two radial break lines
        let double_line = style_data.get("double_line").truthy();
        if starts_chr {
            draw_break(
                cx,
                Break {
                    start: first,
                    end: first,
                    ..base.clone()
                },
            )?;
            if double_line {
                draw_break(
                    cx,
                    Break {
                        start: first,
                        start_offset: Some(ideogram_spacing_helper(cx, &break_start)?),
                        ..base.clone()
                    },
                )?;
            }
        }
        if ends_chr {
            draw_break(
                cx,
                Break {
                    start: last,
                    end: last,
                    ..base.clone()
                },
            )?;
            if double_line {
                draw_break(
                    cx,
                    Break {
                        end: last,
                        end_offset: Some(ideogram_spacing_helper(cx, &break_end)?),
                        ..base.clone()
                    },
                )?;
            }
        }
        if chr_continues {
            draw_break(
                cx,
                Break {
                    start: last,
                    end: last,
                    ..base.clone()
                },
            )?;
            draw_break(
                cx,
                Break {
                    ideogram: &next,
                    start: next_first,
                    end: next_first,
                    ..base
                },
            )?;
        }
    }
    Ok(())
}

/// Arguments of `draw_break`.
#[derive(Clone)]
struct Break<'a> {
    ideogram: &'a V,
    start: Option<f64>,
    end: Option<f64>,
    start_offset: Option<f64>,
    end_offset: Option<f64>,
    fillcolor: V,
    thickness: f64,
    style_data: &'a V,
}

fn draw_break(cx: &Ctx, mut p: Break) -> Result<()> {
    if is_counterclockwise(cx) {
        // `slice` applies the offsets in the direction of increasing angle.
        std::mem::swap(&mut p.start, &mut p.end);
        std::mem::swap(&mut p.start_offset, &mut p.end_offset);
    }
    let dims = cx.dims.get("ideogram").get(&p.ideogram.get("tag").str());
    let middle = dims.get("radius_outer").num() - dims.get("thickness").num() / 2.0;
    slice(
        cx,
        Slice {
            chr: p.ideogram.get("chr").str(),
            start: p.start,
            end: p.end,
            start_offset: p.start_offset,
            end_offset: p.end_offset,
            fillcolor: p.fillcolor,
            radius_from: middle - p.thickness / 2.0,
            radius_to: middle + p.thickness / 2.0,
            edgecolor: p.style_data.get("stroke_color"),
            edgestroke: unit_strip(cx, &p.style_data.get("stroke_thickness"), "")?,
            ..Default::default()
        },
    )
}

/// Points of the arc between two positions, for image maps.
fn arc_points(
    cx: &Ctx,
    start: f64,
    end: f64,
    chr: &str,
    radius: f64,
    out: &mut Vec<(f64, f64)>,
) -> Result<()> {
    let start_a = getanglepos(cx, start, chr)?;
    let end_a = getanglepos(cx, end, chr)?;
    let step = angle_step(cx, start_a, end_a)?;
    let min_step = cx.conf.get("minslicestep").num();
    let mut prev: Option<(f64, f64)> = None;
    let mut angle = start_a;
    while if start_a < end_a {
        angle <= end_a
    } else {
        angle >= end_a
    } {
        let (x, y) = getxypos(cx, angle, radius)?;
        // Upstream compares with the distance of the previous point from the origin.
        if prev.is_none_or(|(px, py)| (px * px + py * py).sqrt() >= min_step) {
            prev = Some((x, y));
            out.push((x, y));
            if start_a == end_a {
                break;
            }
        }
        angle += if start_a < end_a { step } else { -step };
    }
    out.push(getxypos(cx, end_a, radius)?);
    Ok(())
}

/// Smaller steps are lost to rounding.
pub(crate) const MIN_ANGLE_STEP: f64 = 1e-9;

/// `anglestep`, checked to sample `start_a`..`end_a` with a sensible number of points.
fn angle_step(cx: &Ctx, start_a: f64, end_a: f64) -> Result<f64> {
    let step = cx.conf.get("anglestep");
    let n = step.num();
    // Far outside a circle the step would be lost to rounding.
    let in_range = start_a.abs().max(end_a.abs()) < 1e6;
    let steps = (end_a - start_a).abs() / n;
    if n >= MIN_ANGLE_STEP && in_range && steps < MAX_MAP_POINTS as f64 {
        cx.map_steps.set(cx.map_steps.get() + steps);
        if cx.map_steps.get() > MAX_MAP_STEPS {
            return Err(Error::other(
                "anglestep",
                "The image map needs too many positions. Increase anglestep.",
            ));
        }
        Ok(n)
    } else {
        Err(Error::other(
            "anglestep",
            format!(
                "Parameter anglestep [{}] is too small to sample the angle range [{start_a},{end_a}].",
                step.str()
            ),
        ))
    }
}

/// Points on the curve with the given control points (x0,y0,x1,y1,...). Uses the arithmetic of
/// Math::Bezier, whose rounding shows in the output.
pub(crate) fn bezier_points(cx: &Ctx, control: &[f64]) -> Vec<(f64, f64)> {
    let mut ctrl: Vec<(f64, f64)> = control.as_chunks().0.iter().map(|&[x, y]| (x, y)).collect();
    let Some(n) = ctrl.len().checked_sub(1) else {
        return Vec::new();
    };
    let mut choose = 1.0;
    for (k, c) in ctrl.iter_mut().enumerate() {
        if k == 1 {
            choose = n as f64;
        } else if k > 1 {
            choose *= (n - k + 1) as f64 / k as f64;
        }
        c.0 *= choose;
        c.1 *= choose;
    }

    let samples = cx.conf.get("beziersamples");
    let samples = if samples.defined() {
        samples.num()
    } else {
        20.0
    };
    // At least both ends of the curve; NaN becomes 2.
    #[allow(clippy::manual_clamp)]
    let last = samples.max(2.0).min(MAX_BEZIER_SAMPLES) - 1.0;
    let mut points = Vec::with_capacity(last as usize + 1);
    let mut scaled = vec![(0.0, 0.0); n + 1];
    let mut i = 0.0;
    while i <= last {
        let t: f64 = i / last;
        let mut u = t;
        for (k, (s, c)) in scaled.iter_mut().zip(&ctrl).enumerate() {
            if k == 0 {
                *s = *c;
            } else {
                *s = (c.0 * u, c.1 * u);
                u *= t;
            }
        }
        let t1 = 1.0 - t;
        let mut tt = t1;
        let mut point = scaled[n];
        for s in scaled[..n].iter().rev() {
            point.0 += s.0 * tt;
            point.1 += s.1 * tt;
            tt *= t1;
        }
        points.push(point);
        i += 1.0;
    }
    points
}

/// The curve-shape arguments shared by `ribbon` and `bezier_control_points`.
#[derive(Default, Clone)]
pub(crate) struct Bezier {
    pub bezier_radius: V,
    pub perturb_bezier_radius: V,
    pub bezier_radius_purity: V,
    pub perturb_bezier_radius_purity: V,
    pub crest: V,
    pub perturb: V,
    pub perturb_crest: V,
}

/// Flat list x0,y0,x1,y1,...
#[allow(clippy::too_many_arguments)]
pub(crate) fn bezier_control_points(
    cx: &Ctx,
    pos1: f64,
    chr1: &str,
    pos2: f64,
    chr2: &str,
    radius1: f64,
    radius2: f64,
    b: &Bezier,
) -> Result<Vec<f64>> {
    let perturb = |value: f64, range: &V| {
        if b.perturb.truthy() {
            perturb_value(cx, value, range)
        } else {
            value
        }
    };
    if !b.bezier_radius.defined() {
        return Err(Error::other(
            "bezier_radius",
            "bezier_radius is not defined.",
        ));
    }
    let mut bezier_radius = unit_parse(cx, &b.bezier_radius, None, None, None)?;

    let a1 = getanglepos(cx, pos1, chr1)?;
    let a2 = getanglepos(cx, pos2, chr2)?;
    let (x1, y1) = getxypos(cx, a1, radius1)?;
    let (x2, y2) = getxypos(cx, a2, radius2)?;

    let middleangle = if (a2 - a1).abs() > 180.0 {
        (a1 + a2 + 360.0) / 2.0 - 360.0
    } else {
        (a2 + a1) / 2.0
    };

    if b.bezier_radius_purity.defined() {
        let image = cx.dims.get("image");
        let dx = (x1 + x2) / 2.0 - image.get("width").num() / 2.0;
        let dy = (y1 + y2) / 2.0 - image.get("height").num() / 2.0;
        let bisecting_radius = (dx * dx + dy * dy).sqrt();
        let k = perturb(
            b.bezier_radius_purity.num(),
            &b.perturb_bezier_radius_purity,
        );
        let x = (1.0 - k).abs() * (bezier_radius - bisecting_radius).abs();
        if (bezier_radius > bisecting_radius) == (k > 1.0) {
            bezier_radius += x;
        } else {
            bezier_radius -= x;
        }
    }
    bezier_radius = perturb(bezier_radius, &b.perturb_bezier_radius);

    let (x3, y3) = getxypos(cx, middleangle, bezier_radius)?;

    // add intermediate points if crests are requested
    if b.crest.defined() {
        let crest = perturb(b.crest.num(), &b.perturb_crest);
        let crest_radius = |radius: f64| {
            let d = (radius - bezier_radius).abs() * crest;
            if radius > bezier_radius {
                radius - d
            } else {
                radius + d
            }
        };
        let (c1x, c1y) = getxypos(cx, a1, crest_radius(radius1))?;
        let (c2x, c2y) = getxypos(cx, a2, crest_radius(radius2))?;
        Ok(vec![x1, y1, c1x, c1y, x3, y3, c2x, c2y, x2, y2])
    } else {
        Ok(vec![x1, y1, x3, y3, x2, y2])
    }
}

/// Named arguments of `ribbon`.
#[derive(Default, Clone)]
pub(crate) struct Ribbon {
    pub start1: f64,
    pub end1: f64,
    pub chr1: SmolStr,
    pub start2: f64,
    pub end2: f64,
    pub chr2: SmolStr,
    pub radius1: f64,
    pub radius2: f64,
    pub edgecolor: V,
    pub edgestroke: V,
    pub fillcolor: V,
    pub pattern: V,
    pub bezier: Bezier,
    pub attr: V,
    pub url: V,
}

pub(crate) fn ribbon(cx: &Ctx, p: Ribbon) -> Result<()> {
    let png = cx.png_make.get();
    if png && p.pattern.truthy() {
        fetch_fill_pattern(cx, &p.pattern.str())?;
    }
    let (r1, r2) = (p.radius1, p.radius2);
    let angle1_start = getanglepos(cx, p.start1, &p.chr1)?;
    let angle1_end = getanglepos(cx, p.end1, &p.chr1)?;
    let angle2_start = getanglepos(cx, p.start2, &p.chr2)?;
    let angle2_end = getanglepos(cx, p.end2, &p.chr2)?;

    let sides = || -> Result<(Vec<f64>, Vec<f64>)> {
        Ok((
            bezier_control_points(cx, p.end1, &p.chr1, p.end2, &p.chr2, r1, r2, &p.bezier)?,
            bezier_control_points(cx, p.start2, &p.chr2, p.start1, &p.chr1, r2, r1, &p.bezier)?,
        ))
    };
    let (side1, side2) = sides()?;

    let mut svg = String::with_capacity(320);
    let (x, y) = getxypos(cx, angle1_start, r1)?;
    let _ = write!(svg, r#"<path d="M {x:.3},{y:.3}"#);
    let (x, y) = getxypos(cx, angle1_end, r1)?;
    let _ = write!(
        svg,
        " A {r1:.3},{r1:.3} 0.00 {},{} {x:.1},{y:.1} ",
        u8::from((angle1_start - angle1_end).abs() > 180.0),
        u8::from(angle1_start < angle1_end),
    );
    curve_path(cx, &side1, &mut svg);
    let (x, y) = getxypos(cx, angle2_start, r2)?;
    let _ = write!(
        svg,
        " A {r2:.3},{r2:.3} 0.00 {},{} {x:.1},{y:.1} ",
        u8::from((angle2_start - angle2_end).abs() > 180.0),
        u8::from(angle2_start > angle2_end),
    );
    curve_path(cx, &side2, &mut svg);

    let _ = write!(
        svg,
        r#" Z" style="stroke-width: {:.1}; "#,
        p.edgestroke.num()
    );
    if p.edgecolor.truthy() {
        let [r, g, b] = rgb_color(cx, &p.edgecolor)?;
        let _ = write!(svg, " stroke: rgb({r},{g},{b});");
        let op = rgb_color_opacity(cx, &p.edgecolor)?;
        if op < 1.0 {
            let _ = write!(svg, " stroke-opacity: {op:.3};");
        }
    }
    let mut fill = V::Undef;
    if p.fillcolor.truthy() {
        // With a pattern the color can be a map oldcolor:newcolor[,oldcolor:newcolor,...]
        let colors = PatternColors::new(cx, &p.fillcolor, p.pattern.defined())?;
        let color = &colors.lines;
        let op = rgb_color_opacity(cx, color)?;
        let id = if p.pattern.truthy() && !p.pattern.eq_str("solid") && op > 0.0 {
            tinted_pattern(cx, &p.pattern.str(), &colors)?
        } else {
            None
        };
        fill = color.clone();
        if let Some(id) = id {
            let _ = write!(svg, " fill: url(#{});", super::svg::attr_escape(&id));
        } else {
            let [r, g, b] = rgb_color(cx, color)?;
            let _ = write!(svg, " fill: rgb({r},{g},{b});");
        }
        if op < 1.0 {
            let _ = write!(svg, " fill-opacity: {op:.3};");
        }
    }
    let end = svg.len();
    let _ = write!(svg, r#"" {}/>"#, attr_string_without(&p.attr, &["d"]));
    let arc = |a: f64, b: f64, r: f64| (a - b).abs() * DEG2RAD * r.abs();
    let (w1, w2) = (
        arc(angle1_start, angle1_end, r1),
        arc(angle2_start, angle2_end, r2),
    );
    let width = (w1.min(w2), w1.max(w2));
    let stroke = if p.edgecolor.truthy() {
        p.edgestroke.clone()
    } else {
        V::Undef
    };
    super::svg::print_shape(cx, &svg, end, width, &stroke, &fill)?;

    if png && cx.svg_make.get() && p.bezier.perturb.truthy() {
        // The bitmap samples its own curves, which advances the random sequence.
        sides()?;
    }
    if cx.map_make.get() && p.url.defined() {
        let mut points = Vec::new();
        arc_points(cx, p.start1, p.end1, &p.chr1, r1, &mut points)?;
        points.extend(bezier_points(cx, &side1));
        arc_points(cx, p.end2, p.start2, &p.chr2, r2, &mut points)?;
        points.extend(bezier_points(cx, &side2));
        report_image_map(cx, "poly", &image_map_transform(cx, &points), &p.url)?;
    }
    Ok(())
}

/// Append the path command that continues from the first control point.
fn curve_path(cx: &Ctx, control: &[f64], svg: &mut String) {
    if let [_, _, x1, y1, x2, y2] = control {
        let _ = write!(svg, "Q {x1:.1},{y1:.1} {x2:.1},{y2:.1}");
    } else {
        svg.push_str("L ");
        for (x, y) in bezier_points(cx, control) {
            let _ = write!(svg, "{x:.1},{y:.1} ");
        }
    }
}

/// Check that a fill pattern has an image file, as needed for bitmap output. (The pattern itself
/// is drawn from its SVG definition.)
fn fetch_fill_pattern(cx: &Ctx, tile_name: &str) -> Result<()> {
    if cx.patterns.fill_patterns.borrow().contains(tile_name) {
        return Ok(());
    }
    let file = cx.fetch_conf(&["patterns", tile_name]);
    if !file.truthy() {
        return Err(fatal_error(
            cx,
            "pattern",
            "no_file_def",
            &[tile_name.into()],
        ));
    }
    let path = locate_file(cx, &file.str(), "tile pattern")?;
    if !cx.file_exists(&path) {
        return Err(fatal_error(
            cx,
            "pattern",
            "no_file",
            &[tile_name.into(), path.into()],
        ));
    }
    cx.patterns
        .fill_patterns
        .borrow_mut()
        .insert(tile_name.into());
    Ok(())
}

/// Named arguments of `slice`; `V::Undef`/`None` means not given.
#[derive(Default, Clone)]
pub(crate) struct Slice {
    pub start: Option<f64>,
    pub end: Option<f64>,
    pub start_offset: Option<f64>,
    pub end_offset: Option<f64>,
    pub chr: SmolStr,
    pub radius_from: f64,
    pub radius_to: f64,
    pub radius_to_y0: Option<f64>,
    pub radius_to_y1: Option<f64>,
    pub edgecolor: V,
    pub edgestroke: V,
    pub fillcolor: V,
    pub pattern: V,
    /** svg => {attr=>..} */
    pub attr: V,
    /** mapoptions => {url=>..} */
    pub url: V,
    pub guides: V,
}

pub(crate) fn slice(cx: &Ctx, mut p: Slice) -> Result<()> {
    p.edgestroke = unit_strip(cx, &p.edgestroke, "")?;
    // A slice without any of these is only being used to define an image map element.
    let draw = p.edgecolor.defined() || p.edgestroke.defined() || p.fillcolor.defined();

    let angle = |pos: Option<f64>| pos.map(|x| getanglepos(cx, x, &p.chr)).transpose();
    let (mut start, mut end) = (angle(p.start)?, angle(p.end)?);
    if let (Some(s), Some(e)) = (start, end)
        && e < s
    {
        (start, end) = (end, start);
    }

    // The offsets are used to accomodate scales for very short ideograms where individual base
    // positions need to be identified. It allows elements with start=end to be drawn without
    // collapsing into a very thin slice, where start/end angles are the same.
    let (mut start_offset, mut end_offset) = (p.start_offset, p.end_offset);
    if start_offset.is_none() || end_offset.is_none() {
        let offsets = cx.conf.get("offsets").str();
        let mut offsets = offsets.split(',').map(crate::perl::str_to_num);
        let (o0, o1) = (offsets.next(), offsets.next());
        start_offset = start_offset.or(o0);
        end_offset = end_offset.or(o1);
    }
    let gcircum360 = cx.gcircum360.get();
    start = start.map(|a| a - gcircum360 * start_offset.unwrap_or(0.0));
    end = end.map(|a| a + gcircum360 * end_offset.unwrap_or(0.0));
    let (Some(mut start_a), Some(mut end_a)) = (start.or(end), end.or(start)) else {
        return Err(fatal_error(
            cx,
            "geometry",
            "bad_angle_or_radius",
            &[V::Undef, p.radius_from.into()],
        ));
    };

    let angle_orientation = cx.fetch_conf(&["image", "angle_orientation"]).str();
    if angle_orientation == "counterclockwise" {
        if end_a < start_a {
            std::mem::swap(&mut start_a, &mut end_a);
        }
    } else if start_a > end_a {
        start_a -= 360.0;
    }

    if draw {
        if cx.png_make.get() && p.pattern.truthy() {
            fetch_fill_pattern(cx, &p.pattern.str())?;
        }
        draw_slice(cx, &p, start_a, end_a, &angle_orientation)?;
        if p.guides.truthy() {
            for angle in [start_a, end_a, (start_a + end_a) / 2.0] {
                draw_guide(cx, 0.0, 2.0 * p.radius_to, angle)?;
            }
        }
    }
    if cx.map_make.get() && p.url.defined() {
        let points = slice_points(cx, &p, start_a, end_a, &angle_orientation)?;
        report_image_map(cx, "poly", &image_map_transform(cx, &points), &p.url)?;
    }
    Ok(())
}

/// Outline of a slice, for image maps.
fn slice_points(
    cx: &Ctx,
    p: &Slice,
    start_a: f64,
    end_a: f64,
    angle_orientation: &str,
) -> Result<Vec<(f64, f64)>> {
    let step = angle_step(cx, start_a, end_a)?;
    let min_step = cx.conf.get("minslicestep").num();
    let mut points = Vec::new();
    // Sample an arc, leaving out points closer than `minslicestep` to the previous one.
    let arc = |points: &mut Vec<_>, from: f64, to: f64, radius: f64| -> Result<()> {
        let (mut xp, mut yp) = (0.0, 0.0);
        let forward = from <= to;
        let mut angle = from;
        while if forward { angle <= to } else { angle > to } {
            let (x, y) = getxypos(cx, angle, radius)?;
            let d = ((x - xp) * (x - xp) + (y - yp) * (y - yp)).sqrt();
            if xp == 0.0 || yp == 0.0 || d >= min_step {
                points.push((x, y));
                (xp, yp) = (x, y);
            }
            angle += if forward { step } else { -step };
        }
        Ok(())
    };
    arc(&mut points, start_a, end_a, p.radius_from)?;
    if end_a != start_a {
        points.push(getxypos(cx, end_a, p.radius_from)?);
    }
    if let Some((mut ry0, mut ry1)) = p.radius_to_y0.zip(p.radius_to_y1) {
        if angle_orientation.contains("counter") {
            std::mem::swap(&mut ry0, &mut ry1);
        }
        points.push(getxypos(cx, end_a, ry1)?);
        points.push(getxypos(cx, start_a, ry0)?);
    } else if p.radius_from != p.radius_to {
        if end_a > start_a {
            arc(&mut points, end_a, start_a, p.radius_to)?;
        }
        points.push(getxypos(cx, start_a, p.radius_to)?);
    }
    Ok(points)
}

/// Image map coordinates of points: scaled and shifted by the `image_map_*` parameters.
pub(super) fn image_map_transform(cx: &Ctx, points: &[(f64, f64)]) -> Vec<f64> {
    let image = cx.conf.get("image");
    let xshift = image.get("image_map_xshift").num();
    let yshift = image.get("image_map_yshift").num();
    let xmult = image.get("image_map_xfactor").or(1.0).num();
    let ymult = image.get("image_map_yfactor").or(1.0).num();
    points
        .iter()
        .flat_map(|(x, y)| [x * xmult + xshift, y * ymult + yshift])
        .collect()
}

/// `report_image_map(shape,coords,href)`
pub(crate) fn report_image_map(cx: &Ctx, shape: &str, coords: &[f64], href: &V) -> Result<()> {
    let mut href = href.str().to_string();
    // A protocol or host is recognised by `//` before any other slash.
    let has_protocol = href
        .find('/')
        .is_some_and(|i| i > 0 && href[i..].starts_with("//"));
    let protocol = cx.fetch_conf(&["image", "image_map_protocol"]);
    if !has_protocol && protocol.defined() {
        href = format!("{}://{href}", protocol.str());
    }
    // The attributes are quoted with '.
    let href = href.replace('\'', "&#39;");
    let mut string = format!("<area shape='{shape}' coords='");
    for (i, c) in coords.iter().enumerate() {
        if i > 0 {
            string.push(',');
        }
        string.push_str(&crate::perl::fmt_num(round(*c)));
    }
    let _ = writeln!(string, "' href='{href}' alt='{href}' title='{href}'>");
    cx.map_bytes.set(cx.map_bytes.get() + string.len());
    cx.check_svg_size()?;
    let overlay = cx.fetch_conf(&["image", "image_map_overlay"]).truthy();
    let coords = if overlay { coords } else { &[] };
    cx.map_elements.borrow_mut().push(V::hash_of([
        ("string", string.into()),
        ("type", shape.into()),
        ("coords", V::arr(coords.iter().map(|&c| c.into()).collect())),
    ]));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cx() -> Ctx {
        Ctx::new(Default::default(), false)
    }

    #[test]
    fn bezier_points_match_math_bezier() {
        let cx = cx();
        cx.conf.set("beziersamples", 4.0);
        let control = [
            2275.466245,
            1956.784526,
            2005.063702,
            1797.505256,
            1751.84157,
            1396.326927,
            1623.780579,
            1029.848429,
            1678.221365,
            823.067843,
        ];
        let want = [
            (2275.466245, 1956.784526),
            (1941.755087, 1622.252125),
            (1718.181406, 1184.850717),
            (1678.221365, 823.067843),
        ];
        let got = bezier_points(&cx, &control);
        assert_eq!(got.len(), want.len());
        for (g, w) in got.iter().zip(want) {
            assert!(
                (g.0 - w.0).abs() < 1e-5 && (g.1 - w.1).abs() < 1e-5,
                "{g:?} {w:?}"
            );
        }
        for samples in ["1", "0", "-3", "nan", "x"] {
            cx.conf.set("beziersamples", samples);
            assert_eq!(bezier_points(&cx, &control).len(), 2, "{samples}");
        }
        cx.conf.set("beziersamples", "1e30");
        assert_eq!(
            bezier_points(&cx, &control).len(),
            MAX_BEZIER_SAMPLES as usize
        );
        assert!(bezier_points(&cx, &[]).is_empty());
    }

    #[test]
    fn perturb_and_rotate() {
        let cx = cx();
        cx.srand(3);
        assert!((perturb_value(&cx, 10.0, &"0.5,2".into()) - 16.7485244315).abs() < 1e-9);
        assert!((perturb_value(&cx, 10.0, &"2".into()) - 2.72653253568).abs() < 1e-9);
        assert_eq!(perturb_value(&cx, 10.0, &V::Undef), 10.0);
        // rotate_xy(10,20,100,100,30) with an angle_offset of -90
        assert_eq!(rotate_xy(10.0, 20.0, 100.0, 100.0, 120.0), (214.0, 62.0));
    }

    #[test]
    fn image_map_areas() {
        let cx = cx();
        cx.conf.set_path(&["image", "image_map_protocol"], "http");
        cx.conf.set_path(&["image", "image_map_overlay"], "yes");
        for (href, want) in [
            ("a.org/x?b=1&c=2", "http://a.org/x?b=1&c=2"),
            ("ftp://a.org", "ftp://a.org"),
            ("a/b//c", "http://a/b//c"),
            ("o'x", "http://o&#39;x"),
        ] {
            report_image_map(&cx, "poly", &[1.5, 2.4, -3.5], &href.into()).unwrap();
            let e = cx.map_elements.borrow_mut().pop().unwrap();
            assert_eq!(
                e.get("string").str(),
                format!(
                    "<area shape='poly' coords='2,2,-4' href='{want}' alt='{want}' title='{want}'>\n"
                )
            );
            assert_eq!(e.get("coords").len(), 3);
        }
    }

    #[test]
    fn unusable_anglestep_is_an_error() {
        let cx = cx();
        for (step, ok) in [
            ("0.5", true),
            ("0", false),
            ("-1", false),
            ("nan", false),
            ("1e-9", false),
        ] {
            cx.conf.set("anglestep", step);
            assert_eq!(angle_step(&cx, 0.0, 360.0).is_ok(), ok, "{step}");
        }
        cx.conf.set("anglestep", "0.5");
        assert!(angle_step(&cx, 1e30, 1e30).is_err());
        assert!(angle_step(&cx, f64::NAN, 0.0).is_err());
    }
}
