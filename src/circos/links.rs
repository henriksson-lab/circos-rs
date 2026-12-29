//! Circos.pm run: the link tracks section.
use super::colors::{rgb_color, rgb_color_transparency};
use super::ctx::Ctx;
use super::debug::dbg_group;
use super::draw::{Bezier, Ribbon, bezier_control_points, bezier_points, ribbon};
use super::error::{Error, Result, fatal_error};
use super::geometry::getxypos;
use super::io::read_data_file;
use super::layout::{
    check_data_range, get_ideogram_by_idx, get_ideogram_idx, get_set_middle, getanglepos,
};
use super::plots::{Params, with_block};
use super::rule::{apply_rules_to_track, make_rule_list};
use super::svg::{attr_string_without, draw_line, xml_escape};
use super::track::{make_tracks, parse_parameters};
use super::unit::{unit_parse, unit_strip};
use super::url::format_url;
use super::utils::{locate_file, seek_parameter, show, use_set};
use crate::perl::num::{cmp_num, round};
use crate::perl::{IntSpan, V, fmt_num};
use smol_str::SmolStr;
use std::fmt::Write;
use std::rc::Rc;

/// `run` from `$track_default->{links} = ...` up to `$track_default->{plots}`.
pub(crate) fn run_links(cx: &Ctx) -> Result<()> {
    let links = cx.fetch_conf(&["links"]);
    let track_default = parse_parameters(cx, &links, "link", false, &[])?;

    let mut link_tracks = Vec::new();
    for t in make_tracks(cx, &links.get("link"), &track_default, "link")? {
        let track = parse_parameters(cx, &t, "link", false, &[])?;
        if show(&[track.clone(), track_default.clone()]) {
            link_tracks.push(track);
        }
    }
    for track in &link_tracks {
        read_track(cx, track, &track_default)?;
    }

    link_tracks.sort_by(|a, b| cmp_num(a.get("z").num(), b.get("z").num()));
    let max_links = cx.conf.get("max_links");
    for track in &link_tracks {
        let (id, z) = (track.get("id"), track.get("z"));
        cx.printsvg(&format!(r#"<g id="{}">"#, xml_escape(&id.str())));
        dbg_group!(cx, "summary", "drawing", "link", &id, "z", z);

        let mut track_data = track.get("__data").list();
        if track_data.len() as f64 > max_links.num() {
            return Err(fatal_error(
                cx,
                "links",
                "max_number",
                &[track_data.len().into(), track.get("file"), max_links],
            ));
        }
        let link_z = |l: &V| l.get("param").get("z").num();
        track_data.sort_by(|a, b| cmp_num(link_z(a), link_z(b)));

        let p = Params::new(track, &track_default);
        for link in &track_data {
            draw_link(cx, &p, link)?;
            cx.check_svg_size()?;
        }
        cx.printsvg("</g>");
    }
    Ok(())
}

/// Read the links of a track and apply its rules.
fn read_track(cx: &Ctx, track: &V, track_default: &V) -> Result<()> {
    // Path to search for parameters: first the <link> block, then <links> block.
    let param_path = [track.clone(), track_default.clone()];
    let seek = |name: &str| seek_parameter(name, &param_path);
    let track_id = track.get("id").str();
    let track_file = locate_file(cx, &seek("file").str(), &format!("link {track_id}"))?;
    dbg_group!(cx, "summary", "process", &track_id, "link", &track_file);

    let options = V::hash_of([("addset", 1.into())]);
    for name in ["minsize", "file_rx", "padding", "record_limit"] {
        options.set(name, seek(name));
    }
    track.set("__data", read_data_file(cx, &track_file, "link", &options)?);

    // apply any rules to this set of links
    let rule_block = track.get("rules");
    let mut rules = make_rule_list(cx, &rule_block.get("rule"))?;
    // pick out only those rules that are used
    rules.retain(|r| use_set(&with_block(r, &rule_block)));
    if !rules.is_empty() {
        apply_rules_to_track(cx, track, &rules, &param_path)?;
    }
    let mut data = track.get("__data").list();
    data.retain(|l| show(std::slice::from_ref(l)));

    // z-depth for this track
    track.set("z", seek("z").or(0));
    // compute z values for each link
    for link in &data {
        let z = seek_parameter("z", std::slice::from_ref(link)).or(0);
        link.set_path(&["param", "z"], z);
    }
    track.set("__data", data);
    Ok(())
}

/// One end of a link.
struct End {
    chr: SmolStr,
    set: IntSpan,
    ideogram: V,
    radius: f64,
}

impl End {
    /// The part of the end that lies on its ideogram, reversed if `rev` is set.
    fn range(&self, rev: bool) -> Result<(f64, f64)> {
        let on: Option<Rc<IntSpan>> = self.ideogram.get("set").span();
        let limits = |s: &IntSpan| Some((s.min()?, s.max()?));
        let Some(((a, b), (c, d))) = limits(&self.set).zip(on.and_then(|s| limits(&s))) else {
            return Err(Error::other(
                "link_ideogram",
                format!("The end of a link on [{}] is not on an ideogram", self.chr),
            ));
        };
        let (start, end) = (a.max(c) as f64, b.min(d) as f64);
        Ok(if rev { (end, start) } else { (start, end) })
    }
}

fn draw_link(cx: &Ctx, p: &Params, link: &V) -> Result<()> {
    let seek = |name| p.seek(name, &[link]);

    // Check whether the link falls within its ideograms. If not, skip, trim or quit.
    // Also check whether position needs to be updated.
    let data = link.get("data").list();
    for link_end in &data {
        if link_end.get("param").get("_modpos").truthy() {
            let (start, end) = (link_end.get("start"), link_end.get("end"));
            if start.int() > end.int() {
                return Err(fatal_error(cx, "data", "malformed_span", &[start, end]));
            }
            link_end.set("set", IntSpan::from_range(start.int(), end.int()));
        }
        let set = link_end.get("set").span().unwrap_or_default();
        let chr = link_end.get("chr").str();
        // None if the link is completely beyond the ideogram, otherwise a clipped set
        let Some(set) = check_data_range(cx, &set, "link", &chr)? else {
            return Ok(());
        };
        link_end.set("set", set);
    }
    let end = |i: usize, name| -> Result<End> {
        let d = data.get(i).cloned().unwrap_or_default();
        let chr = d.get("chr").str();
        let set = d.get("set").span().unwrap_or_default();
        let idx = set
            .min()
            .and_then(|pos| get_ideogram_idx(cx, pos as f64, &chr));
        let ideogram = get_ideogram_by_idx(cx, idx)?;
        let on = ideogram.truthy().then_some(&ideogram);
        let radius = unit_parse(cx, &seek(name), on, None, None)?;
        Ok(End {
            chr,
            set: (*set).clone(),
            ideogram,
            radius,
        })
    };
    let end1 = end(0, "radius1|radius")?;
    let end2 = end(1, "radius2|radius")?;

    let bezier = Bezier {
        bezier_radius: seek("bezier_radius"),
        perturb_bezier_radius: seek("perturb_bezier_radius"),
        bezier_radius_purity: seek("bezier_radius_purity"),
        perturb_bezier_radius_purity: seek("perturb_bezier_radius_purity"),
        crest: seek("crest"),
        perturb: seek("perturb"),
        perturb_crest: seek("perturb_crest"),
    };

    if seek("ribbon").truthy() {
        let rev = |i: usize| data.get(i).is_some_and(|d| d.get("rev").truthy());
        return draw_ribbon(cx, p, link, end1, end2, [rev(0), rev(1)], bezier);
    }

    let svg_attr = p.svg(link);
    let middle = |e: &End| (get_set_middle(&e.set), e.chr.clone());
    let ((pos1, chr1), (pos2, chr2)) = (middle(&end1), middle(&end2));
    if !bezier.bezier_radius.defined() {
        let a1 = getanglepos(cx, pos1, &chr1)?;
        let a2 = getanglepos(cx, pos2, &chr2)?;
        let (x1, y1) = getxypos(cx, a1, end1.radius)?;
        let (x2, y2) = getxypos(cx, a2, end2.radius)?;
        return draw_line(
            cx,
            [x1, y1, x2, y2],
            &seek("thickness"),
            &seek("color"),
            &svg_attr,
        );
    }

    let control = bezier_control_points(
        cx,
        pos1,
        &chr1,
        pos2,
        &chr2,
        end1.radius,
        end2.radius,
        &bezier,
    )?;
    dbg_group!(
        cx,
        "bezier",
        "beziercontrols",
        control.len(),
        control
            .iter()
            .map(|&x| fmt_num(x))
            .collect::<Vec<_>>()
            .join(" ")
    );
    let Some(path) = bezier_path(&control, || bezier_points(cx, &control)) else {
        return Ok(());
    };
    let color = seek("color");
    let opacity = 1.0 - rgb_color_transparency(cx, &color)?;
    let thickness = unit_strip(cx, &seek("thickness"), "p")?.num();
    let [r, g, b] = rgb_color(cx, &color)?;
    let start = format!(
        r#"<path d="{path}" style="stroke-opacity: {opacity:.6}; stroke-width: {thickness:.1}; stroke: rgb({r},{g},{b}); fill: none"#
    );
    let element = format!(r#"{start}" {} />"#, attr_string_without(&svg_attr, &["d"]));
    let stroke = V::Num(thickness);
    super::svg::print_shape(cx, &element, start.len(), (0.0, 0.0), &stroke, &V::Undef)
}

/// Path data of a curve with the control points `x0,y0,x1,y1,...`. SVG has no curve with five
/// control points, so that one is drawn through the points given by `points`.
fn bezier_path(control: &[f64], points: impl FnOnce() -> Vec<(f64, f64)>) -> Option<String> {
    Some(match control {
        [_, _, _, _, _, _, _, _, _, _] => {
            let points = points();
            let ((x, y), rest) = points.split_first()?;
            let mut s = format!("M {x:.1},{y:.1} L ");
            for (x, y) in rest {
                let _ = write!(s, "{x:.1},{y:.1} ");
            }
            s + " "
        }
        [x0, y0, rest @ ..] if rest.len() == 6 => {
            let rest: Vec<String> = rest.iter().map(|x| format!("{x:.1}")).collect();
            format!("M {x0:.1},{y0:.1} C {}", rest.join(" "))
        }
        [x0, y0, x1, y1, x2, y2] => {
            format!("M {x0:.1},{y0:.1} Q {x1:.1},{y1:.1} {x2:.1},{y2:.1}")
        }
        _ => return None,
    })
}

/// Whether going round the circle the ends of the ribbon meet start to end, given the angles
/// of (start1, end1, start2, end2).
fn is_twisted(angles: [f64; 4]) -> bool {
    let mut ends: Vec<(&str, f64)> = ["s1", "e1", "s2", "e2"].into_iter().zip(angles).collect();
    ends.sort_by(|a, b| cmp_num(a.1, b.1).then(a.0.cmp(b.0)));
    let ends: String = ends.iter().map(|e| e.0).collect();
    ["s1e2", "s2e1", "e1s2", "e2s1"]
        .iter()
        .any(|x| ends.contains(x))
}

fn draw_ribbon(
    cx: &Ctx,
    p: &Params,
    link: &V,
    e1: End,
    e2: End,
    [rev1, rev2]: [bool; 2],
    bezier: Bezier,
) -> Result<()> {
    let seek = |name| p.seek(name, &[link]);
    let (start1, end1) = e1.range(rev1)?;
    let (mut start2, mut end2) = e2.range(rev2)?;

    let force_flat = seek("flat").truthy();
    if force_flat || seek("twist").truthy() {
        let twisted = is_twisted([
            getanglepos(cx, start1, &e1.chr)?,
            getanglepos(cx, end1, &e1.chr)?,
            getanglepos(cx, start2, &e2.chr)?,
            getanglepos(cx, end2, &e2.chr)?,
        ]);
        if twisted == force_flat {
            std::mem::swap(&mut start2, &mut end2);
        }
    }

    let mut url = seek("url");
    if url.defined() {
        let mut path = p.with(&[link]);
        path.push(V::hash_of([
            ("start1", start1.into()),
            ("start2", start2.into()),
            ("end1", end1.into()),
            ("end2", end2.into()),
            ("size1", (end1 - start1).into()),
            ("size2", (end2 - start2).into()),
            ("start", round((start1 + end1) / 2.0).into()),
            ("end", round((start2 + end2) / 2.0).into()),
        ]));
        url = format_url(cx, &url, &path)?;
    }
    ribbon(
        cx,
        Ribbon {
            start1,
            end1,
            chr1: e1.chr,
            start2,
            end2,
            chr2: e2.chr,
            radius1: e1.radius,
            radius2: e2.radius,
            edgecolor: seek("stroke_color"),
            edgestroke: unit_strip(cx, &seek("stroke_thickness"), "")?,
            fillcolor: seek("color"),
            pattern: seek("pattern"),
            bezier,
            attr: p.svg(link),
            url,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn twist_depends_on_order_of_ends() {
        assert!(is_twisted([10.0, 20.0, 30.0, 40.0]));
        assert!(!is_twisted([10.0, 20.0, 40.0, 30.0]));
    }

    #[test]
    fn curve_paths() {
        let c: Vec<f64> = (0..10).map(f64::from).collect();
        let points = || vec![(0.0, 1.0), (2.25, 3.0), (4.0, -0.04)];
        assert_eq!(
            bezier_path(&c, points).unwrap(),
            "M 0.0,1.0 L 2.2,3.0 4.0,-0.0  "
        );
        assert_eq!(
            bezier_path(&c[..8], points).unwrap(),
            "M 0.0,1.0 C 2.0 3.0 4.0 5.0 6.0 7.0"
        );
        assert_eq!(
            bezier_path(&c[..6], points).unwrap(),
            "M 0.0,1.0 Q 2.0,3.0 4.0,5.0"
        );
        assert!(bezier_path(&c[..4], points).is_none());
    }
}
