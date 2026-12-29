//! Circos::Ideogram.
use super::ctx::Ctx;
use super::debug::{dbg_group, debug_or_group, printdebug_group};
use super::error::{Error, Result, fatal_error};
use super::layout::get_ideograms_by_name;
use super::utils::{parse_as_rx, user_rx};
use crate::perl::{IntSpan, Rx, V, fmt_num, split_rx, str_to_num};
use regex::Regex;
use smol_str::{SmolStr, format_smolstr};
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::LazyLock;

/// Element of `chromosomes` or `chromosomes_breaks`: `[-]name[tag]:runlist`, with the tag and the
/// run list optional. The name can be a regular expression `/.../`.
struct Record {
    chr: Option<String>,
    rx: Option<Rc<Rx>>,
    reject: bool,
    tag: Option<String>,
    runlist: Option<String>,
}

/// `split(/\s*;\s*/, $string)`
fn split_records(string: &str) -> Vec<&str> {
    static DELIM: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"[ \t\n\r\x0b\x0c]*;[ \t\n\r\x0b\x0c]*").unwrap());
    let mut records: Vec<&str> = DELIM.split(string).collect();
    while records.last().is_some_and(|r| r.is_empty()) {
        records.pop();
    }
    records
}

fn make_key(chr: &str, tag: &str) -> SmolStr {
    format_smolstr!("{chr}_{tag}")
}

