//! Circos::Track. Circos::Track::Link is not used by upstream either: links go through
//! `Circos::Track::make_tracks`.
use super::configuration::loadconfiguration_return;
use super::ctx::Ctx;
use super::debug::{dbg_group, debug_or_group, printdebug_group};
use super::error::{Result, fatal_error, warning};
use super::utils::{is_real, make_list, not_defined_or_one, seek_parameter, show};
use crate::perl::V;
use smol_str::SmolStr;
use std::collections::HashMap;

const TYPE_OK: &[&str] = &[
    "scatter",
    "line",
    "histogram",
    "heatmap",
    "highlight",
    "tile",
    "text",
    "connector",
];

/// Set `id` and `__id` of a track in a named block.
fn assign_name(track: &V, name: &str) {
    if !track.get("id").defined() {
        track.set("id", name);
    }
    track.set("__id", track.get("id"));
}

/// `$t->{key} ||= seek_parameter($key,$track_default)`
fn assign_param(track: &V, key: &str, track_default: &V) {
    let value = track.get(key);
    if !value.truthy() {
        track.set(
            key,
            seek_parameter(key, std::slice::from_ref(track_default)),
        );
    }
}

fn no_type(cx: &Ctx, t: &V) -> super::error::Error {
    let args = [
        get_track_types().join(",").into(),
        t.get("id"),
        format!("{t:?}").into(),
    ];
    fatal_error(cx, "track", "no_type", &args)
}

