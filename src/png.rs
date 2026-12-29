//! Rasterisation of the SVG document. Upstream draws the bitmap separately with GD.
use regex::Regex;
use resvg::tiny_skia::{Rect, Transform};
use resvg::usvg::{self, FontFamily};
use skrifa::raw::{FontRef, types::NameId};
use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::{Arc, LazyLock};

/// Largest image that is rendered, in pixels (4 bytes each while rendering). Upstream makes
/// images of 9 million.
const MAX_PIXELS: u64 = 1 << 28;
/// Largest width or height
const MAX_SIDE: u32 = 1 << 16;

/// Largest embedded image or pattern tile, in pixels
const MAX_EMBEDDED: f64 = (1u32 << 26) as f64;
/// Largest distance from the origin at which something is drawn, in pixels. The rasteriser
/// panics from 5.3e8 on.
const MAX_COORD: f32 = 1e8;

/// `font-family` used in the document and the contents of the font file.
pub(crate) type NamedFont = (String, Arc<Vec<u8>>);

/// The given fonts, selected by the given name or PostScript name. System fonts are not consulted.
struct Fonts {
    files: Vec<Arc<Vec<u8>>>,
    by_name: HashMap<String, u64>,
}

impl Fonts {
    fn new(fonts: &[NamedFont]) -> Self {
        let mut by_name = HashMap::new();
        for (i, (alias, _)) in fonts.iter().enumerate() {
            by_name.entry(alias.clone()).or_insert(i as u64);
        }
        for (i, (_, data)) in fonts.iter().enumerate() {
            let font = FontRef::from_index(data, 0).ok();
            let name =
                font.and_then(|f| crate::circos::font::find_name(&f, NameId::POSTSCRIPT_NAME));
            if let Some(name) = name {
                by_name.entry(name).or_insert(i as u64);
            }
        }
        let files = fonts.iter().map(|f| f.1.clone()).collect();
        Fonts { files, by_name }
    }
}

impl usvg::FontResolver for Fonts {
    fn select_font(&self, font: &usvg::Font) -> Option<usvg::FontKey> {
        let named = font.families().iter().find_map(|f| match f {
            FontFamily::Named(name) => self.by_name.get(name).copied(),
            _ => None,
        });
        named
            .or((!self.files.is_empty()).then_some(0))
            .map(usvg::FontKey)
    }
    /// None: like GD, draw the missing glyph of the selected font.
    fn select_fallback(
        &self,
        _: char,
        _: &usvg::Font,
        _: &[usvg::FontKey],
    ) -> Option<usvg::FontKey> {
        None
    }
    fn load(&self, key: usvg::FontKey) -> Option<usvg::FontData> {
        let data = self.files.get(usize::try_from(key.0).ok()?)?.clone();
        Some(usvg::FontData { data, index: 0 })
    }
}

/// Error if the rasteriser would panic or take an excessive amount of memory for a node of
/// `group`. `outer` maps the root of `group` to the image.
fn check_nodes(group: &usvg::Group, outer: Transform) -> Result<(), String> {
    for node in group.children() {
        let ts = outer.pre_concat(node.abs_transform());
        let (kind, bounds, margin) = match node {
            usvg::Node::Group(g) => {
                if let Some(c) = g.clip_path() {
                    check_nodes(c.root(), ts.pre_concat(c.transform()))?;
                    if let Some(c2) = c.clip_path() {
                        check_nodes(c2.root(), ts.pre_concat(c2.transform()))?;
                    }
                }
                for m in [g.mask(), g.mask().and_then(|m| m.mask())] {
                    m.map_or(Ok(()), |m| check_nodes(m.root(), ts))?;
                }
                check_nodes(g, outer)?;
                continue;
            }
            usvg::Node::Text(t) => {
                check_nodes(t.flattened(), outer)?;
                continue;
            }
            usvg::Node::Image(i) => {
                let (w, h) = (i.size().width(), i.size().height());
                match i.kind() {
                    usvg::ImageKind::SVG(tree) => check_nodes(tree.root(), ts)?,
                    _ => check_pixels("embedded image", w, h)?,
                }
                ("image", Rect::from_xywh(0.0, 0.0, w, h), 0.0)
            }
            usvg::Node::Path(p) => {
                let paints = [p.fill().map(|f| f.paint()), p.stroke().map(|s| s.paint())];
                for paint in paints.into_iter().flatten() {
                    if let usvg::Paint::Pattern(p) = paint {
                        let (sx, sy) = ts.pre_concat(p.transform()).get_scale();
                        let (w, h) = (p.rect().width() * sx, p.rect().height() * sy);
                        check_pixels("pattern", w, h)?;
                        check_nodes(p.root(), Transform::from_scale(sx, sy))?;
                    }
                }
                // Mitred corners are the furthest that a stroke gets from its path.
                let margin = p.stroke().map_or(0.0, |s| {
                    s.width().get() * s.miterlimit().get().max(2.0) / 2.0
                });
                ("shape", Some(p.data().bounds()), margin)
            }
        };
        let bounds = bounds
            .and_then(|b| {
                let (l, t) = (b.left() - margin, b.top() - margin);
                Rect::from_ltrb(l, t, b.right() + margin, b.bottom() + margin)
            })
            .and_then(|b| b.transform(ts));
        let far = |b: Rect| {
            let furthest = [b.left(), b.top(), b.right(), b.bottom()]
                .into_iter()
                .fold(0.0f32, |m, x| m.max(x.abs()));
            (furthest > MAX_COORD).then(|| format!("{furthest:e}"))
        };
        if let Some(x) = bounds.map_or(Some("infinitely many".into()), far) {
            return Err(format!(
                "A {kind} reaches {x} pixels away from the image, which is too far to render. Check radius, size and thickness parameters."
            ));
        }
    }
    Ok(())
}

