//! Circos::SVG (and the drawing entry points of Circos::Image/PNG, which only emit SVG here).
use super::colors::{is_definition, lookup, rgb_color, rgb_color_opacity};
use super::constants::DEG2RAD;
use super::ctx::Ctx;
use super::debug::dbg_group;
use super::error::Result;
use super::font::{
    bitmap_family, expand_entities, get_font_file_from_key, get_font_name_from_key, get_label_size,
};
use super::geometry::{angle_quadrant, getxypos};
use super::text::{default_font, text_angle_2};
use super::utils::not_defined_or_one;
use crate::perl::{V, fmt_num, sprintf};
use regex::Regex;
use std::borrow::Cow;
use std::fmt::Write;
use std::sync::LazyLock;

/// `style(...)` arguments; `V::Undef` means not given.
#[derive(Default, Clone)]
pub(crate) struct Style {
    pub textanchor: V,
    pub thickness: V,
    pub color: V,
    pub linecap: V,
    pub pattern: V,
    pub fill_color: V,
}

pub(crate) fn style(cx: &Ctx, p: &Style) -> Result<String> {
    let mut s = String::with_capacity(96);
    if p.textanchor.truthy() {
        let _ = write!(s, "text-anchor:{};", attr_escape(&p.textanchor.str()));
    }
    if p.thickness.truthy() {
        let _ = write!(s, "stroke-width:{:.1};", p.thickness.num());
        let [r, g, b] = if p.color.truthy() {
            rgb_color(cx, &p.color)?
        } else {
            rgb_color(cx, &cx.fetch_conf(&["default_color"]))?
        };
        let _ = write!(s, "stroke:rgb({r},{g},{b});");
        let op = rgb_color_opacity(cx, &p.color)?;
        if op < 1.0 {
            let _ = write!(s, "stroke-opacity:{op:.2};");
        }
    }
    if p.linecap.truthy() {
        let _ = write!(s, "stroke-linecap:{};", attr_escape(&p.linecap.str()));
    }
    let colors = PatternColors::new(cx, &p.fill_color, p.pattern.truthy())?;
    let fill_color = &colors.lines;
    let op = rgb_color_opacity(cx, fill_color)?;
    let invisible = fill_color.truthy() && op == 0.0;
    let id = if p.pattern.truthy() && !invisible {
        tinted_pattern(cx, &p.pattern.str(), &colors)?
    } else {
        None
    };
    if let Some(id) = id {
        let _ = write!(s, "fill:url(#{});", attr_escape(&id));
        if op < 1.0 {
            let _ = write!(s, "fill-opacity:{op:.2};");
        }
    } else if fill_color.truthy() && !invisible {
        let [r, g, b] = rgb_color(cx, fill_color)?;
        let _ = write!(s, "fill:rgb({r},{g},{b});");
        if op < 1.0 {
            let _ = write!(s, "fill-opacity:{op:.2};");
        }
    } else {
        s.push_str("fill:none;");
    }
    Ok(s)
}

