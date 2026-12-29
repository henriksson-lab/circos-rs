//! Circos::Expression.
use super::ctx::Ctx;
use super::debug::dbg_group;
use super::error::{Error, Result, fatal_error};
use super::layout::get_ideograms_by_name;
use super::utils::{seek_parameter, span_distance};
use crate::perl::eval::{BREAK, eval};
use crate::perl::num::round;
use crate::perl::{V, rx, rxi, sprintf, str_to_num};
use regex::Regex;
use smol_str::SmolStr;
use std::borrow::Cow;
use std::sync::LazyLock;

/// Limit on substitutions within one expression, besides those that it had at first; values that
/// refer to each other would otherwise never settle.
const MAX_STEPS: usize = 1000;
/// Limit on the length of an expression after substitution, besides 8 times its original length.
const MAX_LEN: usize = 1 << 16;

/// Characters standing in for text of substituted values until the expression is evaluated, so
/// that a label such as `region (12kb)` is not taken for a function call or a size. `BREAK` within
/// a value or after it has no meaning of its own.
const VALUE_PAREN: char = '\u{1}';

/// `format_condition`: expand 10kb/5Mb style suffixes.
pub(crate) fn format_condition(condition: &str) -> String {
    format_condition_cow(condition).into_owned()
}
fn format_condition_cow(condition: &str) -> Cow<'_, str> {
    static RX: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)([0-9.]+)([kmg])b|([0-9]+)bp").unwrap());
    RX.replace_all(condition, |c: &regex::Captures| {
        let Some(n) = c.get(1) else {
            return c[3].to_string();
        };
        let mult = match &c[2] {
            "k" | "K" => 1e3,
            "m" | "M" => 1e6,
            _ => 1e9,
        };
        sprintf("%d", &[V::Num(str_to_num(n.as_str()) * mult)])
    })
}

/// `eval_expression($datum,$expr,$param_path,-force_eval=>..)`
pub(crate) fn eval_expression(
    cx: &Ctx,
    datum: &V,
    expr: &V,
    param_path: &[V],
    force_eval: bool,
) -> Result<V> {
    eval_expression_with(cx, datum, expr, param_path, force_eval, false)
}
/// `eval_expression(..., -noquote=>1)`: strings are substituted without quotes.
pub(crate) fn eval_expression_noquote(cx: &Ctx, datum: &V, expr: &V) -> Result<V> {
    eval_expression_with(cx, datum, expr, &[], false, true)
}
fn eval_expression_with(
    cx: &Ctx,
    datum: &V,
    expr: &V,
    param_path: &[V],
    force_eval: bool,
    noquote: bool,
) -> Result<V> {
    if !matches!(expr, V::Str(_)) {
        return Ok(expr.clone());
    }
    let auto_eval = cx.conf.get("auto_eval").truthy();
    let mut expr = expr.clone();
    // A parameter may hold an expression that holds an expression ...
    for _ in 0..20 {
        let text = expr.str();
        let to_eval = force_eval || auto_eval || text.starts_with("eval(");
        if !to_eval && !text.contains('(') && !text.contains('_') || is_plain_integer(&text) {
            return Ok(expr);
        }
        let parsed = parse_expression(cx, datum, &text, param_path, to_eval, noquote)?;
        if parsed != text.as_str() {
            dbg_group!(
                cx,
                "parse",
                "expression",
                &text,
                "->",
                &*restore_value(&parsed)
            );
        }
        let for_eval = match eval_argument(&parsed) {
            Some(arg) => arg,
            None if force_eval || auto_eval => &parsed,
            None => return Ok((&*restore_value(&parsed)).into()),
        };
        let code = format_condition_cow(for_eval);
        match eval(&code.replace(VALUE_PAREN, "("), &mut || cx.rand()) {
            Ok(v) => {
                dbg_group!(cx, "eval", "expression", &*restore_value(&parsed), "->", &v);
                expr = v;
            }
            // Not Perl code: plain text such as a color name.
            Err(e) if auto_eval || e.to_ascii_lowercase().contains("bareword") => {
                return Ok((&*restore_value(&parsed)).into());
            }
            Err(e) => {
                return Err(fatal_error(
                    cx,
                    "rules",
                    "parse_error",
                    &[text.into(), e.into()],
                ));
            }
        }
        if !matches!(&expr, V::Str(s) if s.starts_with("eval(")) {
            return Ok(expr);
        }
    }
    Err(endless(&expr.str()))
}
fn endless(expr: &str) -> Error {
    Error::other(
        "endless_expression",
        format!("The expression [{expr}] refers to itself or could not be resolved."),
    )
}
fn is_plain_integer(s: &str) -> bool {
    !s.is_empty()
        && s.len() < 16
        && s.bytes().all(|c| c.is_ascii_digit())
        && (s.len() == 1 || !s.starts_with('0'))
}
/// Text within `eval(...)` if that is the whole expression.
fn eval_argument(s: &str) -> Option<&str> {
    s.strip_prefix("eval(")?.trim_end().strip_suffix(')')
}
fn restore_value(s: &str) -> Cow<'_, str> {
    if s.contains([VALUE_PAREN, BREAK]) {
        s.replace(VALUE_PAREN, "(").replace(BREAK, "").into()
    } else {
        s.into()
    }
}

