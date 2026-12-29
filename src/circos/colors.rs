//! Circos::Colors.
//!
//! There is no image to allocate colors in, so the color table maps a name to its RGB value.
//! The `_aN` variants of `auto_alpha_colors` and the members of color lists are worked out when
//! first asked for.
use super::colorspace::{REAL, Rgb, validate_color};
use super::ctx::Ctx;
use super::debug::{dbg_group, printwarning};
use super::error::{Error, Result, fatal_error};
use super::utils::{defined_and_zero, is_number, sample_list};
use crate::perl::{V, rx, split_rx};
use regex::Regex;
use smol_str::{SmolStr, format_smolstr};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::LazyLock;

#[derive(Clone)]
enum Color {
    /// `auto`: the transparent variants exist.
    Rgb { rgb: [u8; 3], auto: bool },
    /// Color names
    List(Rc<[V]>),
    /// List definition: comma separated regular expressions, known to match something.
    Unresolved(SmolStr),
}

/// Private caches/tables of this module.
#[derive(Default)]
pub(crate) struct State {
    /// `$COLORS`
    table: RefCell<HashMap<SmolStr, Color>>,
    /// Sorted names of the single colors, from which lists are sampled
    names: RefCell<Rc<Vec<SmolStr>>>,
    /// `auto_alpha_steps`, if `auto_alpha_colors` is set
    alpha_steps: Cell<Option<u32>>,
    opacity: RefCell<HashMap<SmolStr, f64>>,
    /// `$transform_table->{definition}{method}`
    pub transform_table: RefCell<HashMap<(SmolStr, SmolStr), Rgb>>,
}

/// More would only multiply the names without a visible difference.
const MAX_ALPHA_STEPS: f64 = 1000.0;

/// `allocate_colors()`: fill the color table from `$CONF{colors}`.
pub(crate) fn allocate_colors(cx: &Ctx) -> Result<()> {
    let conf = cx.conf.get("colors");
    let names = conf.keys();
    let st = &cx.colors;

    // Colors defined by coordinates.
    for name in &names {
        let def = conf.get(name);
        if def.is_arr() {
            let mut uniq: Vec<SmolStr> = Vec::new();
            for d in def.list() {
                let d = d.str();
                if !uniq.contains(&d) {
                    uniq.push(d);
                }
            }
            if let [one] = uniq.as_slice() {
                printwarning(
                    cx,
                    &[
                        format!("The color [{name}] has multiple identical definitions: {one}")
                            .into(),
                    ],
                )?;
                conf.set(name, one);
            } else {
                let list: Vec<_> = uniq.iter().map(|d| format!(" {d}")).collect();
                let args = [name.into(), list.join("\n").into()];
                return Err(fatal_error(cx, "color", "multiple_defn", &args));
            }
        } else if def.is_ref() {
            let args = [name.into(), def.ref_type().into()];
            return Err(fatal_error(cx, "color", "malformed_structure", &args));
        }
        let def = conf.get(name).str();
        if def.contains('|') {
            continue;
        }
        if let Some(c) = validate_color(cx, &def, name, false)? {
            allocate(cx, name, c, true)?;
        }
    }

    // Colors defined by the name of another.
    let mut lists: Vec<(SmolStr, SmolStr)> = Vec::new();
    for name in &names {
        if st.table.borrow().contains_key(name) {
            continue;
        }
        let mut def = conf.get(name).str();
        let mut target = name.clone();
        let mut seen = HashSet::new();
        loop {
            if !conf.exists(&def) {
                def = def.to_lowercase().into();
                if !conf.exists(&def) {
                    break;
                }
            }
            if !seen.insert(def.clone()) {
                let args = [V::from(&def), conf.get(&def)];
                return Err(fatal_error(cx, "color", "circular_defn", &args));
            }
            let next = conf.get(&def).str();
            dbg_group!(cx, "color", "colorlookupassign", name, &def, &next);
            target = std::mem::replace(&mut def, next);
        }
        let color = st.table.borrow().get(&target).cloned();
        match color {
            Some(Color::Rgb { rgb, .. }) => {
                insert(cx, name, rgb, true);
                let alpha = rgb_color_opacity(cx, &V::from(&target))?;
                if alpha < 1.0 {
                    st.opacity.borrow_mut().insert(name.clone(), alpha);
                }
            }
            // `target` is a list, possibly `name` itself.
            _ => lists.push((name.clone(), conf.get(&target).str())),
        }
    }
    create_transparent_colors(cx)?;

    let mut single: Vec<_> = st.table.borrow().keys().cloned().collect();
    single.sort_unstable();
    *st.names.borrow_mut() = Rc::new(single);

    if defined_and_zero(&cx.conf.get("color_lists_use")) {
        return Ok(());
    }
    // A definition without matches must be reported even if the list is never used.
    let mut colors = Vec::with_capacity(lists.len());
    for (name, def) in lists {
        let color = if !def.contains(',') && surely_matches(cx, &def) {
            Color::Unresolved(def)
        } else {
            Color::List(match_list(cx, &name, &def)?)
        };
        colors.push((name, color));
    }
    st.table.borrow_mut().extend(colors);
    Ok(())
}

