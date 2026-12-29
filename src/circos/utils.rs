//! Circos::Utils.
use super::ctx::{Ctx, EMBEDDED};
use super::debug::dbg_group;
use super::error::{Error, Result, fatal_error};
use crate::perl::num::{cmp_num, merge_sort};
use crate::perl::{IntSpan, PHash, Rx, V, num, quotemeta, rx, split_rx};
use regex::Regex;
use smol_str::SmolStr;
use std::cmp::Ordering;
use std::rc::Rc;
use std::sync::LazyLock;

/// Compile a pattern from the configuration.
pub(crate) fn user_rx(pattern: &str) -> Result<Rc<Rx>> {
    rx(pattern).map_err(|e| Error::other("bad_regular_expression", e))
}

/// Perl's `\s` for byte strings.
pub(crate) fn is_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0b' | '\x0c')
}

/// A scalar holding `s`. Plain decimals that a number would be printed as are stored as numbers,
/// which cannot be told apart but saves parsing them at each use.
pub(crate) fn scalar(s: &str) -> V {
    let u = s.strip_prefix('-').unwrap_or(s);
    let (int, frac) = u.split_once('.').map_or((u, None), |(i, f)| (i, Some(f)));
    let digits = |x: &str| !x.is_empty() && x.bytes().all(|b| b.is_ascii_digit());
    let canonical = u.len() <= 15
        && digits(int)
        && (int == "0" || !int.starts_with('0'))
        && match frac {
            None => s != "-0",
            Some(f) => digits(f) && !f.ends_with('0') && !(int == "0" && f.starts_with("0000")),
        };
    match s.parse::<f64>() {
        Ok(n) if canonical => V::Num(n),
        _ => V::from(s),
    }
}