/// Attributes `name="value"`, leaving out what would make the element ill-formed: names that are not XML
/// names, and `style` or `taken`, which the element already has.
pub(crate) fn attr_string_without(attr: &V, taken: &[&str]) -> String {
    let mut out = String::new();
    for name in attr.keys() {
        if name == "style" || taken.contains(&name.as_str()) || !is_attr_name(&name) {
            continue;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        let _ = write!(out, "{name}=\"{}\"", attr_escape(&attr.get(&name).str()));
    }
    out
}

fn is_attr_name(name: &str) -> bool {
    // Only these prefixes are declared in the document.
    let local = name
        .strip_prefix("xlink:")
        .or_else(|| name.strip_prefix("xml:"))
        .unwrap_or(name);
    let mut c = local.chars();
    c.next().is_some_and(|c| c.is_alphabetic() || c == '_')
        && c.all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.'))
        && name != "xmlns"
}

/// Print an element whose attribute `style` ends at `style_end`, and adapt it for the bitmap. GD
/// fills every pixel that a shape touches and draws lines at least one pixel wide, whereas
/// anti-aliasing makes thin ones invisible and leaves seams between neighbours. So there, shapes
/// without outline get one of a pixel. `width` has the least and
/// the greatest width of the shape.
pub(super) fn print_shape(
    cx: &Ctx,
    element: &str,
    style_end: usize,
    width: (f64, f64),
    stroke: &V,
    fill_color: &V,
) -> Result<()> {
    let mut to = String::new();
    let has_pattern = element[..style_end].contains("url(");
    let fill_color = &PatternColors::new(cx, fill_color, has_pattern)?.lines;
    if stroke.truthy() {
        if stroke.num() < 1.0 {
            to.push_str("stroke-width:1;");
        }
    } else if fill_color.truthy() {
        let op = rgb_color_opacity(cx, fill_color)?;
        // The outlines of transparent neighbours would add up to dark lines.
        if op >= 1.0 || width.0 < 1.0 {
            let style = &element[..style_end];
            let pattern = style.rfind("url(").map(|i| &style[i..]);
            if let Some(url) = pattern.and_then(|p| p.split(')').next()) {
                let _ = write!(to, "stroke:{url});");
            } else {
                let [r, g, b] = rgb_color(cx, fill_color)?;
                let _ = write!(to, "stroke:rgb({r},{g},{b});");
            }
            let _ = write!(
                to,
                "stroke-width:1;stroke-linejoin:bevel;stroke-opacity:{op:.3};"
            );
        }
        if op < 1.0 && width.1 < 1.0 {
            to.push_str("fill:none;"); // the outline covers the shape
        }
    }
    if !to.is_empty() {
        if !element[..style_end].trim_end().ends_with(';') {
            to.insert(0, ';');
        }
        to.push('"');
        let at = cx.svg.borrow().len() + style_end;
        cx.png_edit(at, "\"", &to);
    }
    cx.printsvg(element);
    Ok(())
}

/// `draw_polygon(polygon,thickness,color,fill_color,linecap,attr)`
pub(crate) fn draw_polygon(
    cx: &Ctx,
    polygon: &[(f64, f64)],
    thickness: &V,
    color: &V,
    fill_color: &V,
    linecap: &V,
    attr: &V,
) -> Result<()> {
    let mut pts = String::with_capacity(polygon.len() * 10);
    for (x, y) in polygon {
        if !pts.is_empty() {
            pts.push(' ');
        }
        let _ = write!(pts, "{},{}", fmt_num(*x), fmt_num(*y));
    }
    let style = style(
        cx,
        &Style {
            thickness: thickness.clone(),
            color: color.clone(),
            linecap: linecap.clone(),
            fill_color: fill_color.clone(),
            ..Default::default()
        },
    )?;
    let attr = attr_string_without(attr, &["points"]);
    dbg_group!(cx, "svg", "polygon", &pts, &style);
    let element = format!(r#"<polygon points="{pts}" style="{style}" {attr}/>"#);
    let size = |f: fn(&(f64, f64)) -> f64| {
        let (lo, hi) = polygon
            .iter()
            .map(f)
            .fold((f64::MAX, f64::MIN), |(a, b), x| (a.min(x), b.max(x)));
        hi - lo
    };
    let width = size(|p| p.0).min(size(|p| p.1));
    let end = r#"<polygon points="" style=""#.len() + pts.len() + style.len();
    print_shape(cx, &element, end, (width, width), thickness, fill_color)
}

pub(crate) fn draw_circle(
    cx: &Ctx,
    point: (f64, f64),
    radius: f64,
    stroke_thickness: &V,
    stroke_color: &V,
    color: &V,
    attr: &V,
) -> Result<()> {
    if radius == 0.0 {
        return Ok(());
    }
    let style = style(
        cx,
        &Style {
            thickness: stroke_thickness.clone(),
            color: stroke_color.clone(),
            fill_color: color.clone(),
            ..Default::default()
        },
    )?;
    let (x, y) = point;
    let attr = attr_string_without(attr, &["cx", "cy", "r"]);
    dbg_group!(cx, "svg", "circle", x, y, radius, &style);
    let start = format!(r#"<circle cx='{x:.1}' cy='{y:.1}' r='{radius:.1}' style="{style}"#);
    let element = format!(r#"{start}" {attr}/>"#);
    let width = (2.0 * radius, 2.0 * radius);
    if !stroke_thickness.truthy() && width.0 >= 1.0 {
        // Circles do not touch each other, so there are no seams.
        cx.printsvg(&element);
        return Ok(());
    }
    print_shape(cx, &element, start.len(), width, stroke_thickness, color)
}

/// Connected lines as one element, for transparent colors: separate ones overlap at their ends.
pub(crate) fn draw_polyline(
    cx: &Ctx,
    points: &[(f64, f64)],
    thickness: &V,
    color: &V,
    attr: &V,
) -> Result<()> {
    let thickness = thickness.clone().dor(1.0);
    let style = style(
        cx,
        &Style {
            thickness: thickness.clone(),
            color: color.clone(),
            linecap: "round".into(),
            ..Default::default()
        },
    )?;
    let mut start = String::from(r#"<path d=""#);
    for (i, (x, y)) in points.iter().enumerate() {
        let _ = write!(start, "{}{x:.1},{y:.1}", if i == 0 { "M" } else { " L" });
    }
    let _ = write!(start, r#"" style="{style}stroke-linejoin:round;"#);
    let element = format!(r#"{start}" {}/>"#, attr_string_without(attr, &["d"]));
    print_shape(cx, &element, start.len(), (0.0, 0.0), &thickness, &V::Undef)
}

/// `Circos::Image::draw_line([x1,y1,x2,y2],$thickness,$color,{attr=>..})`
pub(crate) fn draw_line(
    cx: &Ctx,
    points: [f64; 4],
    thickness: &V,
    color: &V,
    attr: &V,
) -> Result<()> {
    let color = if color.truthy() {
        color.clone()
    } else {
        cx.fetch_conf(&["default_color"]).or("black")
    };
    // A thickness of 0 is kept: the line is not drawn.
    let thickness = thickness.clone().dor(1.0);
    let [x1, y1, x2, y2] = points;
    dbg_group!(cx, "svg", "line", x1, y1, x2, y2, &color, &thickness);
    let style = style(
        cx,
        &Style {
            thickness: thickness.clone(),
            color,
            linecap: "round".into(),
            ..Default::default()
        },
    )?;
    let attr = attr_string_without(attr, &["x1", "y1", "x2", "y2"]);
    let start =
        format!(r#"<line x1='{x1:.1}' y1='{y1:.1}' x2='{x2:.1}' y2='{y2:.1}' style="{style}"#);
    let element = format!(r#"{start}" {attr}/>"#);
    print_shape(cx, &element, start.len(), (0.0, 0.0), &thickness, &V::Undef)
}

/// Text content with `_x`, `_{xyz}`, `^x` and `^{xyz}` turned into sub/superscripts.
fn svg_text(cx: &Ctx, text: &str) -> String {
    let plain = text_escape(text);
    if !plain.contains(['_', '^']) {
        return plain.into_owned();
    }
    // An escaped character counts as a single one.
    static SUB1: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"_(&amp;|&lt;|[^{])").unwrap());
    static SUP1: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\^(&amp;|&lt;|[^{])").unwrap());
    static SUBN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"_[{]([^}]+)[}]").unwrap());
    static SUPN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\^[{]([^}]+)[}]").unwrap());
    let open = |shift: &str, size: &str| {
        sprintf(
            r#"<tspan baseline-shift="%d%%" font-size="%d%%">"#,
            &[cx.conf.get(shift), cx.conf.get(size)],
        )
    };
    let sub_open = open("sub_baseline_shift", "sub_fontsize");
    let sup_open = open("sup_baseline_shift", "sup_fontsize");
    let mut s = plain.to_string();
    for (rx, open) in [
        (&SUB1, &sub_open),
        (&SUP1, &sup_open),
        (&SUBN, &sub_open),
        (&SUPN, &sup_open),
    ] {
        s = rx
            .replace_all(&s, |c: &regex::Captures| format!("{open}{}</tspan>", &c[1]))
            .into_owned();
    }
    // Overlapping markup such as `_^2` can cut through a tag; show such text as it is.
    if well_formed(&s, &sub_open, &sup_open) {
        s
    } else {
        plain.into_owned()
    }
}

fn well_formed(s: &str, sub_open: &str, sup_open: &str) -> bool {
    let mut depth = 0usize;
    let mut rest = s;
    while let Some(i) = rest.find(['<', '&']) {
        rest = &rest[i..];
        let token = if rest.starts_with(sub_open) {
            depth += 1;
            sub_open
        } else if rest.starts_with(sup_open) {
            depth += 1;
            sup_open
        } else if rest.starts_with("</tspan>") && depth > 0 {
            depth -= 1;
            "</tspan>"
        } else if rest.starts_with("&amp;") {
            "&amp;"
        } else if rest.starts_with("&lt;") {
            "&lt;"
        } else {
            return false;
        };
        rest = &rest[token.len()..];
    }
    depth == 0
}

/// `Circos::SVG::draw_text(%params, angle_offset=>..)`
pub(crate) fn draw_text(cx: &Ctx, p: &super::text::DrawText, angle_offset: f64) -> Result<()> {
    let is_parallel = p.is_parallel.truthy();
    let is_rotated = not_defined_or_one(&p.is_rotated);
    let font = default_font(cx, &p.font);
    let font_name = get_font_name_from_key(cx, &font, "")?;
    let quadrant = angle_quadrant(cx, p.angle)?;
    let text_angle = text_angle_2(cx, p.angle, is_rotated, is_parallel)?;

    let mut angle_offset = angle_offset;
    let mut radius_offset = 0.0;
    if is_parallel {
        angle_offset = 0.0;
        if is_rotated && (quadrant == 1 || quadrant == 2) {
            let file = get_font_file_from_key(cx, &font, "")?;
            radius_offset = get_label_size(cx, &file, p.size.num(), &p.text.str())?.1;
        }
    }
    let anchor = if is_parallel {
        "middle"
    } else if is_rotated && quadrant > 1 {
        "end"
    } else {
        "start"
    };
    let (x, y) = getxypos(cx, p.angle + angle_offset, p.radius + radius_offset)?;
    // The size of the text is also that with characters instead of entities.
    let text = p.text.str();
    let text = expand_entities(&text);
    let svg_text = svg_text(cx, &text);
    let color = if p.color.truthy() {
        p.color.clone()
    } else {
        cx.conf.get("default_font_color").or("black")
    };
    let style = style(
        cx,
        &Style {
            fill_color: color,
            textanchor: anchor.into(),
            ..Default::default()
        },
    )?;
    let element = format!(
        r#"<text x="{x:.1}" y="{y:.1}" font-size="{:.1}px" font-family="{}" style="{style}" transform="rotate({:.1},{x:.1},{y:.1})" {}>{svg_text}</text>"#,
        cx.conf.get("svg_font_scale").num() * p.size.num(),
        attr_escape(&font_name),
        360.0 - text_angle,
        attr_string_without(
            &p.attr,
            &["x", "y", "font-size", "font-family", "transform"]
        ),
    );
    let family = bitmap_family(cx, &font, &font_name)?;
    if family != font_name {
        let attr = |name: &str| format!(r#"font-family="{}""#, attr_escape(name));
        let from = attr(&font_name);
        if let Some(i) = element.find(&from) {
            cx.png_edit(cx.svg.borrow().len() + i, &from, &attr(&family));
        }
    }
    if svg_text.contains("<tspan") {
        // The bitmap has the text as it is written.
        let start = cx.svg.borrow().len() + element.len() - svg_text.len() - "</text>".len();
        cx.png_edit(start, &svg_text, &text_escape(&text));
    }
    cx.printsvg(&element);
    Ok(())
}

/// `Circos::SVG::draw_slice`; `p` holds the original arguments.
pub(crate) fn draw_slice(
    cx: &Ctx,
    p: &super::draw::Slice,
    start_a: f64,
    end_a: f64,
    angle_orientation: &str,
) -> Result<()> {
    let mut st = Style {
        thickness: p.edgestroke.clone(),
        color: p.edgecolor.clone(),
        linecap: "round".into(),
        fill_color: p.fillcolor.clone(),
        ..Default::default()
    };
    let attr = attr_string_without(&p.attr, &["d"]);

    let y01 = p.radius_to_y0.zip(p.radius_to_y1);
    // Callers give either `radius_to` or the `y0`,`y1` pair.
    let has_radius_to = y01.is_none();
    let r0 = p.radius_from;
    let r1 = p.radius_to;
    let mut end_a_mod = end_a;
    if (end_a - start_a).abs() > 359.99 || start_a == end_a {
        end_a_mod -= 0.01;
    }
    let mut d = String::with_capacity(160);
    if has_radius_to && r0 == r1 {
        // A slice of zero width has no fill. Without this the chord would be filled.
        st.fill_color = V::Undef;
        let (x0, y0) = getxypos(cx, start_a, r0)?;
        let (x1, y1) = getxypos(cx, end_a_mod, r0)?;
        let large_arc = u8::from((start_a - end_a_mod).abs() > 180.0);
        let _ = write!(
            d,
            "M {x0:.2},{y0:.2} A{r0:.2},{r0:.2} 0.00 {large_arc},1 {x1:.2},{y1:.2}"
        );
    } else if has_radius_to && end_a == start_a {
        let (x0, y0) = getxypos(cx, start_a, r0)?;
        let (x1, y1) = getxypos(cx, end_a, r1)?;
        let _ = write!(d, "M {x0:.2},{y0:.2} L {x1:.2},{y1:.2} ");
    } else {
        let large_arc = u8::from((start_a - end_a).abs() > 180.0);
        let sweep = u8::from(end_a > start_a);
        let (x0, y0) = getxypos(cx, start_a, r0)?;
        let (x1, y1) = getxypos(cx, end_a_mod, r0)?;
        let _ = write!(
            d,
            "M{x0:.3},{y0:.3} A{r0:.3},{r0:.3} 40.000 {large_arc},{sweep} {x1:.3},{y1:.3}"
        );
        if let Some((mut ry0, mut ry1)) = y01 {
            // required for flipped orientation
            if angle_orientation.contains("counter") {
                std::mem::swap(&mut ry0, &mut ry1);
            }
            let (x2, y2) = getxypos(cx, end_a_mod, ry1)?;
            let (x3, y3) = getxypos(cx, start_a, ry0)?;
            let _ = write!(d, " L{x2:.3},{y2:.3} L{x3:.3},{y3:.3} Z");
        } else {
            let (x2, y2) = getxypos(cx, end_a_mod, r1)?;
            let (x3, y3) = getxypos(cx, start_a, r1)?;
            let _ = write!(
                d,
                " L{x2:.3},{y2:.3} A{r1:.3},{r1:.3} 0.000 {large_arc},{} {x3:.3},{y3:.3} Z",
                1 - sweep
            );
        }
        // Drawn instead of the solid fill, as on the bitmap.
        if p.pattern.truthy() && !p.pattern.eq_str("solid") {
            st.pattern = p.pattern.clone();
        }
    }
    let style = style(cx, &st)?;
    let element = format!(r#"<path d="{d}" style="{style}" {attr}/>"#);
    let (r1, r2) = y01.unwrap_or((r1, r1));
    let mut height = (r1 - r0).abs().max((r2 - r0).abs());
    if y01.is_some() {
        // The outer side is a straight line, which is off the arc.
        height += r0.abs() * (1.0 - ((end_a - start_a) * DEG2RAD / 2.0).cos());
    }
    let arc = (end_a - start_a).abs() * DEG2RAD * r0.abs().max(r1.abs()).max(r2.abs());
    let width = arc.min(height);
    let end = r#"<path d="" style=""#.len() + d.len() + style.len();
    print_shape(
        cx,
        &element,
        end,
        (width, width),
        &p.edgestroke,
        &st.fill_color,
    )
}

/// Characters that XML 1.0 cannot represent, not even escaped.
fn is_xml_char(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\r') || (c >= ' ' && !matches!(c, '\u{FFFE}' | '\u{FFFF}'))
}

/// Escape text for XML content/attribute values.
pub(crate) fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars().filter(|&c| is_xml_char(c)) {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' if out.ends_with("]]") => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            c => out.push(c),
        }
    }
    out
}

/// Text content: every `&` is escaped, quotes are left alone.
fn text_escape(s: &str) -> Cow<'_, str> {
    if s.chars().all(|c| is_xml_char(c) && c != '&' && c != '<') && !s.contains("]]>") {
        return Cow::Borrowed(s);
    }
    let mut out = String::with_capacity(s.len() + 8);
    for c in s.chars().filter(|&c| is_xml_char(c)) {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' if out.ends_with("]]") => out.push_str("&gt;"),
            c => out.push(c),
        }
    }
    Cow::Owned(out)
}

/// Colors of a pattern: of its lines, which are black in the definition, and between them. The
/// parameter for the fill color can have both, e.g. `black:red,white:yellow`.
pub(super) struct PatternColors {
    pub lines: V,
    gaps: [u8; 3],
}
impl PatternColors {
    pub(super) fn new(cx: &Ctx, color: &V, has_pattern: bool) -> Result<Self> {
        const WHITE: [u8; 3] = [255; 3];
        let mut colors = PatternColors {
            lines: color.clone(),
            gaps: WHITE,
        };
        if !has_pattern {
            return Ok(colors);
        }
        colors.gaps = image_background(cx)?.unwrap_or(WHITE);
        let map = color.opt_str().unwrap_or_default();
        if map.contains(':') {
            for (old, new) in map.split(',').filter_map(|pair| pair.split_once(':')) {
                let new = V::from(new.trim());
                match rgb_color(cx, &old.trim().into())? {
                    WHITE => colors.gaps = rgb_color(cx, &new)?,
                    [0, 0, 0] => colors.lines = new,
                    _ => {}
                }
            }
            if colors.lines.str() == map {
                colors.lines = "black".into();
            }
        }
        Ok(colors)
    }
}

/// Color of the background; None if there is none, or an image.
fn image_background(cx: &Ctx) -> Result<Option<[u8; 3]>> {
    let bg = cx.conf.path(&["image", "background"]);
    let name = bg.str().to_lowercase();
    let is_color = lookup(cx, &name)?.is_some() || is_definition(cx, &name);
    if !is_color || rgb_color_opacity(cx, &bg)? == 0.0 {
        return Ok(None);
    }
    Ok(Some(rgb_color(cx, &bg)?))
}

/// A pattern definition with a background in color `gaps`, like that of the tiles for bitmaps.
/// Otherwise what is below the element shows, such as the other bars of a stacked histogram.
fn opaque_pattern(def: &str, gaps: [u8; 3]) -> Cow<'_, str> {
    static TAG: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^\s*<pattern\b[^>]*[^/>]>").unwrap());
    static RECT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<rect\b[^>]*>").unwrap());
    static SIZE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"\s(width|height)\s*=\s*["']\s*([0-9.]+)\s*(px|%)?\s*["']"#).unwrap()
    });
    // Width and height, of 100 % as that of the tile
    let size = |tag: &str, tile: Option<(f64, f64)>| -> Option<(f64, f64)> {
        let find = |name: &str, whole: Option<f64>| {
            let c = SIZE.captures_iter(tag).find(|c| &c[1] == name)?;
            let n: f64 = c[2].parse().ok()?;
            match c.get(3).map(|unit| unit.as_str()) {
                Some("%") => Some(whole? * n / 100.0),
                _ => Some(n),
            }
        };
        Some((
            find("width", tile.map(|t| t.0))?,
            find("height", tile.map(|t| t.1))?,
        ))
    };
    let Some(tag) = TAG.find(def) else {
        return def.into();
    };
    let Some(tile) = size(tag.as_str(), None) else {
        return def.into();
    };
    let covers = |rect: regex::Match| {
        size(rect.as_str(), Some(tile)).is_some_and(|(w, h)| w >= tile.0 && h >= tile.1)
    };
    if RECT.find_iter(def).any(covers) {
        return def.into();
    }
    let (start, rest) = def.split_at(tag.end());
    let ((w, h), [r, g, b]) = (tile, gaps);
    format!(r#"{start}<rect width="{w}" height="{h}" style="fill:rgb({r},{g},{b})" />{rest}"#)
        .into()
}