/// Names of the colors that match a list definition.
fn match_list(cx: &Ctx, name: &str, def: &str) -> Result<Rc<[V]>> {
    static COMMA: &str = r"\s*,\s*";
    let parts = match rx(COMMA) {
        Ok(r) if def.contains(',') => split_rx(&r, def),
        _ if def.is_empty() => Vec::new(),
        _ => vec![def.to_string()],
    };
    let mut set = Vec::new();
    for part in parts {
        let mut matches = sample_list(cx, &part, &candidates(cx, &part))?;
        if matches.is_empty() && is_transparent(&part) {
            matches.push(part.as_str().into()); // defined after all others
        }
        if matches.is_empty() {
            let args = [name.into(), part.into()];
            return Err(fatal_error(cx, "color", "bad_name_in_list", &args));
        }
        set.extend(matches);
    }
    dbg_group!(cx, "color", "colorlist", name, set.len());
    Ok(set.into())
}

/// The argument of `rev(...)`, or the whole pattern; see `sample_list`.
fn strip_rev(pattern: &str) -> &str {
    pattern
        .find("rev(")
        .map(|i| &pattern[i + 4..])
        .and_then(|s| s.rfind(')').filter(|&e| e > 0).map(|e| &s[..e]))
        .unwrap_or(pattern)
}

/// Split a regular expression in front of its first metacharacter.
fn split_literal(pattern: &str) -> (&str, &str) {
    let n = pattern
        .find([
            '\\', '^', '$', '.', '|', '?', '*', '+', '(', ')', '[', ']', '{', '}',
        ])
        .unwrap_or(pattern.len());
    pattern.split_at(n)
}

/// Cheap test that recognizes most lists that have members. `false` means unknown.
fn surely_matches(cx: &Ctx, pattern: &str) -> bool {
    let st = &cx.colors;
    let (lit, tail) = split_literal(strip_rev(pattern));
    let is_single = |n: &str| {
        matches!(st.table.borrow().get(n), Some(Color::Rgb { .. }))
            || transparent_root(cx, n).is_some()
    };
    if tail.is_empty() {
        return is_single(lit);
    }
    if tail == r"(\d+)" {
        let names = st.names.borrow().clone();
        return with_prefix(&names, lit).iter().any(|n| {
            n.len() > lit.len() && n.as_bytes()[lit.len()..].iter().all(u8::is_ascii_digit)
        });
    }
    match tail.strip_prefix('(').and_then(|t| t.strip_suffix(')')) {
        Some(alt)
            if alt
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"|_-".contains(&b)) =>
        {
            alt.split('|').any(|a| is_single(&format!("{lit}{a}")))
        }
        _ => false,
    }
}

