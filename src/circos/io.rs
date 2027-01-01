//! Circos::IO.
use super::ctx::Ctx;
use super::debug::dbg_group;
use super::error::{Error, Result, fatal_error};
use super::utils::{FieldSplit, is_real, is_space, make_set, parse_options, scalar, user_rx};
use super::{colors, datapoint, ideogram, track, unit};
use crate::perl::num::cmp_num;
use crate::perl::{IntSpan, V};
use regex::Regex;
use smol_str::SmolStr;
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::LazyLock;

/// Bands of `chr` named `band` or `band.*`, as a data point. If none match, the coordinates are
/// undefined.
fn band_to_coord(cx: &Ctx, chr: &str, band: &str) -> Result<V> {
    let whole = user_rx(&format!(r"(?xi){band}( \. | $ )"))?;
    // The name of a chromosome arm covers all its bands.
    let arm = if band.ends_with(['p', 'q']) {
        Some(user_rx(&format!("^{band}"))?)
    } else {
        None
    };
    let mut span = IntSpan::new();
    for b in cx.karyotype.path(&[chr, "band"]).list() {
        let name = b.get("name").str();
        if (whole.is_match(&name) || arm.as_ref().is_some_and(|a| a.is_match(&name)))
            && let Some(set) = b.get("set").span()
        {
            dbg_group!(
                cx,
                "band",
                chr,
                band,
                "includes",
                name,
                set.min(),
                set.max()
            );
            span = span.union(&set);
        }
    }
    dbg_group!(cx, "band", chr, band, "span", span.min(), span.max());
    Ok(V::hash_of([
        ("chr", chr.into()),
        ("start", span.min().into()),
        ("end", span.max().into()),
    ]))
}

const COORD: &[&str] = &["chr", "start", "end"];
const COORD_OPTIONS: &[&str] = &["chr", "start", "end", "options"];
const COORD_VALUE_OPTIONS: &[&str] = &["chr", "start", "end", "value", "options"];
const LINK_TRANSLOCATION: &[&str] = &["kstring", "options"];
const LINK_TWOLINE: &[&str] = &["id", "chr", "start", "end", "options"];
const LINK: &[&str] = &["chr", "start", "end", "chr", "start", "end", "options"];

/// Description of the expected format, if `value` does not have it.
fn bad_format(field: &str, value: &str) -> Option<&'static str> {
    let word = |c: u8| c.is_ascii_alphanumeric() || b"_.:&-|".contains(&c);
    let coord = |c: u8| c.is_ascii_digit() || c == b',' || c == b'_';
    let (ok, comment) = match field {
        "chr" => (
            !value.is_empty() && value.bytes().all(word),
            "word with optional -.:&|",
        ),
        "start" | "end" => {
            let v = value.strip_prefix('-').unwrap_or(value);
            (!v.is_empty() && v.bytes().all(coord), "integer")
        }
        "value" => (!value.is_empty(), "non-empty string"),
        "options" => (value.contains('='), "variable value pair (x=y)"),
        "kstring" => (!value.is_empty(), "ISCN string"),
        _ => return None,
    };
    (!ok).then_some(comment)
}

/// `is_number($x,"real",0)`
fn is_real_value(x: &V) -> bool {
    match x {
        V::Num(n) => n.is_finite(),
        V::Str(s) => is_real(s),
        _ => false,
    }
}