/// Replace `var(X)` (and `_X_` with the legacy syntax), then the functions conf, on, within,
/// between, fromto, tofrom, from, to and chrlen. `to_eval`: the result will be evaluated.
fn parse_expression(
    cx: &Ctx,
    datum: &V,
    expr_orig: &str,
    param_path: &[V],
    to_eval: bool,
    noquote: bool,
) -> Result<String> {
    static VAR: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)var\('?([0-9A-Za-z_?|]+)'?\)").unwrap());
    static LEGACY: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)var\('?([0-9A-Za-z_?|]+)'?\)|_([0-9A-Za-z_]+)_").unwrap()
    });
    dbg_group!(cx, "rule", "eval expression", expr_orig);
    let mut expr = expr_orig.to_string();
    let legacy = cx.conf.get("legacy_underline_expression_syntax").truthy();
    let re: &Regex = if legacy { &LEGACY } else { &VAR };
    let mut from = 0;
    let mut steps = 0;
    let calls = expr_orig.bytes().filter(|b| b"(_".contains(b)).count();
    let max_steps = MAX_STEPS + calls;
    let max_len = MAX_LEN + 8 * expr_orig.len();
    while let Some(c) = re.captures_at(&expr, from) {
        let (Some(m), Some(name)) = (c.get(0), c.get(1).or(c.get(2))) else {
            break;
        };
        let (start, end) = (m.start(), m.end());
        if expr[start..]
            .get(4..7)
            .is_some_and(|x| c.get(1).is_some() && x.eq_ignore_ascii_case("var"))
        {
            from = start + 4;
            continue;
        }
        steps += 1;
        if steps > max_steps {
            return Err(endless(expr_orig));
        }
        let mut var = name.as_str().to_string();
        if var == "?" {
            return Err(list_var_options(datum, expr_orig, param_path));
        }
        if !cx.conf.get("case_sensitive_parameter_names").truthy() {
            var.make_ascii_lowercase();
        }
        let root = var.trim_end_matches(|c: char| c.is_ascii_digit());
        let (mut root, num) = if root.contains('|') {
            (var.as_str(), None)
        } else if root.is_empty() {
            // `var(123)`: the first digit is the name
            (&var[..1], var.get(1..).filter(|n| !n.is_empty()))
        } else {
            (root, var.get(root.len()..).filter(|n| !n.is_empty()))
        };
        let mut default = None;
        if let Some((r, d)) = root.rsplit_once('|')
            && !r.is_empty()
            && !d.is_empty()
        {
            (root, default) = (r, Some(d));
        }
        let mut value = fetch_variable(cx, datum, expr_orig, root, num, param_path)?;
        if value.is_undef()
            && let Some(d) = default
        {
            value = d.into();
        }
        let text = if noquote {
            value.dor(0).str().to_string()
        } else {
            replacement(&value, to_eval, &expr[..start], &expr[end..])
        };
        // Text of a value is only parsed again if it refers to a variable itself.
        from = if text.contains("var(") {
            start
        } else {
            start + text.len()
        };
        expr.replace_range(start..end, &text);
        if expr.len() > max_len {
            return Err(endless(expr_orig));
        }
    }
    if expr.contains('(') {
        for f in [
            "conf", "on", "within", "between", "fromto", "tofrom", "from", "to", "chrlen",
        ] {
            while let Some((start, end)) = find_call(&expr, f) {
                steps += 1;
                if steps > max_steps {
                    return Err(endless(expr_orig));
                }
                if f == "conf" {
                    let new = parse_conf_fn(cx, &expr)?;
                    if new == expr || new.len() > max_len {
                        return Err(endless(&expr));
                    }
                    expr = new;
                    continue;
                }
                let open = expr[start..end].find('(').map_or(end, |i| start + i + 1);
                let arg = expr.get(open..end - 1).unwrap_or("").trim();
                let result = call_function(cx, datum, f, arg, expr_orig)?
                    .str()
                    .to_string();
                let result = end_number(result, &expr[end..]);
                expr.replace_range(start..end, &result);
            }
        }
    }
    Ok(expr)
}