pub(crate) fn strip_quotes(s: &str) -> String {
    let s = s.strip_prefix(['\'', '"']).unwrap_or(s);
    s.strip_suffix(['\'', '"']).unwrap_or(s).to_string()
}
/// `make_list($x)`: elements of an array, `[x]` for a true scalar, `[]` otherwise.
pub(crate) fn make_list(obj: &V) -> Vec<V> {
    if !obj.truthy() {
        Vec::new()
    } else if obj.is_arr() {
        obj.list()
    } else {
        vec![obj.clone()]
    }
}
pub(crate) fn remap(
    cx: &Ctx,
    value: f64,
    min: f64,
    max: f64,
    remap_min: f64,
    remap_max: f64,
) -> Result<f64> {
    if value <= min {
        return Ok(remap_min);
    }
    if value >= max {
        return Ok(remap_max);
    }
    if min == max {
        if remap_min == remap_max {
            return Ok(remap_min);
        }
        let args = [min, max, remap_min, remap_max].map(V::from);
        return Err(fatal_error(cx, "function", "remap_min_max", &args));
    }
    let f = (value - min) / (max - min);
    Ok(remap_min + f * (remap_max - remap_min))
}
/// Elements matching `rx`, sorted by its capture buffers; `rev(rx)` reverses the order.
pub(crate) fn sample_list(_cx: &Ctx, rx: &str, list: &[V]) -> Result<Vec<V>> {
    static REV: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"rev\((.+)\)").unwrap());
    let rev = REV.captures(rx).and_then(|c| c.get(1));
    let pattern = user_rx(&format!("^{}$", rev.map_or(rx, |m| m.as_str())))?;
    let mut matches: Vec<(V, Vec<String>)> = Vec::new();
    for item in list {
        if let Some(c) = pattern.captures(&item.str()) {
            let captures = c.into_iter().skip(1).map(Option::unwrap_or_default);
            matches.push((item.clone(), captures.collect()));
        }
    }
    // Numbers and text mix into an order that is not transitive, which `sort_by` rejects.
    let matches = merge_sort(matches, |a, b| {
        Ok::<_, Error>(compare_strs(&a.1, &b.1).is_le())
    })?;
    let mut result: Vec<V> = matches.into_iter().map(|m| m.0).collect();
    if rev.is_some() {
        result.reverse();
    }
    Ok(result)
}
/// Regex between slashes in `/.../`, if `rx` has that form.
pub(crate) fn parse_as_rx(rx: &V) -> Result<Option<Rc<Rx>>> {
    static SLASHED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*-?/(.+)/\s*$").unwrap());
    if !matches!(rx, V::Str(_)) {
        return Ok(None);
    }
    match SLASHED.captures(&rx.str()).and_then(|c| c.get(1)) {
        Some(m) => user_rx(m.as_str()).map(Some),
        None => Ok(None),
    }
}
pub(crate) fn compare_strs(a: &[String], b: &[String]) -> Ordering {
    a.iter()
        .zip(b)
        .map(|(x, y)| compare_str(x, y))
        .find(|o| o.is_ne())
        .unwrap_or(Ordering::Equal)
}
pub(crate) fn compare_str(a: &str, b: &str) -> Ordering {
    // `$RE{num}{real}` unanchored: true for anything with a digit.
    let numeric = |s: &str| s.bytes().any(|c| c.is_ascii_digit());
    if numeric(a) && numeric(b) {
        let value = |s: &str| V::from(s.trim_start_matches('0')).num();
        cmp_num(value(a), value(b))
    } else {
        a.cmp(b)
    }
}
pub(crate) fn put_between(x: f64, min: f64, max: f64) -> f64 {
    if x < min {
        min
    } else if x > max {
        max
    } else {
        x
    }
}
/// `$x =~ /^$RE{num}{real}$/`
pub(crate) fn is_real(s: &str) -> bool {
    let b = s.as_bytes();
    let digits = |mut i: usize| {
        while b.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
        i
    };
    let start = usize::from(matches!(b.first(), Some(b'+' | b'-')));
    let mut i = digits(start);
    let mut n = i - start;
    if b.get(i) == Some(&b'.') {
        let end = digits(i + 1);
        n += end - (i + 1);
        i = end;
    }
    if n == 0 {
        return false;
    }
    if matches!(b.get(i), Some(b'e' | b'E')) {
        let s = i + 1 + usize::from(matches!(b.get(i + 1), Some(b'+' | b'-')));
        let end = digits(s);
        if end == s {
            return false;
        }
        i = end;
    }
    i == b.len()
}
/// `is_number($x,$rxtype,$strict,$min,$max)`; rxtype is "real" or "int".
pub(crate) fn is_number(
    cx: &Ctx,
    x: &V,
    rxtype: &str,
    strict: bool,
    min: Option<f64>,
    max: Option<f64>,
) -> Result<bool> {
    if !x.defined() {
        return Ok(false);
    }
    let s = x.str();
    let pass = match rxtype {
        "real" => is_real(&s),
        "int" => {
            let d = s.strip_prefix(['+', '-']).unwrap_or(&s);
            !d.is_empty() && d.bytes().all(|c| c.is_ascii_digit())
        }
        _ => {
            let args = [s.into(), rxtype.into(), "".into()];
            return Err(fatal_error(cx, "parsedata", "no_such_re", &args));
        }
    };
    if !pass {
        if strict {
            let args = [s.into(), rxtype.into()];
            return Err(fatal_error(cx, "parsedata", "bad_number", &args));
        }
        return Ok(false);
    }
    let n = x.num();
    if min.is_some_and(|m| n < m) || max.is_some_and(|m| n > m) {
        if strict {
            let args = [
                s.into(),
                rxtype.into(),
                V::from(min).dor("("),
                V::from(max).dor(")"),
            ];
            return Err(fatal_error(cx, "parsedata", "bad_number_range", &args));
        }
        return Ok(false);
    }
    Ok(true)
}
pub(crate) fn is_blank(s: &str) -> bool {
    s.chars().all(is_space)
}
pub(crate) fn is_comment(s: &str) -> bool {
    s.trim_start_matches(is_space).starts_with('#')
}