/// The definition of a pattern in the configuration, with a background
pub(super) fn default_pattern(cx: &Ctx, def: &str) -> Result<String> {
    let gaps = PatternColors::new(cx, &V::Undef, true)?.gaps;
    Ok(opaque_pattern(def, gaps).into_owned())
}

/// `checker` and `checker-sparse`, whose tiles of 10 x 10 are rotated by 45 degrees, with diagonal
/// lines in a tile of 14 x 14.
pub(super) fn unrotated_pattern(def: &str) -> Option<String> {
    static RX: LazyLock<Regex> = LazyLock::new(|| {
        let line = |x: u8, y: u8| {
            format!(
                r#"<line x1="0" y1="0" x2="{x}" y2="{y}" style="stroke:([^";]*);stroke-width:([0-9.]+)" />"#
            )
        };
        Regex::new(&format!(
            r#"^(<pattern id="[^"]*") width="10" height="10" patternTransform="rotate\(45 0 0\)" patternUnits="userSpaceOnUse"><rect width="10" height="10" style="fill:([^"]*)" />{}{}</pattern>\s*$"#,
            line(10, 0),
            line(0, 10)
        ))
        .unwrap()
    });
    let c = RX.captures(def)?;
    // One half of each line is outside of the original tile. The short lines are the corners of
    // the diagonals of adjacent tiles.
    let line = |d: &str, color: &str, width: &str| {
        let width = width.parse::<f64>().unwrap_or(0.0) / 2.0;
        format!(r#"<path d="{d}" style="fill:none;stroke:{color};stroke-width:{width}" />"#)
    };
    Some(format!(
        r#"{} width="14" height="14" patternUnits="userSpaceOnUse"><rect width="14" height="14" style="fill:{}" />{}{}</pattern>"#,
        &c[1],
        &c[2],
        line("M-4,-4 L18,18 M10,-4 L18,4 M-4,10 L4,18", &c[3], &c[4]),
        line("M18,-4 L-4,18 M4,-4 L-4,4 M18,10 L10,18", &c[5], &c[6]),
    ))
}

/// Identifier of fill pattern `name` in the given colors, like the tiles that upstream uses for
/// bitmaps. The definition is written at the end of the document. None if the pattern only has a
/// tile.
pub(super) fn tinted_pattern(
    cx: &Ctx,
    name: &str,
    colors: &PatternColors,
) -> Result<Option<String>> {
    static ID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"\bid="[^"]*""#).unwrap());
    let (color, gaps) = (&colors.lines, colors.gaps);
    let mut def = cx.fetch_conf(&["patterns", "svg", name]).str();
    if def.is_empty() {
        // Upstream has tiles for these patterns, but no SVG definitions.
        let tile = cx.fetch_conf(&["patterns", name]).str();
        let size = match tile.rsplit('/').next() {
            Some("dots.png") => 6,
            Some("dots-sparse.png") => 12,
            _ => return Ok(None),
        };
        def = format!(
            r#"<pattern id="" width="{size}" height="{size}" patternUnits="userSpaceOnUse"><path d="M3,3 h3 v3 h-3 Z" style="fill:black" /></pattern>"#
        )
        .into();
    } else if !color.truthy() || !def.contains("<pattern") {
        return Ok(Some(name.into()));
    }
    let [r, g, b] = if color.truthy() {
        rgb_color(cx, color)?
    } else {
        [0; 3]
    };
    let default_gaps = image_background(cx)?.unwrap_or([255; 3]);
    if [r, g, b] == [0; 3] && gaps == default_gaps && def.contains(&format!("id=\"{name}\"")) {
        return Ok(Some(name.into())); // black as defined
    }
    let mut id = format!("{name}-{r}-{g}-{b}");
    if gaps != default_gaps {
        let _ = write!(id, "-{}-{}-{}", gaps[0], gaps[1], gaps[2]);
    }
    let mut tinted = cx.patterns.tinted.borrow_mut();
    if !tinted.contains_key(&id) {
        let new = format!(r#"id="{}""#, attr_escape(&id));
        let def = def.replace(":black", &format!(":rgb({r},{g},{b})"));
        let def = opaque_pattern(&def, gaps);
        let def = ID.replace(&def, regex::NoExpand(&new));
        tinted.insert(id.clone(), def.into_owned());
    }
    Ok(Some(id))
}

/// Attribute values are emitted as given, so entities written by the user stay intact.
pub(super) fn attr_escape(s: &str) -> Cow<'_, str> {
    if s.chars()
        .all(|c| is_xml_char(c) && !matches!(c, '&' | '<' | '"'))
    {
        return Cow::Borrowed(s);
    }
    static ENTITY: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"&(?:(?:amp|lt|gt|quot|apos|#[0-9]{1,7}|#x[0-9A-Fa-f]{1,6});)?").unwrap()
    });
    let mut out = String::with_capacity(s.len() + 8);
    let mut pos = 0;
    for m in ENTITY.find_iter(s) {
        out.push_str(&xml_escape(&s[pos..m.start()]));
        let e = m.as_str();
        out.push_str(if e == "&" || !valid_char_ref(e) {
            "&amp;"
        } else {
            e
        });
        pos = if e == "&" || !valid_char_ref(e) {
            m.start() + 1
        } else {
            m.end()
        };
    }
    out.push_str(&xml_escape(&s[pos..]));
    Cow::Owned(out)
}