/// Tracks of `<links>` and `<highlights>`, which can be named blocks: `<link name>`.
pub(crate) fn make_tracks(
    cx: &Ctx,
    conf_leaf: &V,
    track_default: &V,
    track_type: &str,
) -> Result<Vec<V>> {
    let mut tracks: Vec<V> = Vec::new();
    match conf_leaf {
        V::Hash(_) => {
            // One or more named blocks if all values are hashes. A lone <rules> block is not a
            // track name.
            let names = conf_leaf.keys();
            if names.iter().all(|k| conf_leaf.get(k).is_hash()) && names != ["rules"] {
                for track_name in names {
                    dbg_group!(cx, "conf", format!("adding named track [{track_name}]"));
                    let track = conf_leaf.get(&track_name);
                    assign_name(&track, &track_name);
                    tracks.push(track);
                }
            } else {
                dbg_group!(cx, "conf", "found single unnamed track block");
                tracks.push(conf_leaf.clone());
            }
        }
        V::Arr(list) => {
            // Several blocks. The named ones are hashes with a hash as the only value.
            for (i, track) in conf_leaf.list().into_iter().enumerate() {
                let named = match track.keys().as_slice() {
                    [name] => Some((name.clone(), track.get(name))).filter(|t| t.1.is_hash()),
                    _ => None,
                };
                if let Some((track_name, track)) = named {
                    if let Some(entry) = list.borrow_mut().get_mut(i) {
                        *entry = track.clone();
                    }
                    assign_name(&track, &track_name);
                    dbg_group!(
                        cx,
                        "conf",
                        format!("adding named track block [{track_name}]")
                    );
                    tracks.push(track);
                } else {
                    dbg_group!(cx, "conf", "adding unnamed track block");
                    tracks.push(track);
                }
            }
        }
        _ => {}
    }
    assign_auto_id(cx, &tracks);

    for t in &tracks {
        if !t.get("type").defined() {
            assign_param(t, "type", track_default);
            if !t.get("type").truthy() {
                t.set("type", track_type);
            }
        }
        assign_param(t, "file", track_default);
        if !t.get("file").defined() {
            warning(cx, "track_has_no_file", &[t.get("id"), t.get("type")]);
        }
    }
    assign_defaults(cx, &tracks, track_default)?;
    Ok(tracks)
}
/// Tracks of `<plots>`. Plot blocks cannot be named, because a block may hold nothing but
/// `<axes>` or `<backgrounds>`.
pub(crate) fn make_tracks_v2(
    cx: &Ctx,
    conf_leaf: &V,
    track_default: &V,
    track_type: Option<&str>,
) -> Result<Vec<V>> {
    let plot = conf_leaf.get("plot");
    if !plot.is_ref() {
        return Ok(Vec::new());
    }
    let tracks = make_list(&plot);
    for track in &tracks {
        if track.get("id").defined() {
            track.set("__id", track.get("id"));
        }
    }
    assign_auto_id(cx, &tracks);

    for t in &tracks {
        let decoration = t.get("axes").defined() || t.get("backgrounds").defined();
        if !t.get("type").defined() {
            assign_param(t, "type", track_default);
            if let Some(track_type) = track_type
                && !t.get("type").truthy()
            {
                t.set("type", track_type);
            }
            if !t.get("type").defined() {
                if !decoration {
                    return Err(no_type(cx, t));
                }
                warning(cx, "track_has_no_type", &[t.get("id")]);
            }
        }
        assign_param(t, "file", track_default);
        if !t.get("file").defined() {
            if !decoration {
                let args = [t.get("type"), t.get("id"), format!("{t:?}").into()];
                return Err(fatal_error(cx, "track", "no_file", &args));
            }
            warning(cx, "track_has_no_file", &[t.get("id"), t.get("type")]);
        }
    }
    assign_defaults(cx, &tracks, track_default)?;
    Ok(tracks)
}
/// Parameters from `<track_defaults>/<type>.conf` for those set neither in the track nor in the
/// enclosing block.
pub(crate) fn assign_defaults(cx: &Ctx, tracks: &[V], track_default: &V) -> Result<()> {
    let dir = cx.fetch_conf(&["track_defaults"]);
    if !dir.defined() {
        return Ok(());
    }
    let mut confs: HashMap<SmolStr, V> = HashMap::new();
    for track in tracks {
        let track_type = track.get("type");
        if !track_type.defined() {
            continue;
        }
        let track_type = track_type.str();
        let conf = match confs.get(&track_type) {
            Some(conf) => conf.clone(),
            None => {
                let conf =
                    loadconfiguration_return(cx, &format!("{}/{track_type}.conf", dir.str()))?;
                confs.insert(track_type.clone(), conf.clone());
                conf
            }
        };
        let path = [track.clone(), track_default.clone()];
        for default in conf.keys() {
            // A parameter which exists but is undefined was unset on purpose.
            if !seek_parameter(&default, &path).defined() && !track.exists(&default) {
                let value = conf.get(&default);
                dbg_group!(cx, "conf", "default", &track_type, &default, &value);
                track.set(&default, value.deep_clone());
                if default == "color" {
                    track.set("__default_color", 1);
                }
            }
        }
    }
    Ok(())
}
fn assign_auto_id(cx: &Ctx, tracks: &[V]) {
    for (i, track) in tracks.iter().enumerate() {
        let mut id = track.get("id").dor(track.get("__id"));
        if !id.defined() {
            id = format!("track_{i}").into();
            dbg_group!(
                cx,
                "conf",
                format!("adding automatic track id [{}]", id.str())
            );
        }
        track.set("id", &id);
        track.set("__id", id);
    }
}
pub(crate) fn track_type_ok(t: &V) -> bool {
    t.defined() && TYPE_OK.iter().any(|x| t.eq_str(x))
}
pub(crate) fn get_track_types() -> &'static [&'static str] {
    TYPE_OK
}
/// Statistics accessible in rules as `var(plot_min)`, `var(plot_max)`, etc.
pub(crate) fn calculate_track_statistics(cx: &Ctx, track: &V) -> Result<()> {
    let mut values: Vec<f64> = Vec::new();
    // The text of the extreme values is kept, e.g. `488.000`.
    let (mut min, mut max) = (V::Undef, V::Undef);
    for datum in track.get("__data").list() {
        if !show(std::slice::from_ref(&datum)) {
            continue;
        }
        let value = datum.get("data").at(0).get("value");
        let n = match &value {
            V::Num(n) if n.is_finite() => *n,
            V::Str(s) if is_real(s) => value.num(),
            _ => continue,
        };
        values.push(n);
        if !min.defined() || n < min.num() {
            min = value.clone();
        }
        if !max.defined() || n > max.num() {
            max = value;
        }
    }
    if values.is_empty() {
        return Ok(());
    }
    let n = values.len() as f64;
    let mean = values.iter().sum::<f64>() / n;
    let variance = values.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / n;
    let sd = variance.sqrt();
    let plot_stats = V::hash_of([
        ("plot_min", min),
        ("plot_max", max),
        ("plot_avg", mean.into()),
        ("plot_mean", mean.into()),
        ("plot_average", mean.into()),
        ("plot_sd", sd.into()),
        ("plot_stddev", sd.into()),
        ("plot_var", (sd * sd).into()),
        ("plot_n", values.len().into()),
    ]);
    if debug_or_group(cx, "stats") {
        let id = track.get("id").str();
        let args = [
            format!("track {id} stats").into(),
            format!("{plot_stats:?}").into(),
        ];
        printdebug_group(cx, "stats", &args);
    }
    track.set("param", plot_stats);
    Ok(())
}