fn check_pixels(what: &str, width: f32, height: f32) -> Result<(), String> {
    if f64::from(width) * f64::from(height) <= MAX_EMBEDDED {
        return Ok(());
    }
    Err(format!(
        "The {what} of {width} x {height} pixels is too large to render."
    ))
}

/// `usvg` accepts 1,000,000 elements. Large documents are rendered in parts, which also saves memory.
const MAX_ELEMENTS: usize = 100_000;

/// Call `draw` for documents that draw consecutive parts of `svg`.
fn in_parts(svg: &str, mut draw: impl FnMut(&str) -> Result<(), String>) -> Result<(), String> {
    let elements = |s: &str| s.matches('<').count() - s.matches("</").count();
    if elements(svg) <= MAX_ELEMENTS {
        return draw(svg);
    }
    // The definitions are at the end.
    let Some((drawing, defs)) = svg.rfind("<defs>").map(|i| svg.split_at(i)) else {
        return draw(svg);
    };
    // What follows, like the overlay of the image map, is drawn once.
    let Some((defs, tail)) = defs.find("</defs>").map(|i| defs.split_at(i + 7)) else {
        return draw(svg);
    };
    let Some(start) = drawing.find("<svg ").and_then(|i| {
        let end = drawing[i..].find('>')?;
        Some(i + end + 1)
    }) else {
        return draw(svg);
    };
    let (head, body) = drawing.split_at(start);
    let mut open: Vec<&str> = Vec::new();
    let mut part = head.to_string();
    let mut n = 0;
    for line in body.split_inclusive('\n') {
        // Lines of a label can start with anything but these.
        let new_element = ["<path ", "<line ", "<polygon ", "<circle ", "<text ", "<g "];
        if n >= MAX_ELEMENTS && new_element.iter().any(|e| line.starts_with(e)) {
            part.push_str(&"</g>".repeat(open.len()));
            part.push_str(defs);
            part.push_str("</svg>");
            draw(&part)?;
            part.clear();
            part.push_str(head);
            part.extend(open.iter().copied());
            n = 0;
        }
        if line.starts_with("<g ") {
            open.push(line);
        } else if line.starts_with("</g>") {
            open.pop();
        }
        n += elements(line);
        part.push_str(line);
    }
    part.push_str(defs);
    part.push_str(tail);
    draw(&part)
}

/// Length of a text element. For several, the sum of the squares is limited.
const MAX_TEXT: usize = 30_000;

/// Transparent bitmap
fn new_pixmap(size: resvg::tiny_skia::IntSize) -> Result<resvg::tiny_skia::Pixmap, String> {
    let (width, height) = (size.width(), size.height());
    let pixels = u64::from(width) * u64::from(height);
    let too_large = || format!("An image of {width} x {height} pixels is too large to render.");
    if width.max(height) > MAX_SIDE || pixels > MAX_PIXELS {
        return Err(too_large());
    }
    let bytes = pixels as usize * 4;
    let mut data = Vec::new();
    data.try_reserve_exact(bytes).map_err(|_| too_large())?;
    data.resize(bytes, 0u8);
    resvg::tiny_skia::Pixmap::from_vec(data, size).ok_or_else(too_large)
}

