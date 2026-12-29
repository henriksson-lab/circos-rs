//! Circos.pm run: setup, ideogram drawing and output.
use super::colors::{
    allocate_color, allocate_colors, color_exists, fetch_color, find_transparent, rgb_color_opacity,
};
use super::configuration::{
    dump_config, loadconfiguration, populateconfiguration, validateconfiguration,
};
use super::constants::VERSION;
use super::ctx::Ctx;
use super::debug::{dbg_group, debug_or_group, printinfo, register_debug_groups};
use super::draw::{Slice, draw_axis_break, slice};
use super::error::{Error, Result, fatal_error};
use super::error_table::ERROR;
use super::expression::eval_expression;
use super::font::{get_font_file_from_key, get_label_size};
use super::highlight::draw_highlights;
use super::io::read_data_file;
use super::karyotype::{read_karyotype, sort_karyotype, validate_karyotype};
use super::layout::{
    get_ideogram_radius, get_set_middle, getanglepos, getrelpos_scaled,
    register_chromosomes_radius, run_ideograms,
};
use super::links::run_links;
use super::plots::run_plots;
use super::rule::{apply_rules_to_track, make_rule_list};
use super::svg::{Style, style, xml_escape};
use super::text::{DrawText, draw_text};
use super::ticks::draw_ticks;
use super::track::{make_tracks, parse_parameters};
use super::unit::{unit_parse, unit_strip};
use super::url::format_url;
use super::utils::{
    add_thousands_separator, hide, locate_file, locate_file_opt, make_list, seek_parameter,
    seek_parameter_glob, show, use_set,
};
use crate::perl::{IntSpan, V, fmt_num, num::round, sprintf};
use regex::Regex;
use std::sync::LazyLock;

pub(crate) const VERSION_DATE: &str = "25 August 2025";

/// Where `run` decided the output goes.
#[derive(Debug, Clone, Default)]
pub(crate) struct Outputs {
    pub svg: Option<String>,
    pub png: Option<String>,
    pub map: Option<String>,
    /** complete HTML of the image map */
    pub map_html: String,
    /** SVG elements drawn on the PNG only (image map overlay) */
    pub png_overlay: String,
    /** text of `-cdump`; nothing is drawn in that case */
    pub config_dump: Option<String>,
}

