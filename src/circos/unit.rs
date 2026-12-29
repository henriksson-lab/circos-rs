//! Circos::Unit.
use super::ctx::Ctx;
use super::debug::dbg_group;
use super::error::{Error, Result, fatal_error, warning};
use crate::perl::{V, fmt_num};
use regex::Regex;
use smol_str::SmolStr;
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::LazyLock;

/// Arguments of `unit_parse`: expression, ideogram tag, use the outer radius, `relative`.
type ParseKey = (SmolStr, Option<SmolStr>, Option<bool>, Option<u64>);
struct Parsed {
    value: f64,
    /// Entries of `$DIMS` and `chromosomes_units` that were used, with their values.
    uses: Vec<(Vec<SmolStr>, V)>,
}

/// Private caches/tables of this module.
#[derive(Default)]
pub(crate) struct State {
    parsed: RefCell<HashMap<ParseKey, Parsed>>,
}
/// Expressions can be computed per data point, so the cache is bounded.
const CACHE_MAX: usize = 100_000;

/// A value's unit, or `units_nounit` if it has none.
fn unit_fetch(cx: &Ctx, value: &V) -> Result<SmolStr> {
    let units_ok = cx.conf.get("units_ok");
    if !units_ok.truthy() {
        let args = ["bupr".into()];
        return Err(fatal_error(cx, "system", "missing_units_ok", &args));
    }
    let nounit = cx.conf.get("units_nounit");
    if !nounit.truthy() {
        let args = ["n".into()];
        return Err(fatal_error(cx, "system", "missing_units_nounit", &args));
    }
    let nounit = nounit.str();
    if value.defined() {
        let value = value.str();
        // The part before the unit must contain a number.
        if let Some(unit) = value.chars().next_back()
            && !unit.is_ascii_digit()
            && (units_ok.str().contains(unit) || nounit.contains(unit))
            && value.bytes().any(|c| c.is_ascii_digit())
        {
            return Ok(SmolStr::new(unit.encode_utf8(&mut [0; 4])));
        }
    }
    Ok(nounit)
}
pub(crate) fn unit_validate(cx: &Ctx, value: &V, param: &str, units: &[&str]) -> Result<V> {
    let value_unit = unit_fetch(cx, value)?;
    if units.contains(&value_unit.as_str()) {
        return Ok(value.clone());
    }
    let units = V::from(units.join(","));
    Err(if value.defined() {
        let args = [param.into(), value.clone(), value_unit.into(), units];
        fatal_error(cx, "system", "wrong_unit", &args)
    } else {
        fatal_error(cx, "system", "undef_parameter", &[param.into(), units])
    })
}
/// `unit_split`: (numeric part, unit character)
pub(crate) fn unit_split(cx: &Ctx, value: &V, param: &str) -> Result<(V, SmolStr)> {
    Ok((unit_strip(cx, value, param)?, unit_fetch(cx, value)?))
}
/// `unit_strip($value)`; undef stays undef.
pub(crate) fn unit_strip(cx: &Ctx, value: &V, _param: &str) -> Result<V> {
    if !value.defined() {
        return Ok(V::Undef);
    }
    let unit = unit_fetch(cx, value)?;
    if !cx.conf.get("units_nounit").eq_str(&unit)
        && let Some(v) = value.str().strip_suffix(unit.as_str())
    {
        return Ok(v.into());
    }
    Ok(value.clone())
}
fn unit_test(cx: &Ctx, unit: &str) -> Result<()> {
    let ok = cx.conf.get("units_ok").str().contains(unit);
    if (ok && !unit.is_empty()) || cx.conf.get("units_nounit").eq_str(unit) {
        return Ok(());
    }
    let args = [unit.into()];
    Err(fatal_error(cx, "system", "unit_format_fail", &args))
}
/// `unit_convert(from,to,factors)`; factors are like `("ub", x)`.
pub(crate) fn unit_convert(cx: &Ctx, from: &V, to: &str, factors: &[(&str, f64)]) -> Result<f64> {
    let (value, unit_from) = unit_split(cx, from, "")?;
    unit_test(cx, to)?;
    let factor = |a: &str, b: &str| {
        let given = factors
            .iter()
            .find(|(k, f)| k.strip_prefix(a) == Some(b) && *f != 0.0)
            .map(|f| f.1);
        given
            .or_else(|| match (a, b) {
                // No unit is the same as pixels or bases.
                ("n", "p") | ("p", "n") | ("n", "b") => Some(1.0),
                ("u", "b") => Some(cx.conf.get("chromosomes_units").num()),
                _ => None,
            })
            .filter(|f| *f != 0.0)
    };
    if let Some(f) = factor(&unit_from, to) {
        Ok(value.num() * f)
    } else if let Some(f) = factor(to, &unit_from) {
        Ok(value.num() / f)
    } else if to == unit_from {
        Ok(value.num())
    } else {
        let mut pairs: Vec<&str> = factors.iter().map(|f| f.0).collect();
        pairs.extend(["nb", "ub"]);
        pairs.retain(|p| !matches!(*p, "np" | "pn"));
        pairs.sort_unstable();
        pairs.dedup();
        let arrow = |p: &&str| {
            let units: Vec<String> = p.chars().map(String::from).collect();
            units.join("->")
        };
        let expected: Vec<String> = pairs.iter().map(arrow).collect();
        let args = [
            value,
            unit_from.into(),
            to.into(),
            expected.join(" ").into(),
        ];
        Err(fatal_error(cx, "unit", "conversion_fail", &args))
    }
}