/// Render `svg` with the given fonts to PNG.
pub(crate) fn render_png(svg: &str, fonts: &[NamedFont], smooth: bool) -> Result<Vec<u8>, String> {
    // Names that are not CSS identifiers, or have a meaning in CSS, would not be recognised.
    const CSS: [&str; 8] = [
        "serif",
        "sans-serif",
        "monospace",
        "cursive",
        "fantasy",
        "inherit",
        "initial",
        "unset",
    ];
    let mut svg = Cow::Borrowed(svg);
    let mut fonts = fonts.to_vec();
    for (i, (name, _)) in fonts.iter_mut().enumerate() {
        let plain = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
        if !name.starts_with(|c: char| c.is_ascii_alphabetic())
            || !name.chars().all(plain)
            || CSS.iter().any(|c| name.eq_ignore_ascii_case(c))
        {
            let id = format!("circos-font-{i}");
            let family = |n: &str| format!("font-family=\"{n}\"");
            let escaped = crate::circos::svg::xml_escape(name).to_string();
            svg = svg.replace(&family(&escaped), &family(&id)).into();
            *name = id;
        }
    }
    // Arcs are split into more curves the larger they are, already while reading the document.
    static HUGE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"\bd="[^"]*\d{13}"#).unwrap());
    if HUGE.is_match(&svg) {
        return Err(
            "A shape is too large to render. Check radius, size and thickness parameters.".into(),
        );
    }
    // The time of the layout is quadratic in the length of a text.
    let mut work = 0;
    for text in svg.split("<text ").skip(1) {
        let n = text.find("</text>").unwrap_or(text.len());
        if n > 1000 {
            work += n * n; // short ones do not matter
        }
        if work > MAX_TEXT * MAX_TEXT {
            return Err(format!(
                "The labels are too long to render. A label can have {MAX_TEXT} characters."
            ));
        }
    }
    let options = usvg::Options {
        shape_rendering: if smooth {
            usvg::ShapeRendering::GeometricPrecision
        } else {
            usvg::ShapeRendering::CrispEdges
        },
        ..Default::default()
    };
    let fonts = Fonts::new(&fonts);
    let resolvers = usvg::Resolvers {
        // Images are embedded; do not open files that injected markup refers to.
        image_href: usvg::ImageHrefResolver {
            resolve_data: usvg::ImageHrefResolver::default_data_resolver(),
            resolve_string: Box::new(|_, _, _| None),
        },
        font: &fonts,
    };
    let mut pixmap: Option<resvg::tiny_skia::Pixmap> = None;
    in_parts(&svg, |part| {
        let tree = usvg::Tree::from_str(part, &options, &resolvers)
            .map_err(|e| format!("Cannot render the SVG document: {e}"))?;
        check_nodes(tree.root(), Transform::default())?;
        let pixmap = match &mut pixmap {
            Some(p) => p,
            None => pixmap.insert(new_pixmap(tree.size().to_int_size())?),
        };
        resvg::render(&tree, Default::default(), &mut pixmap.as_mut());
        Ok(())
    })?;
    let pixmap = pixmap.ok_or("Cannot render the SVG document")?;
    let (width, height) = (pixmap.width(), pixmap.height());
    encode(pixmap.take_demultiplied(), width, height).map_err(|e| format!("Cannot encode PNG: {e}"))
}

/// Encode RGBA pixels, without the alpha channel if they are all opaque.
fn encode(mut data: Vec<u8>, width: u32, height: u32) -> Result<Vec<u8>, png::EncodingError> {
    let opaque = data.as_chunks::<4>().0.iter().all(|p| p[3] == 255);
    if opaque {
        for i in 0..data.len() / 4 {
            data.copy_within(4 * i..4 * i + 3, 3 * i);
        }
        data.truncate(data.len() / 4 * 3);
    }
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, width, height);
    encoder.set_color(if opaque {
        png::ColorType::Rgb
    } else {
        png::ColorType::Rgba
    });
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(&data)?;
    writer.finish()?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::circos::ctx::Ctx;

    fn font(name: &str) -> NamedFont {
        let cx = Ctx::new(Default::default(), false);
        let data = cx
            .read_file(&format!("<circos>/fonts/modern/{name}"))
            .unwrap();
        (format!("alias of {name}"), Arc::new(data))
    }
    fn decode(data: &[u8]) -> (u32, u32, png::ColorType, Vec<u8>) {
        let mut r = png::Decoder::new(std::io::Cursor::new(data))
            .read_info()
            .unwrap();
        let mut buf = vec![0; r.output_buffer_size().unwrap()];
        let i = r.next_frame(&mut buf).unwrap();
        (i.width, i.height, i.color_type, buf)
    }
    fn text(family: &str, body: &str) -> String {
        format!(
            r#"<?xml version="1.0" encoding="utf-8" standalone="no"?>
<!DOCTYPE svg PUBLIC "-//W3C//DTD SVG 1.1//EN" "http://www.w3.org/Graphics/SVG/1.1/DTD/svg11.dtd">
<svg width="200px" height="100px" version="1.1" xmlns="http://www.w3.org/2000/svg">
<rect x="0" y="0" width="200px" height="100px" style="fill:rgb(255,255,255);"/>
<text x="10.0" y="60.0" font-size="40.0px" font-family="{family}" style="text-anchor:start;fill:rgb(0,0,0);" transform="rotate(360.0,10.0,60.0)" >{body}</text>
</svg>"#
        )
    }

    #[test]
    fn fonts_are_selected_by_postscript_name() {
        let fonts = [font("cmunbmr.ttf"), font("cmunbbx.otf")];
        let render =
            |family: &str, body: &str| render_png(&text(family, body), &fonts, true).unwrap();
        let regular = render("CMUBright-Roman", "chr1");
        let (w, h, color, pixels) = decode(&regular);
        assert_eq!((w, h, color), (200, 100, png::ColorType::Rgb));
        assert!(pixels.iter().any(|&p| p < 50));
        assert_ne!(regular, render("CMUBright-Bold", "chr1"));
        assert_eq!(regular, render("Unknown", "chr1"));
        assert!(render("CMUBright-Bold", "chr1") == render("alias of cmunbbx.otf", "chr1"));

        let row = |png: &[u8]| decode(png).3.iter().position(|&p| p < 128).unwrap() / 600;
        let shifted = r#"<tspan baseline-shift="50%" font-size="60%">1</tspan>"#;
        let plain = r#"<tspan font-size="60%">1</tspan>"#;
        let up = row(&render("CMUBright-Roman", plain)) - row(&render("CMUBright-Roman", shifted));
        assert!((11..=13).contains(&up), "{up}");
    }

    #[test]
    fn transparency_is_kept() {
        let svg = r#"<svg width="4px" height="2px" xmlns="http://www.w3.org/2000/svg"><rect x="0" y="0" width="2" height="2" style="fill:rgb(255,0,0);"/></svg>"#;
        let (w, h, color, pixels) = decode(&render_png(svg, &[], true).unwrap());
        assert_eq!((w, h, color), (4, 2, png::ColorType::Rgba));
        assert_eq!(pixels[..4], [255, 0, 0, 255]);
        assert_eq!(pixels[12..16], [0, 0, 0, 0]);
    }

    #[test]
    fn unusable_documents_are_errors() {
        let svg = |w: &str| {
            format!(r#"<svg width="{w}" height="{w}" xmlns="http://www.w3.org/2000/svg"/>"#)
        };
        for w in ["1000000px", "30000px", "1e30px", "0px", "-5px"] {
            assert!(render_png(&svg(w), &[], true).is_err(), "{w}");
        }
        assert!(render_png(&text("x", "a < b"), &[], true).is_err());
        assert!(render_png("", &[], true).is_err());
    }

    #[test]
    fn what_the_rasteriser_cannot_handle_is_an_error() {
        let svg = |defs: &str, body: &str| {
            let body = format!(
                r#"<svg width="50px" height="50px" xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink"><defs>{defs}</defs>{body}</svg>"#
            );
            render_png(&body, &[font("cmunbbx.otf")], true)
        };
        let far = |x: &str| {
            let red = "style=\"fill:rgb(255,0,0);stroke-width:1;stroke:rgb(0,0,0);\"";
            [
                format!(r#"<path d="M0,0 L{x},9 L{x},50 L3,40 Z" {red}/>"#),
                format!(r#"<path d="M0,0 L9,9 L3,9" style="stroke:red;stroke-width:{x};"/>"#),
                format!(r#"<text x="0" y="20" font-size="{x}px">a</text>"#),
                format!(r#"<g clip-path="url(#c)"><circle r="9" {red}/></g>"#),
                r#"<rect width="9" height="9" style="fill:url(#p);"/>"#.to_string(),
            ]
            .map(|e| {
                let defs = format!(
                    r#"<clipPath id="c"><rect width="{x}" height="{x}"/></clipPath><pattern id="p" patternUnits="userSpaceOnUse" width="9" height="9"><rect width="{x}" height="{x}"/></pattern>"#
                );
                svg(&defs, &e)
            })
        };
        for (i, r) in far("1000000").into_iter().enumerate() {
            assert!(r.is_ok(), "{i} {r:?}");
        }
        for (i, r) in far("1000000000").into_iter().enumerate() {
            assert!(r.unwrap_err().contains("pixels away"), "{i}");
        }
        let tile = r#"<pattern id="p" patternUnits="userSpaceOnUse" width="99999" height="99999"><rect width="9" height="9"/></pattern>"#;
        let filled = r#"<rect width="9" height="9" style="fill:url(#p);"/>"#;
        assert!(svg(tile, filled).unwrap_err().contains("too large"));
        // The header of a PNG file with 60000 x 60000 pixels
        let image = r#"<image width="9" height="9" xlink:href="data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAA6mAAAOpgAQAAAAAAAAAA"/>"#;
        assert!(svg("", image).unwrap_err().contains("too large"));
    }
}