/// One of the rule functions applied to its argument text.
fn call_function(cx: &Ctx, datum: &V, f: &str, arg: &str, expr_orig: &str) -> Result<V> {
    let arg = restore_value(arg);
    // Values of var() arrive quoted.
    let args: Vec<&str> = arg
        .split(',')
        .map(|a| {
            let q = |c| a.trim().strip_prefix(c).and_then(|a| a.strip_suffix(c));
            q('\'').or(q('"')).unwrap_or(a.trim())
        })
        .collect();
    let args = |i: usize| args.get(i).copied().filter(|a| !a.is_empty());
    if f == "chrlen" {
        let name = arg.split(',').next().unwrap_or("").replace(['\'', '"'], "");
        let ideograms = get_ideograms_by_name(cx, &name);
        return Ok(ideograms
            .first()
            .map(|i| i.get("chrlength"))
            .unwrap_or_default()
            .dor(0));
    }
    let need = if matches!(f, "between" | "fromto" | "tofrom") {
        2
    } else {
        1
    };
    let wrong_arg = || {
        fatal_error(
            cx,
            "rule",
            "fn_wrong_arg",
            &[f.into(), expr_orig.into(), need.into()],
        )
    };
    let arg1 = args(0).ok_or_else(wrong_arg)?;
    let data = datum.get("data");
    let bad_rx = |e: String| fatal_error(cx, "rules", "parse_error", &[expr_orig.into(), e.into()]);
    if matches!(f, "on" | "within") {
        let re = rx(&format!("^{arg1}")).map_err(bad_rx)?;
        let bound = |i| args(i).map(|a| str_to_num(&format_condition(a)));
        let bounds = bound(1).zip(bound(2));
        for i in 0..data.len().min(2) {
            let d = data.at(i);
            if !re.is_match(&d.get("chr").str()) {
                continue;
            }
            let Some((x, y)) = bounds else {
                return Ok(1.into());
            };
            let (start, end) = (d.get("start").num(), d.get("end").num());
            let dist = span_distance(x, y, start, end);
            let hit = if f == "on" {
                dist < 0.0
            } else {
                let size = match d.get("set").span() {
                    Some(s) => s.cardinality() as f64 - 1.0,
                    None => (end - start).abs(),
                };
                -dist == size
            };
            if hit {
                return Ok(1.into());
            }
        }
        return Ok(0.into());
    }
    let arg2 = if need == 2 {
        args(1).ok_or_else(wrong_arg)?
    } else {
        ""
    };
    if data.len() != 2 {
        let (a, b) = match f {
            "to" => ("-", arg1),
            "from" => (arg1, "-"),
            _ => (arg1, arg2),
        };
        return Err(fatal_error(
            cx,
            "rule",
            "fn_need_2_coord",
            &[f.into(), expr_orig.into(), a.into(), b.into()],
        ));
    }
    let chr = |i: usize, pat: &str| -> Result<bool> {
        let re = rxi(&format!("^{pat}$")).map_err(bad_rx)?;
        Ok(re.is_match(&data.at(i).get("chr").str()))
    };
    let hit = match f {
        "between" => chr(0, arg1)? && chr(1, arg2)? || chr(0, arg2)? && chr(1, arg1)?,
        "fromto" => chr(0, arg1)? && chr(1, arg2)?,
        "tofrom" => chr(0, arg2)? && chr(1, arg1)?,
        "to" => chr(1, arg1)?,
        _ => chr(0, arg1)?,
    };
    Ok(i32::from(hit).into())
}