/// Slice of the sorted `names` that start with `prefix`.
fn with_prefix<'a>(names: &'a [SmolStr], prefix: &str) -> &'a [SmolStr] {
    let start = names.partition_point(|n| n.as_str() < prefix);
    let rest = &names[start..];
    &rest[..rest.partition_point(|n| n.starts_with(prefix))]
}

/// Sorted color names that include all matches of `pattern`.
fn candidates(cx: &Ctx, pattern: &str) -> Vec<V> {
    let st = &cx.colors;
    let names = st.names.borrow().clone();
    let pattern = strip_rev(pattern);
    let (lit, tail) = split_literal(pattern);
    // With an alternation outside of a group the literal is not a prefix of all matches.
    let mut depth = 0;
    let mut escaped = false;
    let mut alternation = tail.contains('[') && tail.contains('|');
    for b in tail.bytes() {
        match b {
            _ if escaped => {}
            b'(' => depth += 1,
            b')' => depth -= 1,
            b'|' => alternation |= depth <= 0,
            _ => {}
        }
        escaped = !escaped && b == b'\\';
    }
    let prefix = if alternation {
        ""
    } else if tail.starts_with(['?', '*', '{']) {
        // The quantifier makes the last character optional.
        lit.char_indices().last().map_or("", |(i, _)| &lit[..i])
    } else {
        lit
    };
    let found = with_prefix(&names, prefix);
    let mut out: Vec<SmolStr> = found.to_vec();

    // Transparent variants contain `_`, which most patterns cannot match.
    escaped = false;
    let underscore = alternation
        || pattern.bytes().any(|b| {
            let special = if escaped {
                b.is_ascii_alphanumeric() && b != b'd'
            } else {
                b"_.[".contains(&b)
            };
            escaped = !escaped && b == b'\\';
            special
        })
        || pattern.contains("(?");
    if let (true, Some(steps)) = (underscore, st.alpha_steps.get()) {
        // `red` itself lacks the prefix of `red_a(\d)`.
        let root = prefix
            .rfind('_')
            .filter(|&i| {
                let rest = &prefix[i + 1..];
                rest.is_empty()
                    || rest
                        .strip_prefix('a')
                        .is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit()))
            })
            .map(|i| SmolStr::new(&prefix[..i]))
            .filter(|r| names.binary_search(r).is_ok());
        for name in found.iter().chain(&root) {
            if split_alpha(name).is_some() {
                continue;
            }
            out.extend(
                (0..=steps)
                    .map(|i| format_smolstr!("{name}_a{i}"))
                    .filter(|n| n.starts_with(prefix)),
            );
        }
        out.sort_unstable();
        out.dedup();
    }
    out.into_iter().map(V::Str).collect()
}

/// `(root, N)` of a name `root_aN`
fn split_alpha(name: &str) -> Option<(&str, &str)> {
    let head = name.trim_end_matches(|c: char| c.is_ascii_digit());
    let root = head.strip_suffix("_a").filter(|r| !r.is_empty())?;
    (head.len() < name.len()).then(|| (root, &name[head.len()..]))
}

/// RGB of an automatically created transparent color.
fn transparent_root(cx: &Ctx, name: &str) -> Option<[u8; 3]> {
    let steps = cx.colors.alpha_steps.get()?;
    let (root, n) = split_alpha(name)?;
    if n.len() > 1 && n.starts_with('0') || n.parse::<u32>().ok()? > steps {
        return None;
    }
    match cx.colors.table.borrow().get(root) {
        Some(Color::Rgb { rgb, auto: true }) => Some(*rgb),
        _ => None,
    }
}

fn insert(cx: &Ctx, name: &str, rgb: [u8; 3], auto: bool) {
    let auto = auto && split_alpha(name).is_none();
    let color = Color::Rgb { rgb, auto };
    cx.colors.table.borrow_mut().insert(name.into(), color);
}