fn eval(cx: &Ctx, expression: &str) -> std::result::Result<V, String> {
    crate::perl::eval::eval(expression, &mut || cx.rand())
}
/// Value of a plain decimal literal. Octal and other forms are left to `eval`.
fn literal(s: &str) -> Option<f64> {
    let u = s.strip_prefix('-').unwrap_or(s);
    let (int, frac) = u.split_once('.').unwrap_or((u, "0"));
    let digits = |x: &str| !x.is_empty() && x.bytes().all(|c| c.is_ascii_digit());
    if digits(int) && digits(frac) && (int == "0" || !int.starts_with('0')) {
        s.parse().ok()
    } else {
        None
    }
}

/// `unit_parse($expression,$ideogram,$side,$relative)`
///
/// The expression is a value like `0.1r`, or a sum of terms that are values with units or
/// `dims(a,b)`. An undefined expression is undef upstream and 0 here; a malformed one
/// also gives a warning here.
pub(crate) fn unit_parse(
    cx: &Ctx,
    expression: &V,
    ideogram: Option<&V>,
    side: Option<&str>,
    relative: Option<f64>,
) -> Result<f64> {
    dbg_group!(cx, "unit", "parse", expression, side, relative);
    if !expression.defined() {
        return Ok(0.0);
    }
    let expression = expression.str();
    if let Some(n) = literal(&expression) {
        return Ok(n);
    }
    let contains = |s: &str, word: &str| s.to_ascii_lowercase().contains(word);
    let outer = side.and_then(|s| {
        if s == "-" || s.is_empty() || s == "0" || contains(s, "inner") {
            Some(false)
        } else if s == "+" || V::from(s).num() == 1.0 || contains(s, "outer") {
            Some(true)
        } else {
            None
        }
    });
    let relative = relative.filter(|&r| r != 0.0);
    let tag = ideogram.map(|i| i.get("tag").str());
    let key = (expression, tag, outer, relative.map(f64::to_bits));

    if let Some(p) = cx.unit.parsed.borrow().get(&key)
        && p.uses.iter().all(|(path, v)| same(&used(cx, path), v))
    {
        return Ok(p.value);
    }
    let parsed = parse(cx, &key.0, key.1.as_deref(), outer, relative)?;
    let value = parsed.value;
    let mut cache = cx.unit.parsed.borrow_mut();
    if cache.len() >= CACHE_MAX {
        cache.clear();
    }
    cache.insert(key, parsed);
    Ok(value)
}
/// Current value of an entry of `Parsed::uses`; the first element of the path is the root.
fn used(cx: &Ctx, path: &[SmolStr]) -> V {
    let Some((root, rest)) = path.split_first() else {
        return V::Undef;
    };
    let root = if root == "dims" { &cx.dims } else { &cx.conf };
    rest.iter().fold(root.clone(), |v, k| v.get(k))
}
fn same(a: &V, b: &V) -> bool {
    match (a, b) {
        (V::Num(a), V::Num(b)) => a == b,
        (V::Str(a), V::Str(b)) => a == b,
        _ => a.defined() == b.defined() && a.str() == b.str(),
    }
}
/// The part of `unit_parse` whose result is cached.
fn parse(
    cx: &Ctx,
    expression: &str,
    tag: Option<&str>,
    outer: Option<bool>,
    relative: Option<f64>,
) -> Result<Parsed> {
    static DIMS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"dims\(([^)]+)\)").unwrap());
    let mut uses: Vec<(Vec<SmolStr>, V)> = Vec::new();
    let mut fetch = |path: Vec<SmolStr>| {
        let v = used(cx, &path);
        uses.push((path, v.clone()));
        v
    };
    let tag = tag.unwrap_or("default");
    let original = expression;
    let mut expression = expression.replace("ideogram,", &format!("ideogram,{tag},"));

    let mut from = 0;
    while let Some(m) = DIMS.captures_at(&expression, from) {
        let (Some(all), Some(args)) = (m.get(0), m.get(1)) else {
            break;
        };
        let path = std::iter::once("dims").chain(args.as_str().trim_end_matches(',').split(','));
        let hash_value = fetch(path.map(SmolStr::new).collect());
        if !hash_value.defined() || hash_value.is_ref() {
            let args = [all.as_str().into(), expression.as_str().into()];
            return Err(fatal_error(cx, "system", "bad_dimension", &args));
        }
        let (range, value) = (all.range(), hash_value.str());
        from = range.start + value.len();
        expression.replace_range(range, &value);
    }

    let units_ok = cx.conf.get("units_ok").str();
    let mut from = 0;
    while let Some((start, end)) = find_unit(&expression, &units_ok, from) {
        let string = V::from(&expression[start..end]);
        let (value, unit) = unit_split(cx, &string, "")?;
        let converted = if unit == "u" {
            let units = fetch(vec!["conf".into(), "chromosomes_units".into()]);
            unit_convert(cx, &string, "b", &[("ub", units.num())])?
        } else {
            let rpfactor = relative.unwrap_or_else(|| {
                let radius = if outer.unwrap_or(value.num() >= 1.0) {
                    "radius_outer"
                } else {
                    "radius_inner"
                };
                fetch(["dims", "ideogram", tag, radius].map(SmolStr::new).to_vec()).num()
            });
            unit_convert(cx, &string, "p", &[("rp", rpfactor)])?
        };
        let converted = fmt_num(converted);
        // The number may be followed by another unit character.
        from = start;
        expression.replace_range(start..end, &converted);
        if !units_ok.contains(|c| expression[start + converted.len()..].starts_with(c)) {
            from += converted.len();
        }
    }
    let value = match literal(&expression) {
        Some(n) => n,
        None => match eval(cx, &expression) {
            Ok(v) => v.num(),
            Err(e) => {
                let text = format!(
                    "The position or size [{original}] cannot be evaluated and is taken as 0: {e}"
                );
                warning(cx, "general", &[text.into()]);
                0.0
            }
        },
    };
    Ok(Parsed { value, uses })
}
/// First match of `/[\d\.]+[$CONF{units_ok}]/` at or after `from`.
fn find_unit(s: &str, units_ok: &str, from: usize) -> Option<(usize, usize)> {
    let number = |c: char| c.is_ascii_digit() || c == '.';
    let mut start = None;
    for (i, c) in s[from..].char_indices() {
        let i = from + i;
        if number(c) {
            start.get_or_insert(i);
        } else if let Some(start) = start.take()
            && units_ok.contains(c)
        {
            return Some((start, i + c.len_utf8()));
        }
    }
    None
}