/// Replace `conf(LEAF,...)` and `optconf(LEAF,...)` where no block is at hand.
fn parse_conf_fn(cx: &Ctx, s: &str) -> Result<String> {
    static RX: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(opt)?conf\(\s*([^()]+?)\s*\)").unwrap());
    let mut out = String::with_capacity(s.len());
    let mut last = 0;
    for c in RX.captures_iter(s) {
        let (Some(m), leaf) = (c.get(0), &c[2]) else {
            continue;
        };
        let path: Vec<&str> = leaf.split(',').map(str::trim).collect();
        let value = cx.fetch_conf(&path);
        if value.is_undef() && c.get(1).is_none() {
            return Err(fatal_error(
                cx,
                "configuration",
                "no_such_conf_item",
                &[m.as_str().into(), leaf.into()],
            ));
        }
        dbg_group!(cx, "conf", "fetch", m.as_str(), leaf, &value);
        out.push_str(&s[last..m.start()]);
        let value = value.opt_str();
        let value = value.as_deref().unwrap_or("undef");
        if value.contains("var(") || value.contains("eval(") {
            return Err(endless(s));
        }
        out.push_str(&end_number(value.to_string(), &s[m.end()..]));
        last = m.end();
    }
    out.push_str(&s[last..]);
    Ok(out)
}

/// `Circos::Debug::list_var_options`, as the message of an error.
fn list_var_options(datum: &V, expr: &str, param_path: &[V]) -> Error {
    let mut vars: Vec<(SmolStr, V)> = Vec::new();
    for leaf in std::iter::once(datum).chain(param_path) {
        for node in [leaf.get("param"), leaf.get("data").at(0)] {
            for k in node.keys() {
                let v = node.get(&k);
                if v.defined() && !vars.iter().any(|x| x.0 == k) {
                    vars.push((k, v));
                }
            }
        }
    }
    vars.sort_by(|a, b| a.0.cmp(&b.0));
    let mut s = format!(
        "You asked for help in the expression [{expr}].\nIn this expression the arguments marked with * are available for the var() function."
    );
    for (k, v) in vars {
        let flag = if v.is_ref() { "" } else { "*" };
        s.push_str(&sprintf(
            "\n%20s %1s %s",
            &[k.into(), flag.into(), v.str().into()],
        ));
    }
    Error::other("var_options", s)
}