fn allocate(cx: &Ctx, name: &str, color: Rgb, auto: bool) -> Result<()> {
    if color.alpha.is_none() && split_alpha(name).is_some() {
        let def = color.rgb.map(|x| V::from(x).str().to_string()).join(",");
        let args = [name.into(), def.into()];
        return Err(fatal_error(cx, "color", "reserved_name_a", &args));
    }
    let [r, g, b] = color.rgb;
    dbg_group!(cx, "color", "allocate_color", name, r, g, b, color.alpha);
    insert(cx, name, color.rgb.map(|x| x as u8), auto);
    if let Some(alpha) = color.alpha {
        cx.colors.opacity.borrow_mut().insert(name.into(), alpha);
    }
    Ok(())
}

/// Is `name` in `$COLORS`?
pub(crate) fn color_exists(cx: &Ctx, name: &str) -> bool {
    cx.colors.table.borrow().contains_key(name) || transparent_root(cx, name).is_some()
}

/// `allocate_color($name,$definition)` for an rgb triple.
pub(crate) fn allocate_color(cx: &Ctx, name: &str, rgb: [u8; 3]) -> Result<()> {
    let color = Rgb {
        rgb: rgb.map(f64::from),
        alpha: None,
    };
    allocate(cx, name, color, false)
}

/// Make `NAME_a0` .. `NAME_aN` available for all colors NAME allocated so far.
fn create_transparent_colors(cx: &Ctx) -> Result<()> {
    if !cx.fetch_conf(&["image", "auto_alpha_colors"]).truthy() {
        return Ok(());
    }
    let steps = cx.fetch_conf(&["image", "auto_alpha_steps"]).num();
    if steps > MAX_ALPHA_STEPS {
        return Err(Error::other(
            "auto_alpha_steps",
            format!("auto_alpha_steps must not exceed {MAX_ALPHA_STEPS}."),
        ));
    }
    cx.colors.alpha_steps.set(Some(steps as u32));
    Ok(())
}

/// The first color not in use. Names are not looked up by value, so this is the first tried.
pub(crate) fn find_transparent(_cx: &Ctx) -> [u8; 3] {
    [1, 0, 0]
}

/// Opacity: 1-N/(steps+1) for `red_aN`, the fourth coordinate of `255,0,0,0.5` or of the
/// definition of a named color, otherwise 1.
pub(crate) fn rgb_color_opacity(cx: &Ctx, color: &V) -> Result<f64> {
    if color.is_undef() {
        return Ok(1.0);
    }
    let color = lc(color.str());
    if let Some(a) = cx.colors.opacity.borrow().get(&color) {
        return Ok(*a);
    }
    if is_transparent(&color) {
        return Ok(0.0);
    }
    if color.contains([',', '(']) {
        // A definition. Its opacity is stored with the color.
        rgb_color(cx, &V::Str(color.clone()))?;
        if let Some(a) = cx.colors.opacity.borrow().get(&color) {
            return Ok(*a);
        }
    }
    let alpha = opacity(cx, &color)?;
    cx.colors.opacity.borrow_mut().insert(color, alpha);
    Ok(alpha)
}

/// Is this the color for nothing to be drawn?
fn is_transparent(name: &str) -> bool {
    let root = split_alpha(name).map_or(name, |(root, _)| root);
    ["transparent", "clear"].contains(&root)
}

fn opacity(cx: &Ctx, color: &str) -> Result<f64> {
    static RX: LazyLock<Option<Regex>> =
        LazyLock::new(|| Regex::new(&format!(r"(?:{REAL}\s*,\s*){{3}}({REAL})")).ok());
    if let Some((_, n)) = split_alpha(color) {
        let steps = cx.fetch_conf(&["image", "auto_alpha_steps"]);
        if !(cx.fetch_conf(&["image", "auto_alpha_colors"]).truthy() && steps.truthy()) {
            return Err(Error::other(
                "auto_alpha",
                format!(
                    "you are trying to process a transparent color ({color}) but do not have \
                     auto_alpha_colors or auto_alpha_steps defined"
                ),
            ));
        }
        return Ok((1.0 - V::from(n).num() / (1.0 + steps.num())).max(0.0));
    }
    if color.contains(',') {
        if let Some(m) = RX.as_ref().and_then(|r| r.captures(color)?.get(1)) {
            let alpha = V::from(m.as_str());
            if !is_number(cx, &alpha, "real", false, Some(0.0), Some(1.0))? {
                return Err(fatal_error(
                    cx,
                    "color",
                    "bad_alpha",
                    &[color.into(), alpha],
                ));
            }
            return Ok(alpha.num());
        }
        return Ok(1.0);
    }
    // An alias of a transparent color is a list with one member.
    match list_members(cx, color)?.as_deref() {
        Some([one]) if !one.eq_str(color) => rgb_color_opacity(cx, one),
        _ => Ok(1.0),
    }
}