/// Determine which chromosomes are displayed, from the parameters `chromosomes`,
/// `chromosomes_breaks`, `chromosomes_display_default` and `chromosomes_order_by_karyotype`.
///
/// Returns {chr, tag, idx, accept, set} for the accepted regions, and adds
/// `{display_region}{accept,reject}` to the chromosomes of the karyotype.
pub(crate) fn parse_chromosomes(cx: &Ctx) -> Result<Vec<V>> {
    let karyotype = &cx.karyotype;
    let conf = &cx.conf;
    let sorted_by = |key: &str| {
        let mut chrs = karyotype.keys();
        chrs.sort_by_key(|c| karyotype.path(&[c, "chr", key]).int());
        chrs
    };
    let print_list = |title: &str, chrs: &[SmolStr]| {
        if debug_or_group(cx, "chrfilter") {
            let msg: Vec<V> = std::iter::once(title.into())
                .chain(chrs.iter().map(V::from))
                .collect();
            printdebug_group(cx, "chrfilter", &msg);
        }
    };
    let mut chrs_in_k = sorted_by("display_order");
    print_list("karyotypeorder", &chrs_in_k);
    let chrs_in_k_native_sort = sorted_by("sort_idx");
    print_list("nativesort", &chrs_in_k_native_sort);

    if conf.get("chromosomes_display_default").truthy() {
        if !conf.get("chromosomes_order_by_karyotype").truthy() {
            chrs_in_k.clone_from(&chrs_in_k_native_sort);
        }
        // Extend `chromosomes` to all chromosomes of the karyotype.
        let chromosomes = conf.get("chromosomes");
        let chrs_in_c: Vec<Record> = if chromosomes.truthy() {
            split_records(&chromosomes.str())
                .into_iter()
                .map(|r| parse_chromosomes_record(cx, r))
                .collect::<Result<_>>()?
        } else {
            Vec::new()
        };
        let mut chrs_ordered: Vec<String> = Vec::new();
        for chr in &chrs_in_k {
            let mut accept = true;
            let mut found: Vec<&Record> = Vec::new();
            // Names take precedence over regular expressions; the last match decides.
            for isrx in [true, false] {
                for c in chrs_in_c.iter().filter(|c| c.rx.is_some() == isrx) {
                    let matches = match &c.rx {
                        Some(rx) => rx.is_match(chr),
                        None => c.chr.as_deref().unwrap_or_default() == chr,
                    };
                    if matches {
                        found.push(c);
                        accept = !c.reject;
                    }
                }
                dbg_group!(cx, "chrfilter", chr, "rx", isrx, "accept", accept);
            }
            if !accept {
                chrs_ordered.push(format!("-{chr}"));
            } else if found.is_empty() {
                chrs_ordered.push(chr.to_string());
            } else {
                for c in found.iter().filter(|c| !c.reject) {
                    let mut record = c.chr.clone().unwrap_or_default();
                    if let Some(tag) = &c.tag {
                        record += &format!("[{tag}]");
                    }
                    if let Some(runlist) = c.runlist.as_ref().filter(|r| V::from(*r).truthy()) {
                        record += &format!(":{runlist}");
                    }
                    chrs_ordered.push(record);
                }
            }
        }
        conf.set("chromosomes", chrs_ordered.join(";"));
    }
    let chromosomes = conf.get("chromosomes").str();
    let breaks = conf.get("chromosomes_breaks").str();
    dbg_group!(
        cx,
        "chrfilter",
        "effective 'chromosomes' parameter",
        &chromosomes
    );

    let mut chrs: Vec<V> = Vec::new();
    let mut seen: HashSet<SmolStr> = HashSet::new();
    // Accepting a regular expression again adds nothing.
    let mut seen_rx: HashSet<&str> = HashSet::new();
    let units = conf.get("chromosomes_units");
    for isrx in [true, false] {
        for (string, accept_default) in [(&chromosomes, true), (&breaks, false)] {
            for chrstring in split_records(string) {
                let record = parse_chromosomes_record(cx, chrstring)?;
                let chr = record.chr.as_deref().unwrap_or_default();
                let tag = record.tag.as_deref().unwrap_or_default();
                if chr.is_empty() {
                    let args = [chrstring.into()];
                    return Err(fatal_error(cx, "ideogram", "unparsable_def", &args));
                }
                if isrx != record.rx.is_some() {
                    continue;
                }
                let accept = accept_default && !record.reject;
                if isrx && accept && !seen_rx.insert(chrstring) {
                    continue;
                }
                if isrx && !tag.is_empty() {
                    let args = [chrstring.into(), tag.into()];
                    return Err(fatal_error(cx, "ideogram", "regex_tag", &args));
                }

                let mut chrs_to_store: Vec<SmolStr> = Vec::new();
                let mut store = |c: &SmolStr| {
                    if !(accept && seen.contains(&make_key(c, tag))) {
                        chrs_to_store.push(c.clone());
                        seen.insert(make_key(c, tag));
                        seen.insert(make_key(c, ""));
                    }
                };
                if let Some(rx) = &record.rx {
                    chrs_in_k_native_sort
                        .iter()
                        .filter(|c| rx.is_match(c))
                        .for_each(&mut store);
                } else if karyotype.path(&[chr, "chr"]).defined() {
                    store(&chr.into());
                } else {
                    let args = [chrstring.into(), chr.into()];
                    return Err(fatal_error(cx, "ideogram", "use_undefined", &args));
                }
                if chrs_to_store.is_empty() {
                    continue;
                }

                // Numbers in the run list are in chromosomes_units.
                let mut runlist = record.runlist.unwrap_or_default();
                if units.truthy() {
                    static NUMBER: LazyLock<Regex> =
                        LazyLock::new(|| Regex::new(r"[.0-9]+").unwrap());
                    let scale = |c: &regex::Captures<'_>| {
                        fmt_num(str_to_num(&c[0]) * units.num()).to_string()
                    };
                    runlist = NUMBER.replace_all(&runlist, scale).into_owned();
                }
                let run_set = if V::from(&runlist).truthy() {
                    let set = IntSpan::from_runlist(&runlist)
                        .map_err(|e| Error::other("malformed_run_list", e))?;
                    Some(remove(&set, set.max()))
                } else {
                    None
                };
                for c in chrs_to_store {
                    dbg_group!(cx, "chrfilter", "parsed chromosome range", &c, &runlist);
                    let entry = karyotype.path(&[&c, "chr"]);
                    let whole = entry.get("set");
                    let mut set = match &run_set {
                        Some(set) => V::set_of(set.clone()),
                        None => whole.clone(),
                    };
                    if !accept && let Some(s) = set.span() {
                        // The ends of a break stay visible.
                        let mut s = match s.min() {
                            Some(min) if min != 0 => remove(&s, Some(min)),
                            _ => (*s).clone(),
                        };
                        s = remove(&s, s.max());
                        set = s.into();
                        if run_set.is_none() {
                            // The set is shared with the karyotype and accepted regions.
                            for region in &chrs {
                                if region.get("set").ptr_eq(&whole) {
                                    region.set("set", &set);
                                }
                            }
                            entry.set("set", &set);
                        }
                    }
                    if accept {
                        chrs.push(V::hash_of([
                            ("chr", (&c).into()),
                            (
                                "tag",
                                if V::from(tag).truthy() {
                                    tag.into()
                                } else {
                                    c.into()
                                },
                            ),
                            ("idx", chrs.len().into()),
                            ("accept", 1.into()),
                            ("set", set.clone()),
                        ]));
                    } else if accept_default {
                        chrs.retain(|r| !r.get("chr").eq_str(&c) && !r.get("tag").eq_str(tag));
                    }
                    let region =
                        entry.path(&["display_region", if accept { "accept" } else { "reject" }]);
                    let region = region.span().unwrap_or_default();
                    let union = region.union(&set.span().unwrap_or_default());
                    entry.set_path(
                        &["display_region", if accept { "accept" } else { "reject" }],
                        union,
                    );
                }
            }
        }
    }
    if chrs.is_empty() {
        return Err(fatal_error(cx, "ideogram", "no_ideograms_to_draw", &[]));
    }
    Ok(chrs)
}
/// `$set->remove($x)`
fn remove(set: &IntSpan, x: Option<i64>) -> IntSpan {
    x.map_or_else(|| set.clone(), |x| set.diff(&IntSpan::from_range(x, x)))
}