/// The hashes searched for a parameter: `{param}` and then the structure itself, for each entry
/// of `path` or, if that is a list, for each of its elements. Stops when `f` returns `Some`.
fn seek<T>(path: &[V], mut f: impl FnMut(&PHash) -> Option<T>) -> Option<T> {
    let mut in_hash = |v: &V| -> Option<T> {
        let V::Hash(h) = v else { return None };
        let h = h.borrow();
        if let Some(V::Hash(param)) = h.get("param")
            && let Some(r) = f(&param.borrow())
        {
            return Some(r);
        }
        f(&h)
    };
    for s in path {
        let found = match s {
            V::Arr(a) => a.borrow().iter().find_map(&mut in_hash),
            _ => in_hash(s),
        };
        if found.is_some() {
            return found;
        }
    }
    None
}
/// `seek_parameter($name, @path)`. `name` may be `a|b`. An existing but undefined key ends the
/// search (as upstream). Path entries that are neither hash nor array are ignored.
pub(crate) fn seek_parameter(name: &str, path: &[V]) -> V {
    if name.contains('*') {
        return seek_parameter_glob(name, None, path);
    }
    name.split('|')
        .find_map(|n| seek(path, |h| h.get(n).cloned()))
        .unwrap_or_default()
}

/// The text of a pattern such as `^svg.*` that only tests for a literal prefix.
fn literal_prefix(pattern: &str) -> Option<&str> {
    let p = pattern.strip_prefix('^')?;
    let p = p.strip_suffix(".*").unwrap_or(p);
    p.bytes()
        .all(|c| c.is_ascii_alphanumeric() || c == b'_')
        .then_some(p)
}
/// `seek_parameter_glob($name_rx, $rewrite_rx, @path)`: hash of matching parameters.
pub(crate) fn seek_parameter_glob(name_rx: &str, strip_rx: Option<&str>, path: &[V]) -> V {
    let mut names: Vec<SmolStr> = Vec::new();
    let mut add = |k: &SmolStr| {
        if !names.contains(k) {
            names.push(k.clone());
        }
    };
    if let Some(prefix) = literal_prefix(name_rx) {
        // Called for every drawn element, nearly always without any match.
        seek(path, |h| -> Option<()> {
            let from = (
                std::ops::Bound::Included(prefix),
                std::ops::Bound::Unbounded,
            );
            h.range::<str, _>(from)
                .take_while(|(k, _)| k.starts_with(prefix))
                .filter(|(_, v)| v.defined())
                .for_each(|(k, _)| add(k));
            None
        });
    } else {
        let targets: Vec<_> = name_rx.split('|').filter_map(|p| rx(p).ok()).collect();
        for k in list_parameters(path) {
            if targets.iter().any(|t| t.is_match(&k)) {
                add(&k);
            }
        }
    }
    let params = V::hash();
    for name in names {
        let value = seek_parameter(&name, path);
        if value.defined() {
            let key = match strip_rx {
                Some(p) => match literal_prefix(p).filter(|_| !p.ends_with(".*")) {
                    Some(prefix) => SmolStr::new(name.strip_prefix(prefix).unwrap_or(&name)),
                    None => {
                        rx(p).map_or(name.clone(), |r| r.replace_literal(&name, "", false).into())
                    }
                },
                None => name,
            };
            params.set(key, value);
        }
    }
    params
}
pub(crate) fn exists_parameter(name: &str, path: &[V]) -> bool {
    name.split('|')
        .any(|n| seek(path, |h| h.contains_key(n).then_some(())).is_some())
}
/// Names of all defined parameters, without duplicates.
pub(crate) fn list_parameters(path: &[V]) -> Vec<SmolStr> {
    let mut seen = std::collections::HashSet::new();
    let mut params = Vec::new();
    seek(path, |h| -> Option<()> {
        for (k, v) in h {
            if v.defined() && seen.insert(k.clone()) {
                params.push(k.clone());
            }
        }
        None
    });
    params
}
pub(crate) fn is_hidden(path: &[V]) -> bool {
    defined_and_zero(&seek_parameter("show", path))
}
/// `b,c` of `file,b,c`
pub(crate) fn get_file_annotation(file: &str) -> String {
    let (_, annot) = file.split_once(',').unwrap_or((file, ""));
    annot.trim_end_matches(',').to_string()
}