/// False for numeric references to characters that do not exist in XML.
fn valid_char_ref(e: &str) -> bool {
    let Some(n) = e.strip_prefix("&#") else {
        return true;
    };
    let n = n.trim_end_matches(';');
    let code = match n.strip_prefix('x') {
        Some(h) => u32::from_str_radix(h, 16),
        None => n.parse(),
    };
    code.ok().and_then(char::from_u32).is_some_and(is_xml_char)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cx() -> Ctx {
        let cx = Ctx::new(Default::default(), false);
        for (k, v) in [
            ("sub_baseline_shift", -40),
            ("sub_fontsize", 90),
            ("sup_baseline_shift", 40),
            ("sup_fontsize", 90),
        ] {
            cx.conf.set(k, v);
        }
        cx.svg_make.set(true);
        cx
    }

    #[test]
    fn background_of_patterns() {
        let count = |def: &str| opaque_pattern(def, [1, 2, 3]).matches("rgb(1,2,3)").count();
        assert_eq!(
            count(r#"<pattern id="a" width="8" height="6"><g/></pattern>"#),
            1
        );
        assert_eq!(
            count(r#"<pattern height='6px' id="a" width='8px'><g/></pattern>"#),
            1
        );
        let rect = |size: &str| {
            count(&format!(
                r#"<pattern id="a" width="8" height="6"><rect {size}/></pattern>"#
            ))
        };
        assert_eq!(rect(r#"width="2" height="2""#), 1);
        assert_eq!(rect(r#"x="0" height="6" width="8""#), 0);
        assert_eq!(rect(r#"width="100%" height="100%""#), 0);
        assert_eq!(count(r#"<pattern id="a" width="8"/>"#), 0);
    }

    #[test]
    fn sub_and_superscripts() {
        let cx = cx();
        let sub = |s: &str| format!(r#"<tspan baseline-shift="-40%" font-size="90%">{s}</tspan>"#);
        let sup = |s: &str| format!(r#"<tspan baseline-shift="40%" font-size="90%">{s}</tspan>"#);
        for (text, want) in [
            ("x>\"y\"&amp;", "x>\"y\"&amp;amp;".to_string()),
            ("H_2O", format!("H{}O", sub("2"))),
            ("n_{ij}^2", format!("n{}{}", sub("ij"), sup("2"))),
            ("a_{b^c}", format!("a{}", sub(&format!("b{}", sup("c"))))),
            ("a_&b^<", format!("a{}b{}", sub("&amp;"), sup("&lt;"))),
            // no valid markup for these
            ("a_^2", "a_^2".to_string()),
            ("^_2", "^_2".to_string()),
            ("trailing_", "trailing_".to_string()),
            ("bell\u{7}", "bell".to_string()),
        ] {
            assert_eq!(svg_text(&cx, text), want, "{text}");
        }
    }

    #[test]
    fn attributes_are_well_formed() {
        let attr = V::hash_of([
            ("id", "a&b<\"c\"".into()),
            ("class", "x &amp; y &#65; &#0; &bad;".into()),
            ("xlink:title", "t".into()),
            ("foo:x", "undeclared prefix".into()),
            ("a b", "not a name".into()),
            ("style", "duplicate".into()),
        ]);
        assert_eq!(
            attr_string_without(&attr, &[]),
            r#"class="x &amp; y &#65; &amp;#0; &amp;bad;" id="a&amp;b&lt;&quot;c&quot;" xlink:title="t""#
        );
        assert_eq!(attr_string_without(&V::Undef, &[]), "");
        assert_eq!(xml_escape("a&amp;<\""), "a&amp;amp;&lt;&quot;");
    }

    #[test]
    fn shapes() {
        let cx = cx();
        let u = V::Undef;
        draw_polygon(
            &cx,
            &[(1.0, 2.5), (3.0, -4.0)],
            &u,
            &u,
            &u,
            &"round".into(),
            &u,
        )
        .unwrap();
        draw_circle(
            &cx,
            (10.0, 20.25),
            5.0,
            &u,
            &u,
            &u,
            &V::hash_of([("id", 7.into())]),
        )
        .unwrap();
        draw_circle(&cx, (10.0, 20.0), 0.0, &u, &u, &u, &u).unwrap();
        assert_eq!(
            *cx.svg.borrow(),
            "<polygon points=\"1,2.5 3,-4\" style=\"stroke-linecap:round;fill:none;\" />\n\
             <circle cx='10.0' cy='20.2' r='5.0' style=\"fill:none;\" id=\"7\"/>\n"
        );
    }
}