pub(crate) fn rgb_color_transparency(cx: &Ctx, color: &V) -> Result<f64> {
    Ok(1.0 - rgb_color_opacity(cx, &V::Str(lc(color.str())))?)
}

fn lc(s: SmolStr) -> SmolStr {
    if s.is_ascii() && !s.bytes().any(|b| b.is_ascii_uppercase()) {
        s
    } else {
        s.to_lowercase().into()
    }
}

/// `rgb_color($name)`. Transparent colors `red_aN` have the value of `red`.
pub(crate) fn rgb_color(cx: &Ctx, color: &V) -> Result<[u8; 3]> {
    if color.is_undef() {
        return Ok([0; 3]);
    }
    let color = lc(color.str());
    let mut root = color.as_str();
    while let Some((r, _)) = split_alpha(root) {
        root = r;
    }
    fetch(cx, root)
}

/// `fetch_color`: resolve a name or definition, allocating on demand; error if undefined.
pub(crate) fn fetch_color(cx: &Ctx, color: &V) -> Result<[u8; 3]> {
    fetch(cx, &color.str())
}

fn fetch(cx: &Ctx, name: &str) -> Result<[u8; 3]> {
    if let Some(rgb) = lookup(cx, name)? {
        return Ok(rgb);
    }
    let lower = name.to_lowercase();
    if lower != name
        && let Some(rgb) = lookup(cx, &lower)?
    {
        let text = format!(
            "Circos colors should be lowercase. You have asked for color [{name}] and it was \
             interpreted as [{lower}]"
        );
        printwarning(cx, &[text.into()])?;
        return Ok(rgb);
    }
    if let Some(c) = validate_color(cx, name, name, false)? {
        allocate(cx, name, c, false)?;
        return Ok(c.rgb.map(|x| x as u8));
    }
    let default = cx.conf.get("default_color");
    if default.truthy() {
        return Ok(lookup(cx, &default.str())?.unwrap_or_default());
    }
    Err(fatal_error(cx, "color", "undefined", &[name.into()]))
}

/// Value of an allocated color; for a list, of its first member.
pub(super) fn lookup(cx: &Ctx, name: &str) -> Result<Option<[u8; 3]>> {
    if let Some(Color::Rgb { rgb, .. }) = cx.colors.table.borrow().get(name) {
        return Ok(Some(*rgb));
    }
    if let Some(rgb) = transparent_root(cx, name) {
        return Ok(Some(rgb));
    }
    let Some(first) = list_members(cx, name)?.and_then(|l| l.first().map(V::str)) else {
        return Ok(None);
    };
    // Members are single colors.
    Ok(match cx.colors.table.borrow().get(&first) {
        Some(Color::Rgb { rgb, .. }) => Some(*rgb),
        _ => transparent_root(cx, &first),
    })
}

/// Members of a color list; `None` for anything else.
fn list_members(cx: &Ctx, name: &str) -> Result<Option<Rc<[V]>>> {
    let table = &cx.colors.table;
    let def = match table.borrow().get(name) {
        Some(Color::List(l)) => return Ok(Some(l.clone())),
        Some(Color::Unresolved(def)) => def.clone(),
        _ => return Ok(None),
    };
    let list = match_list(cx, name, &def)?;
    table
        .borrow_mut()
        .insert(name.into(), Color::List(list.clone()));
    Ok(Some(list))
}