/// `File::Spec->catfile`
fn catfile(parts: &[&str]) -> String {
    let joined = parts.join("/");
    let absolute = joined.starts_with('/');
    let mut out: Vec<&str> = Vec::new();
    for p in joined.split('/') {
        if p.is_empty() || p == "." || (p == ".." && absolute && out.is_empty()) {
            continue;
        }
        out.push(p);
    }
    let path = out.join("/");
    if absolute { format!("/{path}") } else { path }
}
/// (file name without annotation, directories to search)
fn locate_file_path(cx: &Ctx, file: &str, name: &str) -> (String, Vec<String>) {
    static BRACKETS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\(.+?\)$").unwrap());
    let file = file.split(',').next().unwrap_or_default();
    let file = BRACKETS.replace(file, "").into_owned();
    dbg_group!(cx, "io", "locating file", &file, "role", name);
    if std::path::Path::new(&file).is_absolute() || file.starts_with(EMBEDDED) {
        return (file, vec![String::new()]);
    }
    let mut path: Vec<String> = Vec::new();
    let data_path = cx.fetch_conf(&["data_path"]);
    if data_path.truthy() {
        path.extend(data_path.str().split(',').map(str::to_string));
    }
    let cwd = std::env::current_dir().map(|p| p.to_string_lossy().into_owned());
    let configdir = cx.fetch_conf(&["configdir"]).str().to_string();
    let dir_1 = [cwd.unwrap_or_default(), configdir]
        .into_iter()
        .chain(cx.realbin())
        .filter(|d| !d.is_empty() && d != "0");
    for d1 in dir_1 {
        for d2 in [".", "..", "../..", "../../.."] {
            for d3 in [".", "etc", "data"] {
                path.push(catfile(&[&d1, d2, d3]));
            }
        }
    }
    (file, path)
}
fn search_file(cx: &Ctx, file: &str, path: &[String]) -> Result<Option<String>> {
    if cx.files.contains_key(file) {
        return Ok(Some(file.to_string()));
    }
    for p in path {
        let file_path = if p.is_empty() {
            file.to_string()
        } else {
            catfile(&[p, file])
        };
        dbg_group!(cx, "io", format!("trying {file_path}"));
        if cx.file_exists(&file_path) {
            let on_disk = !cx.files.contains_key(&file_path) && !file_path.starts_with(EMBEDDED);
            // Opening a named pipe twice would lose its writer.
            if on_disk
                && std::path::Path::new(&file_path).is_file()
                && let Err(e) = std::fs::File::open(&file_path)
            {
                let args = [file.into(), "with locate_file".into(), e.to_string().into()];
                return Err(fatal_error(cx, "io", "cannot_read", &args));
            }
            dbg_group!(cx, "io", format!("{file} found in {file_path}"));
            return Ok(Some(file_path));
        }
    }
    Ok(None)
}
/// `locate_file(file, name, return_undef=>1)`: `Ok(None)` if not found. Searches `cx.files`, the
/// disk and finally the embedded assets.
pub(crate) fn locate_file_opt(cx: &Ctx, file: &str, name: &str) -> Result<Option<String>> {
    let (file, path) = locate_file_path(cx, file, name);
    search_file(cx, &file, &path)
}
/// `locate_file(file, name)`: missing file is an error.
pub(crate) fn locate_file(cx: &Ctx, file: &str, name: &str) -> Result<String> {
    let (file, path) = locate_file_path(cx, file, name);
    search_file(cx, &file, &path)?.ok_or_else(|| {
        let dirs: Vec<String> = path.iter().map(|p| format!(" {p}")).collect();
        fatal_error(
            cx,
            "io",
            "cannot_find",
            &[file.into(), dirs.join("\n").into()],
        )
    })
}
/// Commas are inserted in the integer part of `1234.5`, or at the end of a string without `.`.
pub(crate) fn add_thousands_separator(s: &str) -> String {
    let b = s.as_bytes();
    let dot = s.contains('.');
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    // End of the current run of digits, if the run is to be split.
    let mut run_end = None;
    for (i, c) in s.char_indices() {
        if !c.is_ascii_digit() {
            run_end = None;
        } else if i == 0 || !b[i - 1].is_ascii_digit() {
            let end = i + b[i..].iter().take_while(|c| c.is_ascii_digit()).count();
            run_end = Some(end).filter(|&e| {
                if dot {
                    b.get(e) == Some(&b'.')
                } else {
                    e == b.len()
                }
            });
        } else if run_end.is_some_and(|e| (e - i) % 3 == 0) {
            out.push(',');
        }
        out.push(c);
    }
    out
}
pub(crate) fn not_defined_or_one(x: &V) -> bool {
    !x.defined() || x.truthy()
}
pub(crate) fn defined_and_zero(x: &V) -> bool {
    x.defined() && !x.truthy()
}
pub(crate) fn match_string(s: &V, x: &str) -> bool {
    s.defined() && s.eq_str(x)
}
/// Distance between the spans `[x1,y1]` and `[x2,y2]`; negative if they overlap.
pub(crate) fn span_distance(x1: f64, y1: f64, x2: f64, y2: f64) -> f64 {
    let (mut x1, mut y1) = if x1 > y1 { (y1, x1) } else { (x1, y1) };
    let (mut x2, mut y2) = if x2 > y2 { (y2, x2) } else { (x2, y2) };
    if x1 > x2 {
        (x1, y1, x2, y2) = (x2, y2, x1, y1);
    }
    let _ = x1;
    if x2 >= y1 {
        x2 - y1
    } else if y2 >= y1 {
        -(y1 - x2)
    } else {
        -(y2 - x2)
    }
}
/// `make_set($x,$y,%args)`; `norev` rejects x>y.
pub(crate) fn make_set(cx: &Ctx, x: &V, y: &V, norev: bool) -> Result<IntSpan> {
    if !x.defined() {
        return Ok(IntSpan::new());
    }
    let malformed = || {
        let args = [x.clone(), y.clone()];
        fatal_error(cx, "data", "malformed_span", &args)
    };
    let a = x.num();
    let b = y.opt_num().unwrap_or(a);
    if a > b && norev {
        return Err(malformed());
    }
    // From 1e15 on Perl would print the rounded value with an exponent, which is no run list.
    let bound = |n: f64| {
        let n = num::round(n);
        if n.abs() < 1e15 {
            Ok(n as i64)
        } else {
            Err(malformed())
        }
    };
    let (a, b) = (bound(a)?, bound(b)?);
    Ok(IntSpan::from_range(a.min(b), a.max(b)))
}
pub(crate) fn hide(path: &[V]) -> bool {
    defined_and_zero(&seek_parameter("show|use", path)) || seek_parameter("hide", path).truthy()
}
pub(crate) fn show(path: &[V]) -> bool {
    !hide(path)
}
pub(crate) fn use_set(path: &[V]) -> bool {
    not_defined_or_one(&seek_parameter("use", path))
}
pub(crate) fn get_hash_leaf(cx: &Ctx, hash: &V, path: &[&str]) -> Result<V> {
    let mut leaf = hash.clone();
    for &key in path {
        if !leaf.exists(key) {
            return Err(fatal_error(cx, "system", "hash_leaf_undef", &[key.into()]));
        }
        leaf = leaf.get(key);
    }
    Ok(leaf)
}