/// Evaluate suffixes such as `5kb` or `1.5M` in a number or expression.
pub(crate) fn parse_suffixed_number(cx: &Ctx, s: &str) -> Result<V> {
    static SUFFIXED: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)([0-9.]+)([kmgt])b?").unwrap());
    if !SUFFIXED.is_match(s) {
        return Ok(s.into());
    }
    let expanded = SUFFIXED.replace_all(s, |c: &regex::Captures<'_>| {
        let multiplier = match c[2].to_ascii_lowercase().as_str() {
            "k" => "1000",
            "m" => "1000000",
            "g" => "1000000000",
            _ => "1000000000000",
        };
        format!("({}*{multiplier})", &c[1])
    });
    match eval(cx, &expanded) {
        Ok(v) if v.defined() => Ok(v),
        Ok(_) => Err(Error::other(
            "undefined_value",
            format!("[{s}] has no value"),
        )),
        Err(_) => {
            let args = [expanded.as_ref().into()];
            Err(fatal_error(cx, "ticks", "unparsable", &args))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn cx() -> Ctx {
        let cx = Ctx::new(Default::default(), false);
        cx.conf.set("units_ok", "bupr");
        cx.conf.set("units_nounit", "n");
        cx.conf.set("chromosomes_units", 1_000_000);
        for (tag, inner, outer) in [("default", 1200.0, 1300.5), ("a", 900.0, 1000.0)] {
            cx.dims.set_path(&["ideogram", tag, "radius_inner"], inner);
            cx.dims.set_path(&["ideogram", tag, "radius_outer"], outer);
        }
        cx
    }
    #[test]
    fn parse_expressions() {
        let cx = cx();
        let a = V::hash_of([("tag", "a".into())]);
        // Default ideogram, ideogram `a`, side "+", side "-", relative to 40.
        for (e, expected) in [
            ("0.5r", [600.0, 450.0, 650.25, 600.0, 20.0]),
            ("1r-0.1r", [1180.5, 910.0, 1170.45, 1080.0, 36.0]),
            ("-0.1r", [-120.0, -90.0, -130.05, -120.0, -4.0]),
            (
                "0.99r+0.333p",
                [1188.333, 891.333, 1287.828, 1188.333, 39.933],
            ),
            ("2.5u-100", [2499900.0; 5]),
            ("0.5rp", [600.0, 450.0, 650.25, 600.0, 20.0]),
            (
                "dims(ideogram,radius_outer)+0.1r",
                [1420.5, 1090.0, 1430.55, 1420.5, 1304.5],
            ),
            ("(1r+5p)*2", [2611.0, 2010.0, 2611.0, 2410.0, 90.0]),
            ("010", [8.0; 5]),
            ("-3.50", [-3.5; 5]),
            ("..r", [0.0; 5]),
            ("abc", [0.0; 5]),
            ("1r--5p", [0.0; 5]),
        ] {
            let e = V::from(e);
            let r = [
                unit_parse(&cx, &e, None, None, None),
                unit_parse(&cx, &e, Some(&a), None, None),
                unit_parse(&cx, &e, None, Some("+"), None),
                unit_parse(&cx, &e, None, Some("-"), None),
                unit_parse(&cx, &e, None, None, Some(40.0)),
            ];
            assert_eq!(r.map(Result::unwrap), expected, "{e:?}");
        }
        for (e, id) in [
            ("10b", "conversion_fail"),
            ("dims(image,radius)", "bad_dimension"),
        ] {
            let r = unit_parse(&cx, &e.into(), None, None, None);
            assert_eq!(r.unwrap_err().id, id);
        }
    }
    #[test]
    fn cache_follows_dimensions() {
        let cx = cx();
        let parse = || unit_parse(&cx, &"0.5r".into(), None, None, None).unwrap();
        assert_eq!(parse(), 600.0);
        cx.dims
            .set_path(&["ideogram", "default", "radius_inner"], 1000);
        assert_eq!(parse(), 500.0);
    }
    #[test]
    fn split_and_convert() {
        let cx = cx();
        for (s, value, unit) in [
            ("10p", "10", "p"),
            ("abcp", "abcp", "n"),
            ("a5p", "a5", "p"),
            ("5", "5", "n"),
            ("5x", "5x", "n"),
            ("-5u", "-5", "u"),
            ("5n", "5n", "n"),
            ("0.50p", "0.50", "p"),
            ("", "", "n"),
        ] {
            let (v, u) = unit_split(&cx, &s.into(), "").unwrap();
            assert_eq!((v.str().as_str(), u.as_str()), (value, unit), "{s}");
        }
        let convert = |from: &str, to, f: &[_]| unit_convert(&cx, &from.into(), to, f);
        assert_eq!(convert("5", "p", &[]), Ok(5.0));
        assert_eq!(convert("2u", "b", &[]), Ok(2e6));
        assert_eq!(convert("0.5r", "p", &[("rp", 10.0)]), Ok(5.0));
        assert_eq!(convert("5p", "r", &[("rp", 10.0)]), Ok(0.5));
        assert!(convert("5r", "p", &[("rp", 0.0)]).is_err());
        assert!(convert("5", "x", &[]).is_err());
        assert!(unit_validate(&cx, &"5p".into(), "x", &["r", "p"]).is_ok());
        assert!(unit_validate(&cx, &V::Undef, "x", &["r", "p"]).is_err());
    }
    #[test]
    fn suffixes() {
        let cx = cx();
        for (s, expected) in [
            ("5kb", "5000"),
            ("1.5Mb", "1500000"),
            ("2k+5", "2005"),
            ("1kb+2kb", "3000"),
            ("10g", "10000000000"),
            ("5", "5"),
            ("abc", "abc"),
        ] {
            assert_eq!(parse_suffixed_number(&cx, s).unwrap().str(), expected);
        }
    }
}