const PARAM_DEFAULT: &str = "init_counter pre_set_counter post_set_counter pre_increment_counter \
    post_increment_counter increment_counter file url id guides record_limit perturb z show hide \
    axes backgrounds background_color background_stroke_color background_stroke_thickness \
    label_size label_offset label_font";
const PARAM_HIGHLIGHT: &str = "offset r0 r1 layer_with_data fill_color stroke_color \
    stroke_thickness ideogram minsize padding type";
const PARAM_LINK: &str = "offset start end color pattern flat rev reversed inv inverted twist \
    thickness stroke_thickness stroke_color ribbon radius radius1 radius2 bezier_radius crest \
    bezier_radius_purity perturb_crest perturb_bezier_radius perturb_bezier_radius_purity rules \
    use show hide minsize padding type";
const PARAM_CONNECTOR: &str = "connector_dims thickness color r0 r1 inv rev";
const PARAM_PLOT: &str = "start end file minsize angle_shift layers_overflow connector_dims \
    extend_bin label_parallel rotation label_rotate label_radial label_tangential value \
    scale_log_base layers_overflow_color offset padding rpadding thickness layers margin max_gap \
    float fill_color pattern pattern_mapping color color_mapping color_mapping_boundaries \
    pattern_mapping_boundaries stroke_color stroke_thickness orientation r0 r1 glyph glyph_size \
    min max fill_under break_line_distance stroke_type type resolution resolve_order \
    label_snuggle snuggle_tolerance snuggle_link_overlap_test snuggle_sampling snuggle_refine \
    snuggle_link_overlap_tolerance max_snuggle_distance resolve_tolerance normalize_bin_values \
    sort_bin_values bin_values_num overflow overflow_color overflow_font overflow_size \
    link_thickness link_orientation link_color show_links link_dims skip_run min_value_change \
    yoffset rules range";

/// Is `key` acceptable for this type of track? Used with `restrict_parameter_names`.
fn parameter_ok(key: &str, param_list: &str, params: &[&str]) -> bool {
    let key_root = match key.trim_end_matches(|c: char| c.is_ascii_digit()) {
        "" => key.get(..1).unwrap_or(key),
        root => root,
    };
    let names = param_list.split_whitespace();
    let mut names = names
        .chain(PARAM_DEFAULT.split_whitespace())
        .chain(params.iter().copied());
    names.any(|n| key_root == n || key == n || key_root.contains(&format!("{n}*")))
}