fn fetch_variable(
    cx: &Ctx,
    datum: &V,
    expr: &str,
    var: &str,
    varnum: Option<&str>,
    param_path: &[V],
) -> Result<V> {
    let data = datum.get("data");
    let num_coord = data.len();
    let value = match varnum {
        Some(n) => seek_parameter(&format!("{var}{n}"), param_path),
        None => seek_parameter(var, param_path),
    };
    if value.defined() {
        return Ok(value);
    }
    let idx = match (num_coord, varnum) {
        (1, None | Some("1")) | (2, Some("1")) => 0,
        (2, Some("2")) => 1,
        (1 | 2, Some(n)) => {
            return Err(fatal_error(
                cx,
                "rule",
                "bad_coord",
                &[var.into(), n.into(), num_coord.into()],
            ));
        }
        (2, None) => {
            // Without a number both ends must agree.
            let v1 = fetch_variable(cx, datum, expr, var, Some("1"), param_path)?;
            let v2 = fetch_variable(cx, datum, expr, var, Some("2"), param_path)?;
            if v1.str() == v2.str() {
                return Ok(v1);
            }
            return Err(fatal_error(
                cx,
                "rule",
                "conflicting_coord",
                &[var.into(), num_coord.into(), v1, v2, var.into(), var.into()],
            ));
        }
        _ => {
            return Err(fatal_error(
                cx,
                "rule",
                "wrong_coord_num",
                &[num_coord.into()],
            ));
        }
    };
    let point = data.at(idx);
    let param = datum.get("param");
    let value = if param.exists(var) {
        param.get(var)
    } else if point.exists(var) {
        point.get(var)
    } else {
        let sought = match varnum {
            None => V::Undef, // already tried
            Some(_) => seek_parameter(var, param_path),
        };
        let (start, end) = (|| point.get("start").num(), || point.get("end").num());
        let same_chr = || -> Result<bool> {
            if num_coord != 2 {
                return Err(fatal_error(
                    cx,
                    "rule",
                    "need_2_coord",
                    &[var.into(), num_coord.into()],
                ));
            }
            Ok(data.at(0).get("chr").str() == data.at(1).get("chr").str())
        };
        match var {
            _ if sought.defined() => sought,
            "size" => (end() - start() + 1.0).into(),
            "pos" => (round(start() + end()) / 2.0).into(),
            "intrachr" => i32::from(same_chr()?).into(),
            "interchr" => i32::from(!same_chr()?).into(),
            _ if cx.conf.get("skip_missing_expression_vars").truthy() => V::Undef,
            _ => {
                let v = seek_parameter(&format!("{var}{}", idx + 1), param_path);
                if v.is_undef() {
                    return Err(fatal_error(
                        cx,
                        "rules",
                        "no_such_field",
                        &[expr.into(), var.into(), format!("{datum:?}").into()],
                    ));
                }
                v
            }
        }
    };
    dbg_group!(
        cx,
        "rule",
        "found variable",
        format!("{var}[{}]", idx + 1),
        "value",
        &value
    );
    Ok(value)
}

/// `replace_string`: text for `value` between `before` and `after`. Strings are quoted. For
/// expressions that are evaluated the text is made to denote exactly `value`.
fn replacement(value: &V, to_eval: bool, before: &str, after: &str) -> String {
    static NUMBERS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"^-?N(-N)*$"
                .replace('N', r"([0-9]+(\.[0-9]*)?|\.[0-9]+)")
                .as_str(),
        )
        .unwrap()
    });
    static PADDED: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^-?0[0-9]+(\.[0-9]*)?$").unwrap());
    static SUFFIXED: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)^([0-9.]+[kmg]b|[0-9]+bp)$").unwrap());
    let v = if value.defined() {
        value.str()
    } else {
        "0".into()
    };
    let quote = v != "undef"
        && v.bytes()
            .any(|c| !(c.is_ascii_digit() || c == b'-' || c == b'.'));
    if !to_eval {
        return if quote { format!("'{v}'") } else { v.into() };
    }
    let within = |c| before.ends_with(c) && after.starts_with(c);
    let in_double = within('"');
    if !quote && !in_double && !within('\'') && v != "undef" {
        if !NUMBERS.is_match(&v) || PADDED.is_match(&v) {
            // empty, a strand `-`, `1.2.3`, or an accession that Perl would read as octal
            return format!("'{v}'");
        }
        // `1-var(x)` and `var(x)**2` with negative x
        if v.starts_with('-') {
            if after.trim_start().starts_with("**") {
                return format!("({v})");
            }
            if before.ends_with('-') {
                return format!(" {v}");
            }
        }
    }
    if !quote {
        return end_number(v.into(), after);
    }
    let mut o = String::with_capacity(v.len() + 4);
    if !within('\'') {
        o.push('\'');
    }
    if v.contains("var(") || SUFFIXED.is_match(&v) {
        o.push_str(&v);
    } else {
        let mut digit = false;
        for c in v.chars() {
            match c {
                '(' => o.push(VALUE_PAREN),
                '\'' | '\\' => o.extend(['\\', c]),
                '"' | '$' | '@' if in_double => o.extend(['\\', c]),
                'k' | 'K' | 'm' | 'M' | 'g' | 'G' | 'b' | 'B' if digit => o.extend([BREAK, c]),
                c => o.push(c),
            }
            digit = c.is_ascii_digit() || c == '.';
        }
    }
    if !within('\'') {
        o.push('\'');
    }
    o
}

