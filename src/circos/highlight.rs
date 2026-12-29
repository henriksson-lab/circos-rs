//! Circos::Track::Highlight.
use super::ctx::Ctx;
use super::draw::{Slice, slice};
use super::error::{Result, fatal_error};
use super::svg::xml_escape;
use super::unit::unit_parse;
use super::url::format_url;
use super::utils::seek_parameter;
use crate::perl::num::cmp_num;
use crate::perl::{IntSpan, V};
use std::collections::BTreeMap;

/// `draw_highlights($tracks,$default,$chr,$set,$ideogram,$test)`; test is {ideogram,layer_with_data}
pub(crate) fn draw_highlights(
    cx: &Ctx,
    tracks: &[V],
    default: &V,
    chr: &str,
    set: &IntSpan,
    ideogram: &V,
    test: &V,
) -> Result<()> {
    let mut tracks = tracks.to_vec();
    tracks.sort_by(|a, b| cmp_num(a.get("z").num(), b.get("z").num()));
    let test: Vec<(_, f64)> = test
        .keys()
        .into_iter()
        .map(|k| (k.clone(), test.get(&k).num()))
        .collect();
    let id_dims = cx.dims.get("ideogram").get(&ideogram.get("tag").str());

    for track in &tracks {
        let mut svg_header_done = false;
        for (datum, intersection) in track_data(track, chr, set) {
            cx.check_svg_size()?;
            let path = [datum.clone(), track.clone(), default.clone()];
            let seek = |name: &str| seek_parameter(name, &path);

            let radius = |name: &str| {
                let r = seek(name);
                r.defined()
                    .then(|| unit_parse(cx, &r, Some(ideogram), None, None))
                    .transpose()
            };
            let (mut r0, mut r1) = (radius("r0")?, radius("r1")?);

            if !test.iter().all(|(k, v)| seek(k).num() == *v) {
                continue;
            }
            if seek("ideogram").truthy() {
                r0 = id_dims.get("radius_inner").opt_num();
                r1 = id_dims.get("radius_outer").opt_num();
            } else {
                let offset = seek("offset").num();
                r0 = r0.map(|r| r + offset);
                r1 = r1.map(|r| r + offset);
            }
            let (Some(r0), Some(r1)) = (r0, r1) else {
                return Err(fatal_error(
                    cx,
                    "geometry",
                    "bad_angle_or_radius",
                    &[V::Undef, r0.and(r1).into()],
                ));
            };

            let url = format_url(cx, &seek("url"), &path)?;

            if !svg_header_done {
                svg_header_done = true;
                cx.printsvg(&format!(
                    r#"<g id="highlight{}">"#,
                    xml_escape(&track.get("id").str())
                ));
            }
            let args = Slice {
                chr: chr.into(),
                radius_from: r0,
                radius_to: r1,
                edgecolor: seek("stroke_color"),
                edgestroke: seek("stroke_thickness"),
                fillcolor: seek("fill_color"),
                url,
                ..Default::default()
            };
            for &(min, max) in intersection.runs() {
                slice(
                    cx,
                    Slice {
                        start: Some(min as f64),
                        end: Some(max as f64),
                        ..args.clone()
                    },
                )?;
            }
        }
        if svg_header_done {
            cx.printsvg("</g>");
        }
    }
    Ok(())
}

/// Data of `track` on `chr` by z-depth, with their (non-empty) intersection with `set`.
fn track_data(track: &V, chr: &str, set: &IntSpan) -> Vec<(V, IntSpan)> {
    // The data are grouped by chromosome at the first call.
    if !track.exists("__by_chr") {
        let mut groups: BTreeMap<_, Vec<V>> = BTreeMap::new();
        for datum in track.get("__data").list() {
            let chr = datum.get("data").at(0).get("chr").str();
            groups.entry(chr).or_default().push(datum);
        }
        let groups = groups.into_iter().map(|(chr, d)| (chr, V::arr(d)));
        track.set("__by_chr", V::from_hash(groups.collect()));
    }
    let data = track.get("__by_chr").get(chr);
    let Some(data) = data.arr_ref() else {
        return Vec::new();
    };
    let mut out: Vec<(f64, V, IntSpan)> = Vec::new();
    for datum in data.iter() {
        let d = datum.get("data").at(0);
        let Some(span) = d.get("set").span() else {
            continue;
        };
        let intersection = span.intersect(set);
        if intersection.cardinality() != 0 {
            out.push((
                datum.get("param").get("z").num(),
                datum.clone(),
                intersection,
            ));
        }
    }
    out.sort_by(|a, b| cmp_num(a.0, b.0));
    out.into_iter().map(|(_, d, i)| (d, i)).collect()
}