/// `read_data_file($file,$type,$options,$KARYOTYPE)`: list of {data=>[..],param=>{..}}
///
/// Lines are `chr start end [value] [options]`, or for links either
/// `chr start end chr start end [options]` or two lines of `id chr start end [options]`.
/// `options` is `var1=value1,var2=value2,...`.
pub(crate) fn read_data_file(
    cx: &Ctx,
    file: &str,
    track_type: &str,
    options: &V,
) -> Result<Vec<V>> {
    static COMMENT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[ \t\n\r\x0b\x0c]+#").unwrap());
    static KSTRING: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"t\((.+);(.+)\)\((.+);(.+)\)").unwrap());

    let content = cx.read_text(file)?;
    dbg_group!(cx, "io", "reading input file", file, "type", track_type);

    let mut line_type = track_type;
    let is_link = track_type.contains("link");
    let param_type = if is_link { "link" } else { track_type };

    let file_rx = options.get("file_rx");
    let file_rx = if file_rx.truthy() {
        Some(user_rx(&file_rx.str())?)
    } else {
        None
    };
    let min_value_change = options.get("min_value_change");
    let skip_run = options.get("skip_run").truthy();
    let padding = options.get("padding");
    let minsize = options.get("minsize");
    let addset = options.get("addset").truthy();
    let record_limit = options.get("record_limit");
    let delim = FieldSplit::new(cx)?;

    let mut data: Vec<V> = Vec::new();
    // Ends of links defined on two lines, by link id.
    let mut links: BTreeMap<SmolStr, Vec<V>> = BTreeMap::new();
    let mut hide_link_twoline: HashSet<SmolStr> = HashSet::new();
    let mut prev_value = V::Undef;
    let (mut recnum, mut linenum) = (0usize, 0usize);
    // Whether a chromosome is displayed; `None` if it is not in the karyotype.
    let mut displayed: HashMap<SmolStr, Option<bool>> = HashMap::new();
    let mut tok: Vec<Cow<'_, str>> = Vec::new();

    'line: for line in content.split('\n') {
        let mut line = line.trim_start_matches(is_space);
        if line.contains('#')
            && let Some(m) = COMMENT.find(line)
        {
            line = &line[..m.start()];
        }
        line = line.strip_suffix('\r').unwrap_or(line);
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if file_rx.as_ref().is_some_and(|r| !r.is_match(line)) {
            continue;
        }
        linenum += 1;
        delim.split(line, &mut tok);
        if is_link {
            line_type = match tok.len() {
                0..3 => "link_translocation",
                3..6 => "link_twoline",
                _ => "link",
            };
        }
        let twoline = line_type == "link_twoline";

        let mut fields = match line_type {
            "scatter" | "line" | "histogram" | "heatmap" | "highlight" | "tile" | "text"
            | "connector" => COORD_VALUE_OPTIONS,
            "link_translocation" => LINK_TRANSLOCATION,
            "link_twoline" => LINK_TWOLINE,
            "link" => LINK,
            _ => {
                let args = [track_type.into(), track::get_track_types().join(",").into()];
                return Err(fatal_error(cx, "track", "bad_type", &args));
            }
        };
        let coord_only = matches!(line_type, "tile" | "highlight" | "connector");
        let count_ok = if is_link {
            tok.len() != 3
        } else if tok.len() == fields.len() {
            true
        } else if tok.len() == fields.len() - 1 {
            // Either the value or the options are missing.
            if tok.last().is_some_and(|t| t.contains('=')) {
                fields = COORD_OPTIONS;
            }
            true
        } else {
            fields = if coord_only { COORD } else { fields };
            coord_only && tok.len() == 3
        };
        if !count_ok {
            let args = [
                line.into(),
                file.into(),
                line_type.into(),
                fields.join(" ").into(),
            ];
            return Err(fatal_error(cx, "parsedata", "bad_field_count", &args));
        }

        let mut points = vec![V::hash()];
        let mut param = V::hash();
        for (&field, value) in fields.iter().zip(&tok) {
            if let Some(comment) = bad_format(field, value) {
                let args = [
                    field.into(),
                    value.as_ref().into(),
                    comment.into(),
                    file.into(),
                    line.into(),
                ];
                return Err(fatal_error(cx, "parsedata", "bad_field_format", &args));
            }
            match field {
                "chr" => {
                    let shown = match displayed.get(value.as_ref()) {
                        Some(&s) => s,
                        None => {
                            let k = &cx.karyotype;
                            let s = k
                                .exists(value)
                                .then(|| k.path(&[value, "chr", "display"]).truthy());
                            displayed.insert(value.as_ref().into(), s);
                            s
                        }
                    };
                    match shown {
                        None if cx.conf.get("undefined_ideogram").eq_str("exit") => {
                            let args = [value.as_ref().into(), file.into(), line.into()];
                            return Err(fatal_error(cx, "parsedata", "no_such_ideogram", &args));
                        }
                        // The other end is dropped too.
                        None | Some(false) if twoline => {
                            hide_link_twoline.insert(points[0].get("id").str());
                        }
                        _ => {}
                    }
                    if shown != Some(true) {
                        continue 'line;
                    }
                }
                "id" if hide_link_twoline.contains(value.as_ref()) => continue 'line,
                _ => {}
            }
            let stored: V = match field {
                "options" => {
                    param = parse_options(cx, value)?;
                    continue;
                }
                "kstring" => {
                    param = V::hash_of([("kstring", value.as_ref().into())]);
                    continue;
                }
                "start" | "end" if value.contains([',', '_']) => {
                    scalar(&value.replace([',', '_'], ""))
                }
                "start" | "end" | "value" => scalar(value),
                _ => value.as_ref().into(),
            };
            // A repeated field belongs to the other end of a link.
            if points[0].exists(field) {
                if points.len() == 1 {
                    points.push(V::hash());
                }
                points[1].set(field, stored);
                continue;
            }
            points[0].set(field, stored.clone());
            if field == "value" && prev_value.defined() {
                // Adjacent data points must differ by a minimum amount.
                if min_value_change.truthy()
                    && (stored.num() - prev_value.num()).abs() < min_value_change.num()
                {
                    continue 'line;
                }
                // Consecutive data points with the same value are dropped.
                if skip_run && stored.str() == prev_value.str() {
                    continue 'line;
                }
            }
        }
        prev_value = points[0].get("value");

        // ISCN strings such as t(9;22)(q34;q11)
        if line_type == "link_translocation" {
            let kstr = param.get("kstring").str();
            let Some(c) = KSTRING.captures(&kstr) else {
                continue;
            };
            let (chr1, chr2) = (format!("hs{}", &c[1]), format!("hs{}", &c[2]));
            if !cx.karyotype.exists(&chr1) || !cx.karyotype.exists(&chr2) {
                continue;
            }
            points = vec![
                band_to_coord(cx, &chr1, &c[3])?,
                band_to_coord(cx, &chr2, &c[4])?,
            ];
        }

        let id = points[0].get("id").str();
        let datum = V::hash_of([("data", points.clone().into()), ("param", param.clone())]);
        if !ideogram::is_on_ideogram(cx, &datum)? {
            if twoline {
                hide_link_twoline.insert(id);
            }
            continue;
        }

        // Reversed coordinates are swapped and flagged.
        let mut num_rev = 0;
        for point in &points {
            let (start, end) = (point.get("start"), point.get("end"));
            let rev = start.num() > end.num();
            if rev {
                point.set("start", end);
                point.set("end", start);
                num_rev += 1;
            }
            point.set("rev", i32::from(rev));
        }
        // An odd number of reversed ends makes an inverted link.
        if is_link && !param.get("inv").defined() {
            param.set("inv", num_rev % 2);
        }
        if line_type != "text" && line_type != "tile" {
            let padding = padding.clone().or(param.get("padding"));
            if padding.truthy() {
                let padding = padding.num();
                for point in &points {
                    point.set("start", point.get("start").num() - padding);
                    point.set("end", point.get("end").num() + padding);
                }
            }
        }
        let minsize = minsize.clone().or(param.get("minsize"));
        if minsize.truthy() {
            let minsize = unit::unit_parse(cx, &minsize, None, None, None)?;
            datapoint::apply_filter(cx, "minsize", minsize, &datum)?;
        }
        if addset {
            for point in &points {
                let set = make_set(cx, &point.get("start"), &point.get("end"), false)?;
                point.set("set", set);
            }
        }

        // Links on one and on two lines cannot be combined in a file.
        if if twoline {
            !data.is_empty()
        } else {
            !links.is_empty()
        } {
            return Err(mixed_formats(file));
        }
        let value = points[0].get("value");
        if twoline {
            if !hide_link_twoline.contains(&id) {
                links.entry(id.clone()).or_default().push(datum);
            }
        } else if line_type == "histogram" && value.str().contains(',') {
            stack_values(cx, &datum, &value.str(), options, &mut data)?;
        } else {
            data.push(datum);
        }
        recnum += 1;
        if record_limit.truthy() && recnum as f64 >= record_limit.num() {
            if twoline {
                // Upstream drops the link also if this is its second line (CIRCOS-B082).
                if links.get(&id).is_none_or(|ends| ends.len() != 2) {
                    hide_link_twoline.insert(id);
                }
            }
            break;
        }
    }
    dbg_group!(
        cx,
        "io",
        "read",
        format!("{recnum}/{linenum}"),
        "records/lines"
    );

    // Combine the two lines of each link.
    for (linkid, ends) in links {
        if hide_link_twoline.contains(&linkid) {
            continue;
        }
        let (points, param) = (V::arr(Vec::new()), V::hash());
        for datum in &ends {
            points.push(datum.path(&["data"]).at(0));
            let p = datum.get("param");
            for k in p.keys() {
                param.set(&k, p.get(&k));
            }
        }
        let num_coords = ends.len();
        let datum = V::hash_of([("data", points), ("param", param)]);
        if num_coords != 2 {
            let dump = format!("{datum:?}");
            return Err(if num_coords == 1 {
                let args = [linkid.into(), file.into(), dump.into()];
                fatal_error(cx, "links", "single_entry", &args)
            } else {
                let args = [linkid.into(), file.into(), num_coords.into(), dump.into()];
                fatal_error(cx, "links", "too_many_entries", &args)
            });
        }
        data.push(datum);
    }

    let has_neighbours = ["scatter", "heatmap", "hist", "line"]
        .iter()
        .any(|t| track_type.contains(t));
    let value_at = |i: usize| {
        data.get(i)
            .map_or(V::Undef, |d| d.get("data").at(0).get("value"))
    };
    for (i, datum) in data.iter().enumerate() {
        let param = track::parse_parameters(cx, &datum.get("param"), param_type, false, &[])?;
        param.set("i", i);
        if has_neighbours && datum.get("data").at(0).exists("value") {
            let value = value_at(i);
            let prev = i.checked_sub(1).map_or(V::Undef, value_at);
            let next = value_at(i + 1);
            if is_real_value(&value) && is_real_value(&prev) && is_real_value(&next) {
                param.set("prev_delta", value.num() - prev.num());
                param.set("next_delta", next.num() - value.num());
            }
            param.set("prev_value", prev);
            param.set("next_value", next);
        }
        datum.set("param", param);
    }
    Ok(data)
}
fn mixed_formats(file: &str) -> Error {
    Error::other(
        "mixed_link_formats",
        format!("Link file [{file}] has both links on one line and links on two lines."),
    )
}