/// Parse a CSV list, respecting brackets and `,` in values:
/// `var1=a,var2=rgb(a,b,c),var3=a,b,var4=c`. The brackets are dropped.
fn parse_csv(cx: &Ctx, s: &str) -> Result<Vec<String>> {
    let delim = cx.fetch_conf(&["options_record_delim"]).or(",").str();
    let assign = cx.fetch_conf(&["options_field_delim"]).or("=").str();
    let delim_rx = user_rx(&format!("(?i){delim}"))?;
    let leading_delim = user_rx(&format!("^{delim}"))?;
    let assign_rx = user_rx(&format!("(?i){assign}"))?;
    let bad = |level: i64| fatal_error(cx, "parsedata", "bad_csv", &[s.into(), level.into()]);

    let mut params: Vec<String> = Vec::new();
    let mut buffer = String::new();
    let mut paren_level = 0i64;
    let mut utf8 = [0u8; 4];
    for elem in s.chars() {
        if elem == '(' {
            paren_level += 1;
        } else if elem == ')' {
            paren_level -= 1;
        } else if !(if delim == "[,;]" {
            matches!(elem, ',' | ';')
        } else {
            delim_rx.is_match(elem.encode_utf8(&mut utf8))
        }) {
            buffer.push(elem);
        } else {
            let assigned = assign_rx.is_match(&buffer);
            if paren_level == 0 && assigned {
                params.push(leading_delim.replace_literal(&buffer, "", false));
                buffer.clear();
            } else if !assigned {
                // Another element of the previous value.
                params
                    .last_mut()
                    .ok_or_else(|| bad(paren_level))?
                    .push_str(&buffer);
                buffer.clear();
            }
            buffer.push(elem);
        }
    }
    if !buffer.is_empty() {
        if assign_rx.is_match(&buffer) {
            let last = leading_delim.replace_literal(&buffer, "", false);
            if !last.is_empty() {
                params.push(last);
            }
        } else {
            params
                .last_mut()
                .ok_or_else(|| bad(paren_level))?
                .push_str(&buffer);
        }
    }
    if paren_level != 0 {
        return Err(bad(paren_level));
    }
    Ok(params)
}
/// `parse_options("a=1,b=2")`: a hash.
pub(crate) fn parse_options(cx: &Ctx, s: &str) -> Result<V> {
    let options = V::hash();
    if s.is_empty() || s == "0" {
        return Ok(options);
    }
    let add = |pair: &str| match pair.split_once('=') {
        Some((k, v)) if !k.is_empty() && !v.is_empty() => {
            options.set(k, scalar(v));
            Ok(())
        }
        _ => Err(fatal_error(cx, "parsedata", "bad_options", &[pair.into()])),
    };
    // `/,[^=]*,/`: a value containing commas.
    let mut fields = s.split(',').skip(1).peekable();
    let mut list_value = false;
    while let Some(f) = fields.next() {
        list_value |= fields.peek().is_some() && !f.contains('=');
    }
    if list_value || s.contains(['(', ')']) {
        for pair in parse_csv(cx, s)? {
            add(&pair)?;
        }
    } else {
        let s = s.trim_end_matches(',');
        for pair in s.split(',').filter(|_| !s.is_empty()) {
            add(pair)?;
        }
    }
    Ok(options)
}
pub(crate) fn log10(x: f64) -> Option<f64> {
    (x > 0.0).then(|| x.ln() / 10f64.ln())
}