/// Keep a number apart from the operator `.` that follows it.
fn end_number(mut v: String, after: &str) -> String {
    if after.starts_with('.') && v.ends_with(|c: char| c.is_ascii_digit()) {
        v.push(BREAK);
    }
    v
}

/// Byte offset of the bracket matching the one at the start of `s`.
fn matching(s: &str, open: char, close: char) -> Option<usize> {
    let mut depth = 0usize;
    let mut it = s.char_indices();
    while let Some((i, c)) = it.next() {
        if c == '\\' {
            it.next();
        } else if c == open {
            depth += 1;
        } else if c == close {
            depth = depth.checked_sub(1)?;
            if depth == 0 {
                return Some(i);
            }
        }
    }
    None
}
/// Position of `prefix`, optional space and `open` at or after `from`: start and bracket.
fn find_prefix(expr: &str, prefix: &str, open: char, from: usize) -> Option<(usize, usize)> {
    expr.get(from..)?.match_indices(prefix).find_map(|(i, _)| {
        let after = &expr[from + i + prefix.len()..];
        let rest = after.trim_start();
        rest.starts_with(open)
            .then(|| (from + i, expr.len() - rest.len()))
    })
}
/// Range of the first call of `f` with balanced parentheses. `conf` may have a prefix
/// (`vlconf(...)`), other names must be whole words.
fn find_call(expr: &str, f: &str) -> Option<(usize, usize)> {
    let mut from = 0;
    while let Some((start, open)) = find_prefix(expr, f, '(', from) {
        let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
        if f == "conf" || !expr[..start].ends_with(word) {
            return matching(&expr[open..], '(', ')').map(|n| (start, open + n + 1));
        }
        from = start + 1;
    }
    None
}