/// `parse_parameters($node,$type,$continue,@params)` (from Circos.pm)
///
/// Copy of the parameters of a configuration block or data point that are accepted for this type.
/// With `cont`, others are skipped rather than an error.
pub(crate) fn parse_parameters(
    cx: &Ctx,
    node: &V,
    track_type: &str,
    cont: bool,
    params: &[&str],
) -> Result<V> {
    let param_list = match track_type {
        "default" => PARAM_DEFAULT,
        "highlight" => PARAM_HIGHLIGHT,
        "link" | "link_twoline" => PARAM_LINK,
        "connector" => PARAM_CONNECTOR,
        "plot" | "scatter" | "line" | "histogram" | "tile" | "heatmap" | "text" => PARAM_PLOT,
        _ => {
            let args = [track_type.into()];
            return Err(fatal_error(
                cx,
                "configuration",
                "bad_parameter_type",
                &args,
            ));
        }
    };
    let out = V::hash();
    let V::Hash(node) = node else {
        return Ok(out);
    };
    let node = node.borrow();
    if node.is_empty() {
        return Ok(out);
    }
    let restrictive = not_defined_or_one(&cx.fetch_conf(&["restrict_parameter_names"]));
    for (key, value) in node.iter() {
        if restrictive && !parameter_ok(key, param_list, params) {
            if value.is_ref() || cont {
                continue;
            }
            let args = [key.into(), track_type.into()];
            return Err(fatal_error(
                cx,
                "configuration",
                "unsupported_parameter",
                &args,
            ));
        }
        let value = match value {
            V::Undef => continue,
            V::Str(s) if s.eq_ignore_ascii_case("yes") => V::Num(1.0),
            V::Str(s) if s.eq_ignore_ascii_case("no") => V::Num(0.0),
            v => v.clone(),
        };
        out.set(key, value);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::perl::V;

    #[test]
    fn named_and_unnamed_tracks() {
        let cx = Ctx::new(Default::default(), false);
        let track = |file: &str| V::hash_of([("file", file.into()), ("z", 1.into())]);
        let ids = |conf: &V| {
            let t = make_tracks(&cx, conf, &V::hash(), "link").unwrap();
            t.iter()
                .map(|t| format!("{}={}", t.get("id").str(), t.get("file").str()))
                .collect::<Vec<_>>()
                .join(" ")
        };
        assert_eq!(ids(&track("a")), "track_0=a");
        assert_eq!(
            ids(&V::hash_of([("x", track("a")), ("y", track("b"))])),
            "x=a y=b"
        );
        let list = V::arr(vec![track("a"), V::hash_of([("x", track("b"))])]);
        assert_eq!(ids(&list), "track_0=a x=b");
        assert_eq!(ids(&V::Undef), "");

        let v2 = |t: V| make_tracks_v2(&cx, &V::hash_of([("plot", t)]), &V::hash(), None);
        assert_eq!(v2(track("a")).unwrap_err().id, "no_type");
        assert_eq!(
            v2(V::hash_of([("type", "line".into())])).unwrap_err().id,
            "no_file"
        );
        assert_eq!(v2(V::hash_of([("axes", V::hash())])).unwrap().len(), 1);
    }
    #[test]
    fn parameters() {
        let cx = Ctx::new(Default::default(), false);
        let node = V::hash_of([
            ("r0", "1r".into()),
            ("show", "Yes".into()),
            ("ribbon", "no".into()),
            ("foo", V::hash()),
        ]);
        let parse = |t, cont| parse_parameters(&cx, &node, t, cont, &[]);
        assert_eq!(
            parse("highlight", false).unwrap_err().id,
            "unsupported_parameter"
        );
        let p = parse("highlight", true).unwrap();
        assert_eq!(format!("{p:?}"), r#"{"r0": "1r", "show": 1}"#);
        cx.conf.set("restrict_parameter_names", 0);
        let p = parse("highlight", false).unwrap();
        assert_eq!(
            format!("{p:?}"),
            r#"{"foo": {}, "r0": "1r", "ribbon": 0, "show": 1}"#
        );
        assert_eq!(parse("nope", false).unwrap_err().id, "bad_parameter_type");
    }
    #[test]
    fn statistics() {
        let cx = Ctx::new(Default::default(), false);
        let data = ["1", "2.0", "x", "3.5", "1234567.123456"]
            .map(|v| V::hash_of([("data", vec![V::hash_of([("value", v.into())])].into())]));
        let track = V::hash_of([("__data", V::arr(data.to_vec()))]);
        calculate_track_statistics(&cx, &track).unwrap();
        let stat = |k| track.path(&["param", k]).str();
        assert_eq!(stat("plot_avg"), "308643.405864");
        assert_eq!(stat("plot_stddev"), "534582.307601541");
        assert_eq!((stat("plot_min"), stat("plot_n")), ("1".into(), "4".into()));
    }
}
