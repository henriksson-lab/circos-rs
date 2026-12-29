//! Circos::Karyotype.
//!
//! Chromosomes are defined by lines
//! `chr - name label start end color [options]` and bands by
//! `band chr_name name label start end color [options]`.
//! The label is what appears on the image, the name is used in data files.
use super::configuration::{make_parameter_list_array, parse_var_value};
use super::ctx::Ctx;
use super::debug::printwarning;
use super::error::{Result, fatal_error};
use super::utils::{
    FieldSplit, is_blank, is_comment, is_number, locate_file_opt, make_list, make_set,
    match_string, parse_as_rx, parse_options, scalar,
};
use crate::perl::{IntSpan, Rx, V};
use smol_str::SmolStr;
use std::rc::Rc;

/// `read_karyotype(file=>..)` into `cx.karyotype`.
pub(crate) fn read_karyotype(cx: &Ctx, file: &V) -> Result<()> {
    for file in make_parameter_list_array(cx, &file.str())? {
        read_karyotype_file(cx, &file.str())?;
    }
    Ok(())
}

/// Chromosome name or regular expression, and its color.
pub(crate) type ColorOverride = (String, Option<Rc<Rx>>, String);
/// Entries of `chromosomes_color`, regular expressions first so that names override them.
pub(crate) fn color_overrides(cx: &Ctx) -> Result<Vec<ColorOverride>> {
    let conf = cx.fetch_conf(&["chromosomes_color"]);
    let conf = conf.or(cx.fetch_conf(&["chromosome_color"]));
    let mut list = Vec::new();
    if conf.truthy() {
        for color_pair in make_parameter_list_array(cx, &conf.str())? {
            let (key, value) = parse_var_value(cx, &color_pair.str())?;
            let rx = parse_as_rx(&V::from(&key))?;
            list.push((key, rx, value));
        }
    }
    list.sort_by_key(|c| c.1.is_none());
    Ok(list)
}

fn read_karyotype_file(cx: &Ctx, file: &str) -> Result<()> {
    let karyotype = &cx.karyotype;
    let Some(file_located) = locate_file_opt(cx, file, "karyotype")? else {
        let args = [file.into(), "karyotype".into(), "No such file".into()];
        return Err(fatal_error(cx, "io", "cannot_read", &args));
    };
    let display_order = |chr: &SmolStr| karyotype.path(&[chr, "chr", "display_order"]).int();
    let mut chr_index = karyotype
        .keys()
        .iter()
        .map(display_order)
        .max()
        .map_or(0, |i| i + 1);
    let delim = FieldSplit::new(cx)?;
    let mut colors = None;

    let content = cx.read_text(&file_located)?;
    let mut tok = Vec::new();
    for line in content.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if is_blank(line) || is_comment(line) {
            continue;
        }
        delim.split(line, &mut tok);
        let field = |i: usize| tok.get(i).map_or("", |t| t.as_ref());
        let (kind, parent, name, label) = (field(0), field(1), field(2), field(3));
        let coord = |i: usize| scalar(&field(i).replace([',', '_'], ""));
        let (start, end) = (coord(4), coord(5));

        if !is_number(cx, &start, "int", false, None, None)?
            || !is_number(cx, &end, "int", false, None, None)?
        {
            let args = [start, end];
            return Err(fatal_error(
                cx,
                "data",
                "malformed_karyotype_coordinates",
                &args,
            ));
        }
        if end.num() <= start.num() {
            let args = [start, end];
            return Err(fatal_error(
                cx,
                "data",
                "inconsistent_karyotype_coordinates",
                &args,
            ));
        }
        if tok.len() != 7 && tok.len() != 8 {
            return Err(fatal_error(
                cx,
                "data",
                "bad_karyotype_format",
                &[line.into()],
            ));
        }
        let set = make_set(cx, &start, &end, true)?;
        let data = V::hash_of([
            ("start", start),
            ("end", end),
            ("size", set.cardinality().into()),
            ("set", set.into()),
            ("name", name.into()),
            ("label", label.into()),
            ("parent", parent.into()),
            ("color", field(6).to_ascii_lowercase().into()),
            ("options", parse_options(cx, field(7))?),
        ]);

        if kind.contains("chr") {
            data.set("chr", name);
            data.set("scale", 1);
            data.set("display_order", chr_index);
            chr_index = chr_index.saturating_add(1);
            if karyotype.path(&[name, "chr"]).truthy() {
                let args = [name.into()];
                return Err(fatal_error(cx, "data", "repeated_chr_in_karyotype", &args));
            }
            if colors.is_none() {
                colors = Some(color_overrides(cx)?);
            }
            for (key, rx, value) in colors.iter().flatten() {
                let found = match rx {
                    Some(rx) => rx.is_match(name),
                    None => match_string(&name.into(), key),
                };
                if found {
                    data.set("color", value);
                }
            }
            karyotype.set_path(&[name, "chr"], data);
        } else if kind.contains("band") {
            data.set("chr", parent);
            let bands = karyotype.path(&[parent, "band"]);
            if bands.is_arr() {
                bands.push(data);
            } else {
                karyotype.set_path(&[parent, "band"], vec![data]);
            }
        } else {
            let args = [kind.into(), line.into()];
            return Err(fatal_error(cx, "data", "unknown_karyotype_line", &args));
        }
    }
    Ok(())
}