/// Append one datum for each of the comma separated `values` of a stacked histogram.
fn stack_values(cx: &Ctx, datum: &V, values: &str, options: &V, data: &mut Vec<V>) -> Result<()> {
    let values = values.trim_end_matches(',');
    let values: Vec<f64> = values
        .split(',')
        .filter(|_| !values.is_empty())
        .map(crate::perl::str_to_num)
        .collect();
    let sum: f64 = values.iter().sum();
    let mut sorted: Vec<(usize, f64)> = values.into_iter().enumerate().collect();
    if options.get("sort_bin_values").truthy() {
        sorted.sort_by(|a, b| cmp_num(b.1, a.1));
    }
    if options.get("normalize_bin_values").truthy() && sum != 0.0 {
        sorted.iter_mut().for_each(|v| v.1 /= sum);
    }
    let n = options.get("bin_values_num");
    if n.truthy() {
        sorted.truncate(n.int().max(0) as usize);
    }

    // Parameters given as lists, with one element per value.
    let mut lists: Vec<(SmolStr, Vec<V>)> = Vec::new();
    let track_param = options.get("param");
    for name in track_param.keys() {
        let value = datum.path(&["param", &name]).or(track_param.get(&name));
        if !value.defined() {
            continue;
        }
        let list: Vec<V> = if name == "fill_color" {
            colors::color_to_list(cx, &value)?
        } else if name.ends_with("color") && colors::is_definition(cx, &value.str()) {
            vec![value]
        } else {
            let value = value.str();
            let value = value.trim_end_matches(|c| c == ',' || is_space(c));
            let trim = |v: &str| V::from(v.trim_matches(is_space));
            let is_color = name.ends_with("color");
            let items = colors::split_list(value, |c| c == ',', is_color);
            let items = items.filter(|_| !value.is_empty());
            items.map(trim).collect()
        };
        if !list.is_empty() {
            lists.push((name, list));
        }
    }

    let mut cumulsum = 0.0;
    for (i, &(value_idx, value)) in sorted.iter().enumerate() {
        cumulsum += value;
        let thisdatum = datum.deep_clone();
        thisdatum.get("data").at(0).set("value", cumulsum);
        let param = thisdatum.get("param");
        // The first value has the highest z.
        param.set("z", sorted.len() - i);
        for (name, list) in &lists {
            param.set(name, &list[value_idx % list.len()]);
            param.set("stacked", 1);
        }
        data.push(thisdatum);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cx(text: &[u8]) -> Ctx {
        let files = [("d.txt".to_string(), std::sync::Arc::from(text))];
        let cx = Ctx::new(files.into(), false);
        cx.conf.set("restrict_parameter_names", 0);
        cx.conf.set("file_delim", "\\s");
        cx.conf.set("file_delim_collapse", 1);
        for (c, display) in [("a", true), ("b", true), ("c", false)] {
            let set = V::set_of(IntSpan::from_range(0, 1000));
            let bands = V::arr(vec![
                V::hash_of([
                    ("name", "q1.1".into()),
                    ("set", IntSpan::from_range(5, 9).into()),
                ]),
                V::hash_of([
                    ("name", "q12".into()),
                    ("set", IntSpan::from_range(9, 20).into()),
                ]),
            ]);
            let k = V::hash_of([
                ("chr", V::hash_of([("display", display.into())])),
                ("band", bands),
            ]);
            cx.karyotype.set(c, &k);
            cx.karyotype.set(format!("hs{c}"), k);
            if display {
                for chr in [c.to_string(), format!("hs{c}")] {
                    cx.ideograms.borrow_mut().push(V::hash_of([
                        ("chr", chr.into()),
                        ("covers", vec![V::hash_of([("set", set.clone())])].into()),
                    ]));
                }
            }
        }
        cx
    }
    fn read(text: &str, track_type: &str, options: V) -> std::result::Result<String, String> {
        let data = read_data_file(&cx(text.as_bytes()), "d.txt", track_type, &options);
        let point = |p: &V| {
            let rev = if p.get("rev").truthy() { "~" } else { "" };
            let coord = [p.get("chr"), p.get("start"), p.get("end")].map(|v| v.str());
            format!("{rev}{} {}", coord.join(":"), p.get("value").str())
        };
        let datum = |d: &V| {
            let points: Vec<_> = d.get("data").list().iter().map(point).collect();
            points.join("+").trim_end().to_string()
        };
        data.map(|d| d.iter().map(datum).collect::<Vec<_>>().join(" | "))
            .map_err(|e| e.id)
    }
    #[test]
    fn plots() {
        let text = "a 1 100 5\r\nb 200 1_50 1.50 z=1 # x\n#\n\nc 1 2 3\nzz 1 2 3\na 2000 3000 4\nb 7 8 1.5";
        assert_eq!(
            read(text, "line", V::hash()).unwrap(),
            "a:1:100 5 | ~b:150:200 1.50 | b:7:8 1.5"
        );
        let padding = V::hash_of([("padding", 5.into()), ("record_limit", 1.into())]);
        assert_eq!(read(text, "line", padding).unwrap(), "a:-4:105 5");
        let change = V::hash_of([("min_value_change", 3.into())]);
        assert_eq!(
            read(text, "line", change).unwrap(),
            "a:1:100 5 | ~b:150:200 1.50"
        );
        assert_eq!(
            read("a 1 2 z=1\na 3 4", "tile", V::hash()).unwrap(),
            "a:1:2 | a:3:4"
        );
        assert_eq!(read("", "tile", V::hash()).unwrap(), "");
        for (text, id) in [
            ("a 1 2", "bad_field_count"),
            ("a 1.5 2 3", "bad_field_format"),
            ("a 1 2 3 x", "bad_field_format"),
        ] {
            assert_eq!(read(text, "line", V::hash()).unwrap_err(), id);
        }
        let d = read_data_file(&cx(b"a 1 2 \xff"), "d.txt", "text", &V::hash()).unwrap();
        assert_eq!(d[0].get("data").at(0).get("value").str(), "ÿ");
    }
    #[test]
    fn neighbours() {
        let d = read_data_file(
            &cx(b"a 1 2 3\na 2 3 5\na 3 4 4"),
            "d.txt",
            "line",
            &V::hash(),
        );
        let p = d.unwrap()[1].get("param");
        let expected =
            r#"{"i": 1, "next_delta": -1, "next_value": 4, "prev_delta": 2, "prev_value": 3}"#;
        assert_eq!(format!("{p:?}"), expected);
    }
    #[test]
    fn stacked_histogram() {
        let options = |k: &str| {
            let param = V::hash_of([("color", "x,y".into())]);
            V::hash_of([(k, 2.into()), ("param", param)])
        };
        let values = |k| read("a 1 2 1,5,2", "histogram", options(k)).unwrap();
        assert_eq!(values("-"), "a:1:2 1 | a:1:2 6 | a:1:2 8");
        assert_eq!(values("sort_bin_values"), "a:1:2 5 | a:1:2 7 | a:1:2 8");
        assert_eq!(
            values("normalize_bin_values"),
            "a:1:2 0.125 | a:1:2 0.75 | a:1:2 1"
        );
        assert_eq!(values("bin_values_num"), "a:1:2 1 | a:1:2 6");
        let o = options("sort_bin_values");
        let d = read_data_file(&cx(b"a 1 2 1,5,2"), "d.txt", "histogram", &o).unwrap();
        let param = |k: &str| {
            d.iter()
                .map(|d| d.path(&["param", k]).str())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            (param("color").join(""), param("z").join("")),
            ("yxx".into(), "321".into())
        );
    }
    #[test]
    fn links() {
        let link = |t: &str| read(t, "link", V::hash());
        assert_eq!(
            link("a 1 2 b 4 3 z=1\na 1 2 c 1 2").unwrap(),
            "a:1:2 +~b:3:4"
        );
        assert_eq!(
            link("x a 1 2\ny a 3 4\nx b 5 6\ny c 7 8").unwrap(),
            "a:1:2 +b:5:6"
        );
        // The limit counts lines; only a link that it splits is left out.
        let text = "x a 1 2\nx b 5 6\ny a 3 4\ny b 7 8\nz a 5 6\nz b 1 2";
        for (limit, want) in [
            (1, ""),
            (2, "a:1:2 +b:5:6"),
            (3, "a:1:2 +b:5:6"),
            (4, "a:1:2 +b:5:6 | a:3:4 +b:7:8"),
        ] {
            let options = V::hash_of([("record_limit", limit.into())]);
            assert_eq!(read(text, "link", options).unwrap(), want, "{limit}");
        }
        // One end is not in the karyotype.
        for text in ["y b 3 4\ny zz 1 2\n", "y zz 1 2\ny b 3 4\n"] {
            let text = format!("{text}x a 1 2\nx b 5 6");
            assert_eq!(link(&text).unwrap(), "a:1:2 +b:5:6");
        }
        assert_eq!(link("x a 1 2").unwrap_err(), "single_entry");
        assert_eq!(
            link("x a 1 2\nx a 1 2\nx a 1 2").unwrap_err(),
            "too_many_entries"
        );
        assert_eq!(
            link("x a 1 2\na 1 2 b 3 4").unwrap_err(),
            "mixed_link_formats"
        );
        assert_eq!(
            link("t(a;b)(q1;q)\nt(a;zz)(q1;q)\nfoo").unwrap(),
            "hsa:5:9 +hsb:5:20"
        );
    }
}