/// Is `color` one definition, such as `255,0,0`, `rgb(255,0,0)` or `ff0000,0.5`, and not a list?
pub(crate) fn is_definition(cx: &Ctx, color: &str) -> bool {
    static RX: LazyLock<Option<Regex>> = LazyLock::new(|| {
        let numbers = format!(r"{REAL}(?:\s*,\s*{REAL}){{2,3}}|[0-9a-fA-F]{{6}}\s*,\s*{REAL}");
        Regex::new(&format!(
            r"^\s*(?:(?i:rgba?|hsv|lch|hex)\s*\([^()]*\)|{numbers})\s*$"
        ))
        .ok()
    });
    // `000000,333333,666666` is a list.
    RX.as_ref().is_some_and(|r| r.is_match(color))
        && !color.split(',').all(|name| is_name(cx, name.trim()))
}

/// Is `name` that of a color, or six hexadecimal digits?
fn is_name(cx: &Ctx, name: &str) -> bool {
    name.len() == 6 && name.bytes().all(|b| b.is_ascii_hexdigit()) || color_exists(cx, name)
}

/// Can `color` be drawn as a single color?
pub(crate) fn is_color(cx: &Ctx, color: &str) -> bool {
    is_name(cx, color) || is_definition(cx, color)
}

/// Split at the separators, with `parentheses` only at those outside of them: the commas within
/// `rgb(255,0,0),blue` do not separate colors.
pub(crate) fn split_list(
    list: &str,
    is_sep: impl Fn(char) -> bool,
    parentheses: bool,
) -> impl Iterator<Item = &str> {
    let balanced = list.matches('(').count() == list.matches(')').count();
    let mut depth = 0;
    list.split(move |c: char| {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            _ => {}
        }
        is_sep(c) && !(parentheses && balanced && depth > 0)
    })
}