/// `Circos->run(%OPT)`; `cx.opt` holds the options. Fills `cx.svg`, `cx.map_elements`.
pub(crate) fn run(cx: &Ctx) -> Result<Outputs> {
    let opt = &cx.opt;
    let conf = &cx.conf;
    if let Some(e) = opt.get("fakeerror").opt_str() {
        fake_error(cx, &e)?;
        return Ok(Outputs::default());
    }

    if !register_debug_groups(cx)? {
        return Ok(Outputs::default());
    }

    dbg_group!(
        cx,
        "summary",
        format!(
            "welcome to circos v{VERSION} {VERSION_DATE} (circos-rs {})",
            env!("CARGO_PKG_VERSION")
        )
    );
    dbg_group!(
        cx,
        "summary",
        format!(
            "current working directory {}",
            std::env::current_dir().unwrap_or_default().display()
        )
    );
    dbg_group!(
        cx,
        "summary",
        format!(
            "command circos-rs {}",
            opt.get("_argv").or("[no flags]").str()
        )
    );

    let mut cfile = opt.get("configfile");
    if cfile.truthy() {
        dbg_group!(cx, "summary", "loading configuration from file", &cfile);
    } else {
        dbg_group!(cx, "summary", "guessing configuration file");
        cfile = locate_file_opt(cx, "circos.conf", "main_configuration")?.into();
        if !cfile.truthy() {
            return Err(fatal_error(cx, "configuration", "missing", &[]));
        }
    }
    let cfile = cfile.str();
    loadconfiguration(cx, &cfile)?;
    conf.set("configfile", &cfile);
    conf.set("configdir", dirname(&cfile));

    // copy command line options to config hash
    populateconfiguration(cx)?;
    validateconfiguration(cx)?;
    if opt.exists("cdump") {
        return Ok(Outputs {
            config_dump: Some(dump_config(cx)?),
            ..Default::default()
        });
    }

    dbg_group!(
        cx,
        "summary",
        "debug will appear for these features:",
        conf.get("debug_group")
    );

    let mut out = output_files(cx)?;
    if let Some(f) = &out.png {
        dbg_group!(cx, "summary", "bitmap output image", f);
    }
    if let Some(f) = &out.svg {
        dbg_group!(cx, "summary", "SVG output image", f);
    }
    if let Some(f) = &out.map {
        dbg_group!(cx, "summary", "HTML map file", f);
    }

    cx.printsvg(r#"<?xml version="1.0" encoding="utf-8" standalone="no"?>"#);
    cx.printsvg(r#"<!DOCTYPE svg PUBLIC "-//W3C//DTD SVG 1.1//EN" "http://www.w3.org/Graphics/SVG/1.1/DTD/svg11.dtd">"#);
    dbg_group!(cx, "summary", "parsing karyotype and organizing ideograms");

    // Read karyotype, which stores information about chromosomes and bands.
    read_karyotype(cx, &conf.get("karyotype"))?;
    validate_karyotype(cx)?;
    sort_karyotype(cx)?;
    if debug_or_group(cx, "summary,karyotype") {
        let chrs = cx.karyotype.keys();
        let size = cardinality_sum(chrs.iter().map(|c| cx.karyotype.path(&[c, "chr", "set"])));
        dbg_group!(
            cx,
            "summary",
            "karyotype has",
            chrs.len(),
            "chromosomes of total size",
            add_thousands_separator(&size)
        );
        dbg_group!(cx, "karyotype", "found", chrs.len(), "chromosomes");
    }

    run_ideograms(cx)?;

    let image = cx.dims.get("image");
    let (width, height) = (image.get("width").str(), image.get("height").str());
    dbg_group!(
        cx,
        "image",
        "creating image template for circle",
        image.get("radius"),
        "px diameter"
    );
    cx.printsvg(&format!(r#"<svg width="{width}px" height="{height}px" version="1.1" xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink">"#));

    register_chromosomes_radius(cx, &conf.get("chromosomes_radius"))?;

    dbg_group!(cx, "summary", "allocating image, colors and brushes");
    let background = conf.path(&["image", "background"]);
    let bgfile = if background.truthy() && !conf.get("colors").get(&background.str()).defined() {
        locate_file_opt(cx, &background.str(), "image background")?
    } else {
        None
    };

    allocate_colors(cx)?;
    // if 'transparent' color was not explicitly defined, select one
    // starting at 1,0,0 - testing first whether this RGB value has
    // already been defined
    if !color_exists(cx, "transparent") {
        let rgb = find_transparent(cx);
        dbg_group!(
            cx,
            "color",
            "allocate_color",
            "default transparent color",
            rgb[0],
            rgb[1],
            rgb[2]
        );
        allocate_color(cx, "transparent", rgb)?;
    }
    if color_exists(cx, "clear") {
        return Err(fatal_error(cx, "color", "clear_redefined", &[]));
    }
    allocate_color(cx, "clear", fetch_color(cx, &"transparent".into())?)?;
    draw_background(cx, &background, bgfile.as_deref(), &width, &height)?;

    super::font::sanity_check(cx)?;

    let ideograms: Vec<V> = cx.ideograms.borrow().clone();
    if debug_or_group(cx, "summary") {
        let size = cardinality_sum(ideograms.iter().map(|i| i.get("set")));
        dbg_group!(
            cx,
            "summary",
            "drawing",
            ideograms.len(),
            "ideograms of total size",
            add_thousands_separator(&size)
        );
    }
    report_ideograms(cx, &ideograms)?;

    dbg_group!(cx, "summary", "drawing highlights and ideograms");
    let highlights = load_highlights(cx)?;
    draw_ideograms(cx, &ideograms, &highlights)?;

    run_links(cx)?;
    run_plots(cx)?;

    dbg_group!(cx, "output", "generating output");
    if cx.map_make.get() {
        dbg_group!(cx, "output", "compiling image map");
        write_map(cx, &mut out)?;
    }

    let patterns = cx.fetch_conf(&["patterns", "svg"]);
    cx.printsvg("<defs>");
    for name in patterns.keys() {
        let def = patterns.get(&name).str();
        let doc = format!(r#"<svg xmlns:xlink="http://www.w3.org/1999/xlink">{def}</svg>"#);
        if let Err(e) = resvg::usvg::roxmltree::Document::parse(&doc) {
            return Err(Error::other(
                "svg_pattern",
                format!("The definition of the SVG pattern [{name}] is not valid XML: {e}"),
            ));
        }
        let def = super::svg::default_pattern(cx, &def)?;
        // The definition of `checker-sparse` has the identifier of `checker`.
        let other = patterns
            .keys()
            .into_iter()
            .find(|k| *k != name && def.starts_with(&format!(r#"<pattern id="{k}""#)));
        match other {
            Some(k) => {
                let (old, new) = (format!(r#"id="{k}""#), format!(r#"id="{name}""#));
                print_pattern(cx, &def.replacen(&old, &new, 1));
            }
            None => print_pattern(cx, &def),
        }
    }
    for def in cx.patterns.tinted.take().into_values() {
        print_pattern(cx, &def);
    }
    cx.printsvg("</defs>");
    cx.printsvg("</svg>");
    check_numbers(&cx.svg.borrow())?;
    Ok(out)
}

/// Pattern definition. For the bitmap a rotated one is replaced, as it takes much longer to draw.
fn print_pattern(cx: &Ctx, def: &str) {
    if let Some(new) = super::svg::unrotated_pattern(def) {
        cx.png_edit(cx.svg.borrow().len(), def, &new);
    }
    cx.printsvg(def);
}

/// Error if a coordinate or line width in the document is not finite. These come from parameters
/// beyond the range of numbers; upstream writes them as they are.
fn check_numbers(svg: &str) -> Result<()> {
    static NUMBER: LazyLock<Regex> = LazyLock::new(|| Regex::new("inf|NaN").unwrap());
    static ELEMENT: LazyLock<Regex> = LazyLock::new(|| {
        let coordinate = r#"(?:d|points|c?[xy][12]?|r)=["'][^"']*"#;
        let width = r#"style="(?:[^"]*;)? *stroke-width: *-?"#;
        Regex::new(&format!(
            r"^<\w+ (?:(?:[^>]* )?{coordinate}|[^>]*{width})(?:inf|NaN)"
        ))
        .unwrap()
    });
    let mut from = 0;
    while let Some(m) = NUMBER.find_at(svg, from) {
        let start = svg[..m.start()].rfind('\n').map_or(0, |i| i + 1);
        let line = svg[start..].split('\n').next().unwrap_or_default();
        // Text of the user follows the style.
        let mut quotes = line.find(" style=").into_iter().flat_map(|i| {
            let quotes = line[i..].match_indices('"');
            quotes.map(move |q| i + q.0)
        });
        let head = &line[..quotes.nth(1).unwrap_or(line.len())];
        if ELEMENT.is_match(head) {
            let element: String = line.chars().take(200).collect();
            return Err(Error::other(
                "not_finite",
                format!(
                    "The coordinates or the thickness of an element are not finite numbers. Check radius, size and thickness parameters. The element starts with [{element}]"
                ),
            ));
        }
        from = start + line.len();
    }
    Ok(())
}

/// `sum(map { $_->cardinality } ...)`; empty for an empty list.
fn cardinality_sum(sets: impl Iterator<Item = V>) -> String {
    let sum = sets.map(|s| cardinality(&s) as f64).reduce(|a, b| a + b);
    sum.map_or_else(String::new, |s| fmt_num(s).to_string())
}
fn cardinality(set: &V) -> i64 {
    set.span().map_or(0, |s| s.cardinality())
}
/// Smallest and largest element of a set; 0 if empty.
fn min_max(set: &IntSpan) -> (f64, f64) {
    (set.min().unwrap_or(0) as f64, set.max().unwrap_or(0) as f64)
}

/// `Circos::Error::fake_error`: list the known errors or raise one of them.
fn fake_error(cx: &Ctx, error_path: &str) -> Result<()> {
    let info = |s: &str| printinfo(cx, &[s.into()]);
    let mut f = error_path.split(',');
    let cat = f.next().unwrap_or("");
    let name = f.next().unwrap_or("");
    match (cat.is_empty(), name.is_empty()) {
        (true, true) => {
            info("The following error categories and IDs are available.");
            let mut prev = "";
            for (c, n, _) in ERROR {
                if *c != prev {
                    info(c);
                    prev = c;
                }
                printinfo(cx, &[" ".into(), (*n).into()]);
            }
        }
        (false, true) => {
            info(&format!(
                "The following errors are available for category [{cat}]"
            ));
            for (_, n, _) in ERROR.iter().filter(|e| e.0 == cat) {
                printinfo(cx, &[" ".into(), (*n).into()]);
            }
        }
        (true, false) => {
            info(&format!(
                "The following categories contain the error ID [{name}]"
            ));
            let mut found = false;
            for (c, n, _) in ERROR.iter().filter(|e| e.1 == name) {
                printinfo(cx, &[(*c).into(), (*n).into()]);
                found = true;
            }
            if !found {
                info(&format!(
                    "Could not find error name [{name}] in any error category"
                ));
            }
        }
        (false, false) => {
            let args: Vec<V> = (0..10).map(|_| V::Num(0.0)).collect();
            return Err(fatal_error(cx, cat, name, &args));
        }
    }
    Ok(())
}

// ---- output files --------------------------------------------------------------------------

/// `fileparse($path)` of File::Basename: (basename, directory with trailing slash).
fn fileparse(path: &str) -> (&str, &str) {
    match path.rfind('/') {
        Some(i) => (&path[i + 1..], &path[..=i]),
        None => (path, "./"),
    }
}
/// `fileparse($path, qr/\.(png|svg)/i)`, dropping the suffix.
fn fileparse_image(path: &str) -> (&str, &str) {
    let (base, dir) = fileparse(path);
    let cut = base.len().checked_sub(4).filter(|&i| {
        base.get(i..)
            .is_some_and(|s| s.eq_ignore_ascii_case(".png") || s.eq_ignore_ascii_case(".svg"))
    });
    (cut.map_or(base, |i| &base[..i]), dir)
}
/// `dirname($path)` of File::Basename.
fn dirname(path: &str) -> &str {
    fn strip(d: &str) -> &str {
        let t = d.trim_end_matches('/');
        if t.is_empty() {
            &d[..d.len().min(1)]
        } else {
            t
        }
    }
    let (base, dir) = fileparse(path);
    let dir = strip(dir);
    if base.is_empty() {
        strip(fileparse(dir).1)
    } else {
        dir
    }
}

/// Decide which files are made and their names, from `$CONF{image}` and the options.
fn output_files(cx: &Ctx) -> Result<Outputs> {
    let image = cx.conf.get("image");
    let file = image.get("file").str();
    if file.is_empty() {
        return Err(Error::other(
            "no_image_file",
            "The name of the output image is not defined. Set 'file' in the <image> block or use -outputfile.",
        ));
    }
    // An explicit -nopng or -nosvg wins over the extension of the file name.
    let make = |kind: &str| {
        let o = cx.opt.get(kind);
        (!o.defined() || o.truthy())
            && (file.contains(&format!(".{kind}")) || image.get(kind).truthy())
    };
    let svg_make = make("svg");
    let png_make = make("png") || !svg_make;
    cx.svg_make.set(svg_make);
    cx.png_make.set(png_make);

    let (base, dir) = fileparse_image(&file);
    let image_dir = image.get("dir").str();
    let squeeze = |s: String| {
        let mut o = String::with_capacity(s.len());
        for c in s.chars() {
            if c != '/' || !o.ends_with('/') {
                o.push(c);
            }
        }
        o
    };
    let dir = if dir == "./" { "" } else { dir };
    let outputfile = squeeze(format!("{image_dir}/{dir}{base}"));
    let outputdir = dirname(&outputfile);
    if cx.opt.get("_check_dir").truthy() && !std::path::Path::new(outputdir).is_dir() {
        let args = [outputdir.into(), "image files".into()];
        return Err(fatal_error(cx, "io", "no_directory", &args));
    }

    let mut out = Outputs {
        png: png_make.then(|| format!("{outputfile}.png")),
        svg: svg_make.then(|| format!("{outputfile}.svg")),
        ..Default::default()
    };
    if image.get("image_map_use").truthy() {
        let map_file = image.get("image_map_file");
        let mut map = if map_file.truthy() {
            let f = map_file.str();
            if f.starts_with('/') || std::path::Path::new(f.as_str()).is_absolute() {
                f.to_string()
            } else {
                format!("{image_dir}/{f}")
            }
        } else {
            outputfile
        };
        // make sure we have an html extension
        if !map.ends_with(".html") {
            map.push_str(".html");
        }
        // if the map name is not defined, derive it from the image output file
        if !image.get("image_map_name").truthy() {
            image.set("image_map_name", base);
        }
        out.map = Some(map);
        cx.map_make.set(true);
    }
    Ok(out)
}

// ---- background ----------------------------------------------------------------------------

/// Largest background image that is embedded, in bytes.
const MAX_BACKGROUND: usize = 64 << 20;

/// The `<g id="bg">` group. A background image keeps its natural size and is placed at the
/// top left corner; unlike upstream it is also part of the SVG.
fn draw_background(
    cx: &Ctx,
    background: &V,
    file: Option<&str>,
    width: &str,
    height: &str,
) -> Result<()> {
    let bg = background.clone().or("white");
    let fill = if file.is_some() {
        "rgb(255,255,255)".to_string()
    } else if rgb_color_opacity(cx, &bg)? == 0.0 {
        "none".to_string()
    } else {
        let [r, g, b] = fetch_color(cx, &bg)?;
        format!("rgb({r},{g},{b})")
    };
    cx.printsvg(r#"<g id="bg">"#);
    cx.printsvg(&format!(
        r#"<rect x="0" y="0" width="{width}px" height="{height}px" style="fill:{fill};"/>"#
    ));
    if let Some(file) = file {
        let data = cx.read_file(file)?;
        let mime = match data.as_slice() {
            [0x89, b'P', b'N', b'G', ..] => "image/png",
            [0xff, 0xd8, 0xff, ..] => "image/jpeg",
            [b'G', b'I', b'F', b'8', ..] => "image/gif",
            _ => {
                return Err(Error::other(
                    "background_format",
                    format!("The background image [{file}] is not a PNG, JPEG or GIF file."),
                ));
            }
        };
        if data.len() > MAX_BACKGROUND {
            return Err(Error::other(
                "background_size",
                format!("The background image [{file}] is larger than 64 MB."),
            ));
        }
        cx.printsvg(&format!(
            r#"<image x="0" y="0" xlink:href="data:{mime};base64,{}"/>"#,
            base64(&data)
        ));
    }
    cx.printsvg("</g>");
    Ok(())
}

fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut o = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = c
            .iter()
            .chain([0u8, 0].iter())
            .take(3)
            .fold(0usize, |n, &b| n << 8 | usize::from(b));
        for i in 0..4 {
            o.push(if i <= c.len() {
                char::from(T[n >> (18 - 6 * i) & 63])
            } else {
                '='
            });
        }
    }
    o
}

// ---- debug reports -------------------------------------------------------------------------

/// Lines after which the `anglepos` report gives up.
const MAX_ANGLEPOS: usize = 100_000;

/// Reports of the `ideogram`, `cover` and `anglepos` debug groups.
fn report_ideograms(cx: &Ctx, ideograms: &[V]) -> Result<()> {
    let mut by_display = ideograms.to_vec();
    by_display.sort_by(|a, b| {
        a.get("display_idx")
            .num()
            .total_cmp(&b.get("display_idx").num())
    });
    if debug_or_group(cx, "ideogram") {
        let width = |f: &dyn Fn(&V) -> usize| ideograms.iter().map(f).max().unwrap_or(0).max(1);
        let fc = format!("%{}s", width(&|i| i.get("chr").str().len()));
        let fs = format!("%{}s", width(&|i| i.get("label").str().len()));
        let max = |i: &V| i.get("set").span().and_then(|s| s.max()).unwrap_or(0);
        let fd = format!("%{}d", width(&|i| max(i).to_string().len()));
        let fmt = format!(
            "%2d %2d {fc} {fs} {fs} %s {fd} {fd} %s {fd} z {fd} {fd} s %.2f r %d rad %d %d %d %d %d prev {fs} {fs} next {fs} {fs}"
        );
        for i in &by_display {
            let set = i.get("set").span().unwrap_or_default();
            let (lo, hi) = min_max(&set);
            let chr = i.get("chr");
            let mark = |end: &str| {
                V::from(if i.path(&["break", end]).truthy() {
                    "B"
                } else {
                    "-"
                })
            };
            let args = [
                i.get("idx"),
                i.get("display_idx"),
                chr.clone(),
                i.get("tag"),
                i.get("label"),
                mark("start"),
                lo.into(),
                hi.into(),
                mark("end"),
                set.cardinality().into(),
                i.path(&["length", "cumulative", "noscale"]),
                i.path(&["length", "cumulative", "scale"]),
                i.get("scale"),
                i.get("reverse"),
                i.get("radius"),
                i.get("radius_inner"),
                i.get("radius_outer"),
                i.get("thickness"),
                getrelpos_scaled(cx, 0.0, &chr.str())?.into(),
                i.path(&["prev", "chr"]),
                i.path(&["prev", "tag"]),
                i.path(&["next", "chr"]),
                i.path(&["next", "tag"]),
            ];
            dbg_group!(cx, "ideogram", sprintf(&fmt, &args));
        }
    }
    if debug_or_group(cx, "cover") {
        for cover in by_display.iter().flat_map(|i| i.get("covers").list()) {
            let set = cover.get("set").span().unwrap_or_default();
            let (lo, hi) = min_max(&set);
            let args = [
                lo.into(),
                hi.into(),
                set.cardinality().into(),
                cover.get("scale"),
            ];
            dbg_group!(cx, "cover", sprintf("cover %8d %8d %8d %.2f", &args));
        }
    }
    if debug_or_group(cx, "anglepos") {
        let step = cx.conf.get("chromosomes_units").num();
        let mut n = 0;
        for i in ideograms {
            let set = i.get("set").span().unwrap_or_default();
            let (mut pos, max) = min_max(&set);
            let chr = i.get("chr");
            while pos <= max {
                n += 1;
                if step.is_nan() || step <= 0.0 || pos + step == pos {
                    break;
                }
                if n > MAX_ANGLEPOS {
                    let args = [format!("shortened to {MAX_ANGLEPOS} lines").into()];
                    dbg_group!(cx, "anglepos", sprintf("ideogrampositionreport %s", &args));
                    return Ok(());
                }
                let args = [
                    i.get("idx"),
                    chr.clone(),
                    pos.into(),
                    getanglepos(cx, pos, &chr.str())?.into(),
                    i.get("radius"),
                ];
                dbg_group!(
                    cx,
                    "anglepos",
                    sprintf(
                        "ideogrampositionreport %2d %5s pos %9s angle %f r %f",
                        &args
                    )
                );
                pos += step;
            }
        }
    }
    Ok(())
}

// ---- highlights and ideograms --------------------------------------------------------------

struct Highlights {
    tracks: Vec<V>,
    default: V,
}

/// Process data for highlights, which are drawn underneath all other data and figure elements,
/// including grids, tick marks and tick labels.
fn load_highlights(cx: &Ctx) -> Result<Highlights> {
    let default = parse_parameters(cx, &cx.fetch_conf(&["highlights"]), "highlight", false, &[])?;
    let mut tracks = Vec::new();
    for t in make_tracks(
        cx,
        &cx.fetch_conf(&["highlights", "highlight"]),
        &default,
        "highlight.bg",
    )? {
        let t = parse_parameters(cx, &t, "highlight", false, &[])?;
        if show(&[t.clone(), default.clone()]) {
            tracks.push(t);
        }
    }

    for track in &tracks {
        let path = [track.clone(), default.clone()];
        let track_type = "highlight";
        let track_id = track.get("id").str();
        let file = seek_parameter("file", &path);
        if !file.truthy() {
            return Err(fatal_error(
                cx,
                "track",
                "no_file",
                &[track_type.into(), track_id.into(), "".into()],
            ));
        }
        let track_file = locate_file(
            cx,
            &file.str(),
            &format!("{track_type} track id {track_id}"),
        )?;
        dbg_group!(cx, "summary", "process", &track_id, track_type, &track_file);

        let options = V::hash_of([("addset", V::from(1))]);
        for k in ["padding", "file_rx", "minsize", "record_limit"] {
            options.set(k, seek_parameter(k, &path));
        }
        track.set(
            "__data",
            V::arr(read_data_file(cx, &track_file, track_type, &options)?),
        );

        // apply any rules to this highlight track
        let mut rules = make_rule_list(cx, &track.path(&["rules", "rule"]))?;
        // pick out only those rules that are used
        rules.retain(|r| use_set(&[r.clone(), track.get("rules")]));
        if !rules.is_empty() {
            apply_rules_to_track(cx, track, &rules, &path)?;
        }

        let mut data = track.get("__data").list();
        data.retain(|d| show(std::slice::from_ref(d)));
        track.set("z", seek_parameter("z", &path).or(0));

        let max = cx.conf.get("max_points_per_track");
        if data.len() as f64 > max.num() {
            return Err(fatal_error(
                cx,
                "track",
                "max_number",
                &[
                    data.len().into(),
                    track_type.into(),
                    (&track_file).into(),
                    max,
                ],
            ));
        }
        // compute z values for each data point
        for d in &data {
            d.set_path(
                &["param", "z"],
                seek_parameter("z", std::slice::from_ref(d)).or(0),
            );
        }
        track.set("__data", V::arr(data));
    }
    Ok(Highlights { tracks, default })
}

fn draw_ideograms(cx: &Ctx, ideograms: &[V], highlights: &Highlights) -> Result<()> {
    cx.printsvg(r#"<g id="ideograms">"#);

    // apply rules to ideograms
    // first, fake an ideogram track with __data and rules entries, so that
    // we can use rule application functions
    let data: Vec<V> = ideograms
        .iter()
        .map(|i| V::hash_of([("data", V::arr(vec![i.clone()])), ("param", V::hash())]))
        .collect();
    let track = V::hash_of([
        ("__data", V::arr(data)),
        ("rules", cx.fetch_conf(&["ideogram", "rules"])),
    ]);
    let mut rules = make_rule_list(cx, &track.path(&["rules", "rule"]))?;
    // pick out only those rules that are used
    rules.retain(|r| use_set(&[r.clone(), track.get("rules")]));
    if !rules.is_empty() {
        apply_rules_to_track(cx, &track, &rules, &[])?;
    }

    for datum in track.get("__data").list() {
        draw_ideogram(cx, &datum, highlights)?;
    }

    for ideogram in ideograms {
        if !show(std::slice::from_ref(ideogram)) {
            continue;
        }
        let next = ideogram.get("next");
        if (ideogram.get("chr").str() == next.get("chr").str()
            || ideogram.path(&["break", "start"]).truthy()
            || ideogram.path(&["break", "end"]).truthy())
            && (ideograms.len() > 1
                || ideogram.get("display_idx").num() < next.get("display_idx").num())
        {
            draw_axis_break(cx, ideogram)?;
        }
    }
    cx.printsvg("</g>");
    Ok(())
}

fn draw_ideogram(cx: &Ctx, datum: &V, highlights: &Highlights) -> Result<()> {
    let conf_ideogram = cx.fetch_conf(&["ideogram"]);
    // The parameter path `($datum,@param_path)`
    let path = [datum.clone(), conf_ideogram.clone()];
    let seek = |name: &str| seek_parameter(name, &path);

    let ideogram = datum.get("data").at(0);
    let chr = ideogram.get("chr").str();
    let tag = ideogram.get("tag").str();
    let set = ideogram.get("set").span().unwrap_or_default();
    let karyotype = cx.karyotype.get(&chr);
    let highlight = |above: i32| {
        draw_highlights(
            cx,
            &highlights.tracks,
            &highlights.default,
            &chr,
            &set,
            &ideogram,
            &V::hash_of([("ideogram", above.into()), ("layer_with_data", 0.into())]),
        )
    };

    highlight(0)?;
    if hide(&path) {
        return Ok(());
    }

    let (start, end) = min_max(&set);
    if debug_or_group(cx, "karyotype") {
        let args = [
            (&chr).into(),
            ideogram.get("scale"),
            ideogram.get("display_idx"),
            start.into(),
            end.into(),
            getanglepos(cx, start, &chr)?.into(),
            getanglepos(cx, end, &chr)?.into(),
        ];
        dbg_group!(
            cx,
            "karyotype",
            sprintf(
                "ideogram %s scale %f idx %d base_range %d %d angle_range %.3f %.3f",
                &args
            )
        );
    }

    // first pass at drawing ideogram - stroke and fill
    let url = seek_parameter("url", std::slice::from_ref(&ideogram))
        .or(conf_ideogram.get("ideogram_url"));
    let url = format_url(
        cx,
        &url,
        &[
            ideogram.clone(),
            V::hash_of([("start", start.into()), ("end", end.into())]),
        ],
    )?;

    let ideogram_datum = V::hash_of([("data", V::arr(vec![ideogram.clone()]))]);
    let svgparams = seek_parameter_glob("^svg.*", None, std::slice::from_ref(&conf_ideogram));
    for name in svgparams.keys() {
        let mut value = svgparams.get(&name);
        if value.defined() {
            value = eval_expression(cx, &ideogram_datum, &value, &[], false)?;
        }
        ideogram.set(&name, value);
    }
    let svg_attr = seek_parameter_glob("^svg.*", Some("^svg"), std::slice::from_ref(&ideogram));

    let guides = |object: &str| {
        cx.fetch_conf(&["guides", "object", object])
            .or(cx.fetch_conf(&["guides", "object", "all"]))
    };
    let color = if seek("fill").truthy() {
        seek_parameter(
            "color|fill_color",
            &[
                datum.clone(),
                ideogram.clone(),
                karyotype.get("chr"),
                conf_ideogram.clone(),
            ],
        )
    } else {
        V::Undef
    };
    let dims = cx.dims.path(&["ideogram", &tag]);
    slice(
        cx,
        Slice {
            start: Some(start),
            end: Some(end),
            chr: chr.clone(),
            radius_from: dims.get("radius_inner").num(),
            radius_to: dims.get("radius_outer").num(),
            edgecolor: seek("stroke_color"),
            edgestroke: seek("stroke_thickness"),
            fillcolor: color,
            pattern: seek("fill_pattern"),
            attr: svg_attr.clone(),
            url: url.clone(),
            guides: guides("ideogram"),
            ..Default::default()
        },
    )?;

    // cytogenetic bands
    let radius_outer = get_ideogram_radius(cx, &ideogram)?;
    let radius_inner = radius_outer - dims.get("thickness").num();
    if seek("show_bands").truthy() {
        let transparency = seek("band_transparency");
        let edgecolor = seek("band_stroke_color|stroke_color");
        let edgestroke = seek("band_stroke_thickness");
        let fill_bands = seek("fill_bands").truthy();
        for band in make_list(&karyotype.get("band")) {
            let bandset = band.get("set").span().unwrap_or_default().intersect(&set);
            if bandset.is_empty() {
                continue;
            }
            let fillcolor = if !fill_bands {
                V::Undef
            } else if transparency.truthy() {
                sprintf("%s_a%d", &[band.get("color"), transparency.clone()]).into()
            } else {
                band.get("color")
            };
            let url = seek_parameter("url", std::slice::from_ref(&band))
                .or(conf_ideogram.get("band_url"));
            let url = format_url(cx, &url, &[band.get("options").or(V::hash()), band.clone()])?;
            let (start, end) = min_max(&bandset);
            slice(
                cx,
                Slice {
                    start: Some(start),
                    end: Some(end),
                    chr: chr.clone(),
                    radius_from: radius_inner,
                    radius_to: radius_outer,
                    edgecolor: edgecolor.clone(),
                    edgestroke: edgestroke.clone(),
                    fillcolor,
                    url,
                    ..Default::default()
                },
            )?;
        }
    }

    if seek("show_label").truthy() {
        // Circos font key, such as 'default', or 'condensed'
        let font_key = seek("label_font")
            .or(cx.conf.get("default_font"))
            .or("default");
        let font_file = get_font_file_from_key(cx, &font_key.str(), "ideogram label")?;
        let mut label = karyotype.path(&["chr", "label"]).str().to_string();
        if conf_ideogram.get("label_with_tag").truthy() && tag != chr && !tag.contains("__") {
            label.push_str(&tag);
        }
        let fmt = seek("label|label_format");
        if fmt.truthy() {
            label = eval_expression(cx, &ideogram_datum, &fmt, &[], false)?
                .str()
                .to_string();
        }
        match seek("label_case").str().as_str() {
            "upper" => label.make_ascii_uppercase(),
            "lower" => label.make_ascii_lowercase(),
            _ => {}
        }
        let label_size = unit_strip(cx, &seek("label_size"), "p")?;
        let label_parallel = seek("label_parallel");
        let mut label_radius = unit_parse(
            cx,
            &seek_parameter(
                "label_radius",
                &[datum.clone(), ideogram.clone(), conf_ideogram.clone()],
            ),
            None,
            None,
            None,
        )?;
        // centers the label radially - useful only when the label is radial, not parallel
        if seek("label_center").truthy() {
            let (label_width, label_height) =
                get_label_size(cx, &font_file, label_size.num(), &label)?;
            let offset = if label_parallel.truthy() {
                label_height
            } else {
                label_width
            };
            label_radius -= offset / 2.0;
        }
        draw_text(
            cx,
            &DrawText {
                text: label.into(),
                font: font_key,
                size: label_size,
                color: seek("label_color")
                    .or(cx.conf.get("default_color"))
                    .or("black"),
                angle: getanglepos(cx, get_set_middle(&set), &chr)?,
                is_rotated: seek("label_rotated"),
                is_parallel: label_parallel,
                radius: label_radius,
                guides: guides("ideogram_label"),
                attr: svg_attr,
                url,
                ..Default::default()
            },
        )?;
    }

    // draw scale ticks
    let ticks_path = [datum.clone(), conf_ideogram.clone(), cx.conf.clone()];
    if seek_parameter("show_ticks", &ticks_path).truthy() {
        draw_ticks(cx, &ideogram)?;
    }

    highlight(1)?;

    // ideogram outline - stroke only, not filled
    if seek("stroke_thickness").truthy() {
        slice(
            cx,
            Slice {
                start: Some(start),
                end: Some(end),
                chr,
                radius_from: radius_inner,
                radius_to: radius_outer,
                edgecolor: seek("stroke_color"),
                edgestroke: seek("stroke_thickness"),
                ..Default::default()
            },
        )?;
    }
    Ok(())
}

// ---- image map -----------------------------------------------------------------------------

/// Build the image map from `@MAP_ELEMENTS`, topmost element first, and its overlay.
fn write_map(cx: &Ctx, out: &mut Outputs) -> Result<()> {
    use std::fmt::Write;
    let image = cx.conf.get("image");
    let name = xml_escape(&image.get("image_map_name").str()).replace('\'', "&#39;");
    let mut html = format!("<map name='{name}'>\n");
    let elements = cx.map_elements.borrow().clone();
    let overlay = if image.get("image_map_overlay").truthy() {
        let stroke_color = image.get("image_map_overlay_stroke_color");
        let thickness = if stroke_color.truthy() {
            image.get("image_map_overlay_stroke_thickness").or(1)
        } else {
            V::Undef
        };
        Some(style(
            cx,
            &Style {
                thickness,
                color: stroke_color,
                fill_color: image.get("image_map_overlay_fill_color"),
                ..Default::default()
            },
        )?)
    } else {
        None
    };
    for e in elements.iter().rev() {
        html.push_str(&e.get("string").str());
        let Some(style) = &overlay else { continue };
        let coords: Vec<f64> = e
            .get("coords")
            .list()
            .iter()
            .map(|c| round(c.num()))
            .collect();
        // Writing to a String cannot fail.
        if let [x, y, r] = coords[..] {
            let _ = writeln!(
                out.png_overlay,
                r#"<circle cx="{x}" cy="{y}" r="{r}" style="{style}"/>"#
            );
        } else {
            let points: Vec<String> = coords
                .as_chunks::<2>()
                .0
                .iter()
                .map(|p| format!("{},{}", p[0], p[1]))
                .collect();
            let _ = writeln!(
                out.png_overlay,
                r#"<polygon points="{}" style="{style}"/>"#,
                points.join(" ")
            );
        }
    }
    html.push_str("</map>\n");
    out.map_html = html;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx(opt: &[(&str, &str)], image: &[(&str, &str)]) -> Ctx {
        let cx = Ctx::new(Default::default(), false);
        for (k, v) in opt {
            cx.opt.set(k, *v);
        }
        for (k, v) in image {
            cx.conf.set_path(&["image", k], *v);
        }
        cx
    }

    // Expected values from File::Basename.
    #[test]
    fn paths_split_like_file_basename() {
        for (p, base, dir) in [
            ("circos.png", "circos", "./"),
            ("a/b.svg", "b", "a/"),
            ("./x.PNG", "x", "./"),
            ("/q/r.png.svg", "r.png", "/q/"),
            (".png", "", "./"),
            ("d/", "", "d/"),
            ("a.b", "a.b", "./"),
            ("é.png", "é", "./"),
            ("aé", "aé", "./"),
        ] {
            assert_eq!(fileparse_image(p), (base, dir), "{p}");
        }
        for (p, d) in [
            ("/a/b", "/a"),
            ("./x", "."),
            ("a//b", "a"),
            ("/x", "/"),
            ("x", "."),
            ("d/", "."),
            ("./", "."),
            ("//", "/"),
            ("a/b/", "a"),
            ("/a//", "/"),
        ] {
            assert_eq!(dirname(p), d, "{p}");
        }
    }

    #[test]
    fn output_names() {
        let names = |opt: &[(&str, &str)], image: &[(&str, &str)]| {
            let o = output_files(&ctx(opt, image)).unwrap();
            (o.svg, o.png, o.map)
        };
        let s = |x: &str| Some(x.to_string());
        let std = [("dir", "."), ("png", "1"), ("svg", "1")];
        let with = |extra: &[(&'static str, &'static str)]| [&std[..], extra].concat();
        assert_eq!(
            names(&[], &with(&[("file", "circos.png")])),
            (s("./circos.svg"), s("./circos.png"), None)
        );
        assert_eq!(
            names(&[], &[("dir", "/tmp//x/"), ("file", "sub/a.svg")]),
            (s("/tmp/x/sub/a.svg"), None, None)
        );
        // Neither format asked for: PNG.
        assert_eq!(
            names(&[], &[("dir", "."), ("file", "a.b")]),
            (None, s("./a.b.png"), None)
        );
        // -nopng is honoured although the file name ends in .png.
        assert_eq!(
            names(
                &[("png", "0")],
                &[("dir", "."), ("file", "c.png"), ("png", "0"), ("svg", "1")]
            ),
            (s("./c.svg"), None, None)
        );
        let map = |f| {
            names(
                &[],
                &with(&[
                    ("file", "c.png"),
                    ("image_map_use", "1"),
                    ("image_map_file", f),
                ]),
            )
            .2
        };
        assert_eq!(map(""), s("./c.html"));
        assert_eq!(map("m"), s("./m.html"));
        assert_eq!(map("/x/m.html"), s("/x/m.html"));
        assert!(output_files(&ctx(&[], &[("dir", ".")])).is_err());
    }

    #[test]
    fn base64_padding() {
        // printf ... | base64
        for (i, o) in [
            ("", ""),
            ("a", "YQ=="),
            ("ab", "YWI="),
            ("abc", "YWJj"),
            ("abcd~?", "YWJjZH4/"),
        ] {
            assert_eq!(base64(i.as_bytes()), o);
        }
    }

    #[test]
    fn fake_errors() {
        let cx = Ctx::new(Default::default(), false);
        let e = fake_error(&cx, "configuration,no_counter").unwrap_err();
        assert_eq!(e.message, "No such counter [0]");
        fake_error(&cx, ",no_counter").unwrap();
        assert_eq!(cx.messages.borrow()[1], "configuration no_counter");
        fake_error(&cx, "").unwrap();
    }

    #[test]
    fn numbers_must_be_finite() {
        for (element, ok) in [
            (r#"<path d="M1,2 L3,4" style="stroke-width:1.0;" />"#, true),
            (r#"<path d="Minf,inf A1,2" style="fill:none;" />"#, false),
            ("<line x1='1' y1='2' x2='-NaN' y2='1' style=\"\" />", false),
            (
                r#"<circle cx='1' style="fill:none;stroke-width:inf;" />"#,
                false,
            ),
            (
                r#"<path d="M1,2" style="fill:none;" title="inf d='inf" />"#,
                true,
            ),
            (
                r#"<text x="1" font-family="inf" style="fill:none;">x="inf</text>"#,
                true,
            ),
        ] {
            assert_eq!(
                check_numbers(&format!("<svg>\n{element}\n")).is_ok(),
                ok,
                "{element}"
            );
        }
    }

    #[test]
    fn debug_groups_are_listed_and_the_output_directory_is_checked() {
        let run = |options: &[(&str, &str)], check_output_dir| {
            let pairs = |x: &[(&str, &str)]| {
                x.iter()
                    .map(|(a, b)| (a.to_string(), b.to_string()))
                    .collect()
            };
            let options = crate::RunOptions {
                options: pairs(options),
                check_output_dir,
                ..Default::default()
            };
            crate::run_with_options(Some("missing.conf".as_ref()), &options)
        };
        let out = run(&[("debug_group", "")], false).unwrap();
        assert!(out.svg.is_empty() && out.svg_path.is_none());
        assert!(out.messages.contains(&"* summary".to_string()));
        assert!(out.messages.contains(&"  zoom".to_string()));

        let cx = Ctx::new(Default::default(), false);
        let image = [("file", "a.svg".into()), ("dir", "no/such/dir".into())];
        cx.conf.set("image", V::hash_of(image));
        assert!(output_files(&cx).is_ok());
        cx.opt.set("_check_dir", 1);
        assert_eq!(output_files(&cx).unwrap_err().id, "no_directory");
    }
}