/// `extract_balanced($expr,$prefix,$open,$close)`: (delimited text including delimiters, argument)
pub(crate) fn extract_balanced(
    expr: &str,
    prefix: &str,
    open: char,
    close: char,
) -> Option<(String, String)> {
    let (_, at) = find_prefix(expr, prefix, open, 0)?;
    let s = &expr[at..];
    let n = matching(s, open, close)?;
    Some((
        s[..n + close.len_utf8()].to_string(),
        s[open.len_utf8()..n].trim().to_string(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::circos::utils::make_set;

    /// Link hs1:1000000-1005000 to hs2:95000000-95200000, or only its first end.
    fn eval_on(expr: &str, force: bool, ends: usize) -> Result<String> {
        let cx = Ctx::new(Default::default(), false);
        cx.conf.set("legacy_underline_expression_syntax", 1);
        cx.conf.set_path(&["a", "b"], 5);
        let ends = [
            ("hs1", 1_000_000, 1_005_000),
            ("hs2", 95_000_000, 95_200_000),
        ][..ends]
            .iter()
            .map(|&(chr, start, end)| {
                let set = make_set(&cx, &start.into(), &end.into(), false).unwrap();
                V::hash_of([
                    ("chr", chr.into()),
                    ("start", start.into()),
                    ("end", end.into()),
                    ("set", set.into()),
                ])
            });
        let param = V::hash_of([
            ("value", "omim cancer".into()),
            ("thickness", 2.into()),
            ("id", "12-45".into()),
            ("label", 12.into()),
            ("name", "region (12kb) 5'".into()),
            ("strand", "-".into()),
            ("neg", "-3".into()),
            ("acc", "0123".into()),
            ("mail", "a_b_c@d".into()),
        ]);
        let datum = V::hash_of([("data", V::arr(ends.collect())), ("param", param)]);
        let extra = V::hash_of([("radius", "0.9r".into())]);
        let path = [datum.clone(), extra];
        eval_expression(&cx, &datum, &expr.into(), &path, force)
            .map(|v| v.opt_str().map_or("undef".into(), |s| s.to_string()))
    }

    // Expected values are from Circos::Expression.
    #[test]
    fn same_results_as_upstream() {
        assert_eq!(
            format_condition("1.5kb 20Mb 1gb 7bp x"),
            "1500 20000000 1000000000 7 x"
        );
        for (expr, want) in [
            ("0.9r-5p", "0.9r-5p"),
            ("eval(var(thickness)*2)", "4"),
            ("eval(sprintf(\"chr%s\",var(label)))", "chr12"),
            ("eval(var(size1)+var(size2))", "205002"),
            (
                "eval( my @match = \"var(id)\" =~ /(\\d+)-(\\d+)/; $match[0] )",
                "12",
            ),
            ("eval(int(max(var(size1),var(size2))/5000))", "40"),
            ("eval(max(1,min(6,exp(_SIZE1_/50000))))", "1.10519302171504"),
            ("eval(conf(a,b)+1)", "6"),
            ("eval(red)", "eval(red)"),
            ("xx var(label) yy", "xx 12 yy"),
        ] {
            assert_eq!(eval_on(expr, false, 2).unwrap(), want, "{expr}");
        }
        for (expr, want) in [
            ("var(value) =~ /omim/", true),
            ("var(intrachr)", false),
            ("var(interchr)", true),
            ("on(hs1)", true),
            ("on(hs2,90Mb,100Mb)", true),
            ("on(hs2,65Mb,75Mb)", false),
            ("to(hs[23]) && ! from(hs2)", true),
            ("between(hs2,hs1)", true),
            ("fromto(hs2,hs1)", false),
            ("tofrom(hs2,hs1)", true),
            ("fromto(hs1, hs2)", true),
            ("within(hs1,0,2Mb)", true),
            ("within(hs1,0,1002kb)", false),
            (
                "(_CHR1_ eq \"hs1\" && abs(_START1_ - 10Mb) < 20Mb) || (_CHR2_ eq \"hs1\")",
                true,
            ),
            ("max(var(size1),var(size2)) > 5kb", true),
        ] {
            let v = V::from(eval_on(&format_condition(expr), true, 2).unwrap());
            assert_eq!(v.truthy(), want, "{expr}");
        }
        assert_eq!(
            eval_on("eval(var(chr) . var(pos))", false, 1).unwrap(),
            "hs11002500"
        );
        let id = |e: &str, n| eval_on(e, false, n).unwrap_err().id;
        assert_eq!(id("eval(var(chr))", 2), "conflicting_coord");
        assert_eq!(id("eval(var(foo))", 1), "no_such_field");
        assert_eq!(id("eval(var(intrachr))", 1), "need_2_coord");
        assert_eq!(id("eval(var(start3))", 2), "bad_coord");
        assert_eq!(id("eval(to(hs1))", 1), "fn_need_2_coord");
        assert_eq!(id("eval(1+)", 1), "parse_error");
        assert_eq!(id("eval(conf(nope))", 1), "no_such_conf_item");
    }
    /// Values that upstream mistakes for code.
    #[test]
    fn values_are_not_code() {
        for (expr, want) in [
            ("eval(var(name))", "region (12kb) 5'"),
            ("eval(var(strand) eq '-' ? 'minus' : 'plus')", "minus"),
            ("eval(1-var(neg))", "4"),
            ("eval(var(neg)**2)", "9"),
            ("eval(var(acc))", "0123"),
            ("eval(var(acc)+1)", "124"),
            ("eval(var(label).var(thickness))", "122"),
            ("eval(var(neg).'x'.conf(a,b).'p')", "-3x5p"),
            ("eval(\"var(label).var(thickness)\")", "12.2"),
            ("eval(join ',', var(thickness)..4)", "2,3,4"),
            ("eval(var(mail))", "a_b_c@d"),
            ("eval(\"var(mail)\")", "'a_b_c@d'"),
        ] {
            assert_eq!(eval_on(expr, false, 2).unwrap(), want, "{expr}");
        }
        assert!(eval_on("eval(conf (a,b))", false, 2).is_err());
    }
}