/// Split a string of color names, replacing color lists by their members.
pub(crate) fn color_to_list(cx: &Ctx, color: &V) -> Result<Vec<V>> {
    let color = color.str();
    if is_definition(cx, &color) {
        return Ok(vec![color.trim().into()]);
    }
    let mut out = Vec::new();
    let is_sep = |c: char| c.is_whitespace() || c == '+' || c == ',';
    if color.starts_with(is_sep) && !color.trim_start_matches(is_sep).is_empty() {
        out.push("".into());
    }
    let names = split_list(&color, is_sep, true);
    for name in names.filter(|n| !n.is_empty()) {
        match list_members(cx, name)? {
            Some(l) => out.extend(l.iter().cloned()),
            None => out.push(name.into()),
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> Ctx {
        let cx = Ctx::new(Default::default(), false);
        for (k, v) in [
            ("red", "247,42,66"),
            ("glass", "10,20,30,0.75"),
            ("alias", "alias2"),
            ("alias2", "RED"),
            ("div-3-1", "1,1,1"),
            ("div-3-2", "2,2,2"),
            ("div-3-10", "3,3,3"),
            ("div-3", r"div-3-(\d+)"),
            ("div-3-rev", r"rev(div-3-(\d+))"),
            ("div-3-alias", "div-3"),
            ("some", "div-3-(10|2)"),
            ("faint", "red_a3"),
            ("reds", r"red_a(\d)"),
        ] {
            cx.conf.set_path(&["colors", k], v);
        }
        cx.conf.set_path(&["image", "auto_alpha_colors"], "1");
        cx.conf.set_path(&["image", "auto_alpha_steps"], "5");
        cx
    }
    fn list(cx: &Ctx, s: &str) -> String {
        let v = color_to_list(cx, &s.into()).unwrap();
        v.iter()
            .map(|x| x.str().to_string())
            .collect::<Vec<_>>()
            .join(" ")
    }

    #[test]
    fn names_and_lists() {
        let cx = setup();
        allocate_colors(&cx).unwrap();
        let rgb = |s: &str| rgb_color(&cx, &s.into()).unwrap();
        for name in ["red", "RED", "alias", "red_a3", "faint"] {
            assert_eq!(rgb(name), [247, 42, 66], "{name}");
        }
        assert_eq!(rgb("glass"), [10, 20, 30]);
        assert_eq!(rgb("rgb(1,2.7,254.9)"), [1, 2, 254]);
        assert_eq!(list(&cx, "div-3"), "div-3-1 div-3-2 div-3-10");
        assert_eq!(list(&cx, "div-3-rev"), "div-3-10 div-3-2 div-3-1");
        assert_eq!(list(&cx, "div-3-alias"), list(&cx, "div-3"));
        assert_eq!(list(&cx, "red, some + x"), "red div-3-2 div-3-10 x");
        assert_eq!(
            list(&cx, "reds"),
            "red_a0 red_a1 red_a2 red_a3 red_a4 red_a5"
        );
        assert!(color_exists(&cx, "red_a5") && !color_exists(&cx, "red_a6"));
        assert!(rgb_color(&cx, &"nosuch".into()).is_err());
        cx.conf.set("default_color", "red");
        assert_eq!(rgb("nosuch"), [247, 42, 66]);
    }

    #[test]
    fn opacity_from_name() {
        let cx = setup();
        allocate_colors(&cx).unwrap();
        let op = |s: &str| rgb_color_opacity(&cx, &s.into());
        assert_eq!(op("red").unwrap(), 1.0);
        assert_eq!(op("red_a3").unwrap(), 0.5);
        assert!((op("red_a1").unwrap() - 5.0 / 6.0).abs() < 1e-12);
        assert_eq!(op("faint").unwrap(), 0.5);
        assert_eq!(op("hsv(0,1,1,0.4)").unwrap(), 0.4);
        assert!(op("1,2,3,1.5").is_err());
        assert_eq!(rgb_color_transparency(&cx, &V::Undef).unwrap(), 0.0);
    }

    #[test]
    fn inline_definitions() {
        let cx = setup();
        for def in [
            "255,0,0",
            " 255, 0, 0, 0.5",
            "rgb(255,0,0)",
            "rgba(255, 0,0,0.5)",
            "HEX(ff0000,0.5)",
            "ff0000,0.5",
        ] {
            assert_eq!(color_to_list(&cx, &def.into()).unwrap().len(), 1, "{def}");
        }
        for (list, n) in [
            ("red,glass", 2),
            ("red red_a1+glass", 3),
            ("hex(ff0000),red", 2),
            ("ffffff,000000", 2),
            ("ff0000, 990000", 2),
            ("000000,333333,666666", 3),
            ("000000,333333,666666,999999", 4),
            ("rgb(1,2,3),rgba(4, 5, 6, 0.5) div-3", 3),
            ("a(1,b", 2),
        ] {
            assert_eq!(color_to_list(&cx, &list.into()).unwrap().len(), n, "{list}");
        }
        // also if the color has not been used before
        for def in [
            "hex(ff0000,0.25)",
            "fc0000,0.25",
            "1,2,3,0.25",
            "hsv(120,1,1,0.25)",
        ] {
            assert_eq!(rgb_color_opacity(&cx, &def.into()).unwrap(), 0.25, "{def}");
        }
        assert_eq!(rgb_color_opacity(&cx, &"1,2,3".into()).unwrap(), 1.0);
    }

    #[test]
    fn bad_definitions() {
        for (name, def) in [
            ("a", "a"),
            ("alias2", "alias"),
            ("a", "nosuch-(\\d+)"),
            ("a", "("),
            ("red_a1", "1,2,3"),
            ("a", "red,div-3"),
        ] {
            let cx = setup();
            cx.conf.set_path(&["colors", name], def);
            assert!(allocate_colors(&cx).is_err(), "{name}={def}");
        }
        let cx = setup();
        cx.conf.set_path(&["image", "auto_alpha_steps"], "1e12");
        assert!(allocate_colors(&cx).is_err());
    }
}