/// Bands must belong to a chromosome and lie within it. Bands that overlap by more than one base
/// or do not cover the chromosome give a warning, as does a parent field.
pub(crate) fn validate_karyotype(cx: &Ctx) -> Result<()> {
    for chr in cx.karyotype.keys() {
        let entry = cx.karyotype.get(&chr);
        let c = entry.get("chr");
        if !c.truthy() {
            return Err(fatal_error(
                cx,
                "data",
                "band_on_missing_chr",
                &[chr.into()],
            ));
        }
        if !c.get("parent").eq_str("-") {
            let text = format!(
                "Chromosome [{chr}] has a parent field. Chromosome parents are not currently supported"
            );
            printwarning(cx, &[text.into()])?;
        }
        let chrset = c.get("set").span().unwrap_or_default();
        let mut bandcoverage = IntSpan::new();
        for band in make_list(&entry.get("band")) {
            let set = band.get("set").span().unwrap_or_default();
            let name = band.get("name");
            if set.diff(&chrset).cardinality() != 0 {
                return Err(fatal_error(
                    cx,
                    "data",
                    "band_sticks_out",
                    &[name, chr.into()],
                ));
            } else if set.intersect(&bandcoverage).cardinality() > 1 {
                let text = format!(
                    "Band [{}] for chromosome [{chr}] overlaps with other bands",
                    name.str()
                );
                printwarning(cx, &["data".into(), text.into()])?;
            }
            bandcoverage = bandcoverage.union(&set);
        }
        let covered = bandcoverage.cardinality();
        if covered != 0 && covered < chrset.cardinality() {
            let text = format!("Bands for chromosome [{chr}] do not cover entire chromosome");
            printwarning(cx, &[text.into()])?;
        }
    }
    Ok(())
}

/// Assign `sort_idx` to each chromosome: first the names with a number, by their leading
/// non-digits and then the number; then the others alphabetically.
pub(crate) fn sort_karyotype(cx: &Ctx) -> Result<()> {
    let k = &cx.karyotype;
    let mut chrs = k.keys();
    chrs.sort_by_key(|c| k.path(&[c, "chr", "display_order"]).int());

    let is_digit = |c: char| c.is_ascii_digit();
    let (mut with_num, mut others): (Vec<_>, Vec<_>) =
        chrs.into_iter().partition(|c| c.contains(is_digit));
    let sort_key = |c: &SmolStr| {
        let start = c.find(is_digit).unwrap_or(c.len());
        let (non_digit, rest) = c.split_at(start);
        let end = rest.find(|c| !is_digit(c)).unwrap_or(rest.len());
        let digit: f64 = rest[..end].parse().unwrap_or(0.0);
        (SmolStr::new(non_digit), digit)
    };
    with_num.sort_by(|a, b| {
        let (a, b) = (sort_key(a), sort_key(b));
        a.0.cmp(&b.0).then(a.1.total_cmp(&b.1))
    });
    others.sort();
    for (i, chr) in with_num.iter().chain(&others).enumerate() {
        k.path(&[chr, "chr"]).set("sort_idx", i);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::circos::error::Error;

    fn read(text: &str) -> std::result::Result<Ctx, Error> {
        let files = [("k.txt".to_string(), std::sync::Arc::from(text.as_bytes()))];
        let cx = Ctx::new(files.into(), false);
        cx.conf.set("paranoid", 1);
        read_karyotype(&cx, &"k.txt".into())?;
        validate_karyotype(&cx)?;
        sort_karyotype(&cx)?;
        Ok(cx)
    }
    #[test]
    fn chromosomes_and_bands() {
        let cx = read(
            "chr - b B 0 1,000 Blue url=x,z=1\r\n  # c\n\nchr - a10 A 0 100 red\n\
             chr - a9 A 5 6 red\nband a10 q1 q1 0 50 gpos\nband a10 q2 q2 50 100 gneg",
        )
        .unwrap();
        let k = &cx.karyotype;
        let b = k.path(&["b", "chr"]);
        assert_eq!(b.get("size").int(), 1001);
        assert_eq!(b.get("color").str(), "blue");
        assert_eq!(b.path(&["options", "url"]).str(), "x");
        assert_eq!(
            k.path(&["a10", "band"])
                .at(1)
                .get("set")
                .span()
                .unwrap()
                .run_list(),
            "50-100"
        );
        let index = |c: &str, key| k.path(&[c, "chr", key]).int();
        assert_eq!(
            ["b", "a10", "a9"].map(|c| index(c, "display_order")),
            [0, 1, 2]
        );
        assert_eq!(["b", "a10", "a9"].map(|c| index(c, "sort_idx")), [2, 1, 0]);
    }
    #[test]
    fn errors() {
        for (text, id) in [
            ("chr - a A 0 0 red", "inconsistent_karyotype_coordinates"),
            ("chr - a A 0 x red", "malformed_karyotype_coordinates"),
            ("chr - a A 0 10", "bad_karyotype_format"),
            (
                "chr - a A 0 10 red\nchr - a A 0 10 red",
                "repeated_chr_in_karyotype",
            ),
            ("foo - a A 0 10 red", "unknown_karyotype_line"),
            ("band a x x 0 10 red", "band_on_missing_chr"),
            ("chr - a A 0 10 red\nband a x x 0 11 red", "band_sticks_out"),
            ("chr - a A 0 10 red\nband a x x 0 9 red", "paranoid"),
            ("chr b a A 0 10 red", "paranoid"),
            ("chr - a A 0 1e999 red", "malformed_karyotype_coordinates"),
            ("chr - a A 0 99999999999999999999 red", "malformed_span"),
        ] {
            assert_eq!(
                read(text).err().map(|e| e.id).as_deref(),
                Some(id),
                "{text}"
            );
        }
    }
}