fn parse_chromosomes_record(cx: &Ctx, s: &str) -> Result<Record> {
    static NAME: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"([!-])?(.+?)(?:\[([^\[\]]+)\])?$").unwrap());
    let delim = cx.fetch_conf(&["list_field_delim"]).or("[:=]").str();
    let mut fields = split_rx(&*user_rx(&delim)?, s).into_iter();
    let (name, runlist) = (fields.next().unwrap_or_default(), fields.next());
    // conf(...) in the run list was already replaced when the configuration was read.
    let c = NAME.captures(&name);
    let group = |i| c.as_ref()?.get(i).map(|m| m.as_str().to_string());
    let chr = group(2);
    let rx = parse_as_rx(&V::from(chr.clone()))?;
    Ok(Record {
        chr,
        rx,
        reject: group(1).is_some(),
        tag: group(3).filter(|t| t != "0"),
        runlist,
    })
}

/// Whether a data point is on a drawn portion of a chromosome, i.e. any of its coordinates
/// intersects a cover of an ideogram.
pub(crate) fn is_on_ideogram(cx: &Ctx, datum: &V) -> Result<bool> {
    let data = datum.get("data");
    let Some(points) = data.arr_ref() else {
        return Ok(false);
    };
    for point in points.iter() {
        let chr = point.get("chr").str();
        let ideograms = get_ideograms_by_name(cx, &chr);
        if ideograms.is_empty() {
            if !cx.karyotype.get(&chr).truthy() {
                return Err(fatal_error(cx, "ideogram", "no_such_name", &[chr.into()]));
            }
            // Not displayed
            return Ok(false);
        }
        let (start, end) = (point.get("start").num(), point.get("end").num());
        for ideogram in &ideograms {
            let covers = ideogram.get("covers");
            let Some(covers) = covers.arr_ref() else {
                continue;
            };
            for cover in covers.iter() {
                let Some(set) = cover.get("set").span() else {
                    continue;
                };
                let cstart = set.min().unwrap_or(0) as f64;
                let cend = set.max().unwrap_or(0) as f64;
                if !(cstart > end || cend < start) {
                    return Ok(true);
                }
            }
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(chromosomes: &str, breaks: &str, display_default: bool) -> Result<(Ctx, String)> {
        let cx = Ctx::new(Default::default(), false);
        for (i, c) in ["hs1", "hs2", "hs10", "hsX"].into_iter().enumerate() {
            let chr = V::hash_of([
                ("display_order", (3 - i).into()),
                ("sort_idx", i.into()),
                ("set", IntSpan::from_range(0, 100).into()),
            ]);
            cx.karyotype.set_path(&[c, "chr"], chr);
        }
        cx.conf.set("chromosomes", chromosomes);
        cx.conf.set("chromosomes_breaks", breaks);
        cx.conf.set("chromosomes_display_default", display_default);
        cx.conf.set("chromosomes_units", 10);
        let chrs = parse_chromosomes(&cx)?;
        let text = |c: &V| {
            let set = c.get("set").span().unwrap().run_list();
            format!("{}[{}]{set}", c.get("chr").str(), c.get("tag").str())
        };
        let text = chrs.iter().map(text).collect::<Vec<_>>().join(" ");
        Ok((cx, text))
    }
    #[test]
    fn selection() {
        for (chromosomes, default, expected) in [
            (
                "",
                true,
                "hs1[hs1]0-100 hs2[hs2]0-100 hs10[hs10]0-100 hsX[hsX]0-100",
            ),
            (
                "-hs2;hsX:2-5",
                true,
                "hs1[hs1]0-100 hs10[hs10]0-100 hsX[hsX]20-49",
            ),
            ("-/hs/;hs2", true, "hs2[hs2]0-100"),
            (
                "/hs[12]$/;hsX",
                false,
                "hs1[hs1]0-100 hs2[hs2]0-100 hsX[hsX]0-100",
            ),
            ("hs1[a]:0-1.5;hs1[b]:5-)", false, "hs1[a]0-14 hs1[b]50-)"),
            // Without a tag a chromosome is accepted once.
            ("hs1:0-1;hs1:2-3", false, "hs1[hs1]0-9"),
        ] {
            let (_, chrs) = parse(chromosomes, "", default).unwrap();
            assert_eq!(chrs, expected, "{chromosomes}");
        }
    }
    #[test]
    fn breaks() {
        let (cx, _) = parse("hs1", "-hs1:2-3;-hs1:5-6", false).unwrap();
        let region = cx.karyotype.path(&["hs1", "chr", "display_region"]);
        let list = |k| region.get(k).span().unwrap().run_list();
        assert_eq!(
            (list("accept"), list("reject")),
            ("0-100".into(), "21-28,51-58".into())
        );
    }
    #[test]
    fn errors() {
        for (chromosomes, id) in [
            ("", "no_ideograms_to_draw"),
            ("hs7", "use_undefined"),
            ("hs1;;hs2", "unparsable_def"),
            ("/hs1/[a]", "regex_tag"),
            ("/hs(/", "bad_regular_expression"),
            ("hs1:5-2", "malformed_run_list"),
        ] {
            let r = parse(chromosomes, "", false);
            assert_eq!(r.err().map(|e| e.id).as_deref(), Some(id), "{chromosomes}");
        }
    }
}