/// Splits lines of data files into fields, as set by `file_delim` and `file_delim_collapse`.
pub(crate) enum FieldSplit {
    /// `split` without arguments, ignoring leading space
    Words,
    /// `\s+`
    Spaces,
    /// One character
    Char(char),
    Rx(Rc<Rx>),
}
impl FieldSplit {
    pub fn new(cx: &Ctx) -> Result<Self> {
        let delim = cx.fetch_conf(&["file_delim"]);
        if !delim.truthy() {
            return Ok(Self::Words);
        }
        let delim = delim.str();
        if cx.fetch_conf(&["file_delim_collapse"]).truthy() {
            return Ok(if delim == "\\s" {
                Self::Spaces
            } else {
                Self::Rx(user_rx(&format!("{delim}+"))?)
            });
        }
        let mut chars = delim.chars();
        Ok(match (delim.as_str(), chars.next(), chars.next()) {
            ("\\t", ..) => Self::Char('\t'),
            (_, Some(c), None) if quotemeta(&delim) == delim || ",;: ".contains(c) => Self::Char(c),
            _ => Self::Rx(user_rx(&delim)?),
        })
    }
    /// Put the fields of `line` in `out`.
    pub fn split<'a>(&self, line: &'a str, out: &mut Vec<std::borrow::Cow<'a, str>>) {
        out.clear();
        match self {
            Self::Words => out.extend(
                line.split(is_space)
                    .filter(|f| !f.is_empty())
                    .map(Into::into),
            ),
            Self::Spaces => {
                if line.starts_with(is_space) {
                    out.push("".into());
                }
                out.extend(
                    line.split(is_space)
                        .filter(|f| !f.is_empty())
                        .map(Into::into),
                );
            }
            Self::Char(c) => out.extend(line.split(*c).map(Into::into)),
            Self::Rx(r) => out.extend(split_rx(r, line).into_iter().map(Into::into)),
        }
        while out.last().is_some_and(|f| f.is_empty()) {
            out.pop();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn cx() -> Ctx {
        let cx = Ctx::new(Default::default(), false);
        cx.conf.set("options_record_delim", "[,;]");
        cx.conf.set("options_field_delim", "=");
        cx
    }
    #[test]
    fn options() {
        let cx = cx();
        for (s, expected) in [
            ("a=1,b=2", r#"{"a": 1, "b": 2}"#),
            ("color=(255,0,0),x=1", r#"{"color": "255,0,0", "x": 1}"#),
            ("a=1,2,3,b=5", r#"{"a": "1,2,3", "b": 5}"#),
            (
                "fill_color=rgb(1,2),c=3",
                r#"{"c": 3, "fill_color": "rgb1,2"}"#,
            ),
            ("a=1,,b=2", r#"{"a": "1,", "b": 2}"#),
            ("a=1;b=2", r#"{"a": "1;b=2"}"#),
            ("a=b=c", r#"{"a": "b=c"}"#),
            (",", "{}"),
        ] {
            let o = parse_options(&cx, s).unwrap();
            assert_eq!(format!("{o:?}"), expected, "{s}");
        }
        for (s, id) in [
            ("a", "bad_options"),
            ("=1", "bad_options"),
            ("a=(1,b=2", "bad_csv"),
            ("x,a=1,2,b=3", "bad_csv"),
        ] {
            assert_eq!(parse_options(&cx, s).unwrap_err().id, id, "{s}");
        }
    }
    #[test]
    fn scalars_keep_their_text() {
        for s in [
            "1",
            "-1",
            "0",
            "-0",
            "007",
            "1.50",
            "0.25",
            "0.0001",
            "0.00001",
            "1e5",
            "1.",
            ".5",
            "123456789012345",
            "9007199254740993",
            "",
            "x",
            "-",
            "0.1234567890123456",
        ] {
            assert_eq!(scalar(s).str(), s);
            assert_eq!(scalar(s).truthy(), V::from(s).truthy());
        }
    }
    #[test]
    fn numbers() {
        let cx = cx();
        for (s, real, int) in [
            ("5", true, true),
            ("-5", true, true),
            ("5.", true, false),
            ("+.5", true, false),
            ("1E+5", true, false),
            ("..", false, false),
            ("5e", false, false),
            ("1,000", false, false),
        ] {
            let test = |t| is_number(&cx, &s.into(), t, false, None, None).unwrap();
            assert_eq!((test("real"), test("int")), (real, int), "{s}");
        }
        for (s, expected) in [
            ("1", "1"),
            ("-1234.5678", "-1,234.5678"),
            ("1234567.12345", "1,234,567.12345"),
            ("abc1234", "abc1,234"),
            ("1234p", "1234p"),
            ("12.3456.7", "12.3,456.7"),
        ] {
            assert_eq!(add_thousands_separator(s), expected);
        }
    }
    #[test]
    fn spans() {
        let cx = cx();
        let set = |x: V, y: V| make_set(&cx, &x, &y, false).unwrap().run_list();
        assert_eq!(set(5.into(), 1.into()), "1-5");
        assert_eq!(set(2.5.into(), 7.4.into()), "3-7");
        assert_eq!(set(5.into(), V::Undef), "5");
        assert_eq!(set(V::Undef, 5.into()), "-");
        assert!(make_set(&cx, &5.into(), &1.into(), true).is_err());
        assert!(make_set(&cx, &1e15.into(), &2e15.into(), false).is_err());
        assert_eq!(span_distance(1.0, 5.0, 3.0, 8.0), -2.0);
        assert_eq!(span_distance(9.0, 7.0, 1.0, 5.0), 2.0);
        assert_eq!(span_distance(9.0, 7.0, 1.0, 20.0), -2.0);
    }
    #[test]
    fn samples() {
        let cx = cx();
        let list = [
            "blues-9-1",
            "blues-9-10",
            "blues-9-2",
            "reds-9-3",
            "reds-3-1",
        ]
        .map(V::from);
        let sample = |rx| {
            let r = sample_list(&cx, rx, &list).unwrap();
            r.iter()
                .map(|v| v.str().to_string())
                .collect::<Vec<_>>()
                .join(" ")
        };
        assert_eq!(sample(r"blues-9-(\d+)"), "blues-9-1 blues-9-2 blues-9-10");
        assert_eq!(
            sample(r"rev(blues-9-(\d+))"),
            "blues-9-10 blues-9-2 blues-9-1"
        );
        assert_eq!(
            sample(r"(\w+)-(\d)-(\d+)"),
            "blues-9-1 blues-9-2 blues-9-10 reds-3-1 reds-9-3"
        );
        assert!(sample_list(&cx, "(", &list).is_err());
        assert_eq!(compare_str("010", "9"), Ordering::Greater);
        assert_eq!(compare_str("chr2", "x"), Ordering::Less);
    }
    #[test]
    fn parameters() {
        let param = V::hash_of([
            ("x", 2.into()),
            ("y", 3.into()),
            ("svgclass", "k".into()),
            ("svgid", V::Undef),
        ]);
        let d = V::hash_of([
            ("x", 1.into()),
            ("u", V::Undef),
            ("param", param),
            ("svgid", "i".into()),
        ]);
        let e = V::arr(vec![
            V::hash_of([("a", 1.into())]),
            V::hash_of([("param", V::hash_of([("z", 5.into())]))]),
        ]);
        let path = [d.clone(), e];
        assert_eq!(seek_parameter("x", &path).int(), 2);
        assert!(!seek_parameter("u", &[d.clone(), V::hash_of([("u", 1.into())])]).defined());
        assert_eq!(seek_parameter("q|y", &path).int(), 3);
        assert_eq!(seek_parameter("z", &path).int(), 5);
        assert_eq!(seek_parameter("a", &path).int(), 1);
        // The undefined {param}{svgid} hides {svgid}.
        for rx in ["^svg.*", "^svg(.*)"] {
            let g = seek_parameter_glob(rx, Some("^svg"), &path);
            assert_eq!(format!("{g:?}"), r#"{"class": "k"}"#);
        }
        assert!(exists_parameter("u", &path) && !exists_parameter("k", &path));
        let hidden = |k: &str, v: i32| hide(&[V::hash_of([(k, v.into())])]);
        assert!(hidden("show", 0) && hidden("hide", 1) && hidden("use", 0) && !hidden("show", 1));
    }
    #[test]
    fn files() {
        let files = [("my.txt".to_string(), std::sync::Arc::from(&b"x"[..]))];
        let cx = Ctx::new(files.into(), false);
        assert_eq!(locate_file(&cx, "my.txt,a,b", "").unwrap(), "my.txt");
        let k = locate_file(&cx, "data/karyotype/karyotype.human.txt", "").unwrap();
        assert!(cx.file_exists(&k));
        assert!(locate_file_opt(&cx, "no/such.txt", "").unwrap().is_none());
        assert_eq!(
            locate_file(&cx, "no/such.txt", "").unwrap_err().id,
            "cannot_find"
        );
        assert_eq!(catfile(&["/a/b", ".", "../etc", "x//y"]), "/a/b/../etc/x/y");
        assert_eq!(get_file_annotation("a,b,c"), "b,c");
    }
}
