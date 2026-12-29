//! Circos::Configuration.
use super::ctx::Ctx;
use super::debug::dbg_group;
use super::error::{Error, Result, fatal_error};
use super::expression::extract_balanced;
use super::utils::get_hash_leaf;
use crate::perl::{Rx, V, config_general, rx, split_rx};
use regex::Regex;
use smol_str::SmolStr;
use std::cell::RefCell;
use std::collections::{BTreeSet, HashSet};
use std::rc::Rc;
use std::sync::LazyLock;

// Limits on the expansion of one value; upstream loops forever on self-reference.
const MAX_EXPANSIONS: usize = 1000;
const MAX_EXPANDED_LEN: usize = 1 << 20;
const MAX_EVAL_DEPTH: usize = 50;

fn circular(what: &str) -> Error {
    Error {
        category: "configuration".into(),
        id: "circular_reference".into(),
        message: format!(
            "Could not expand [{}]. The parameter refers to itself or expands to an excessively long value.",
            what.chars().take(200).collect::<String>()
        ),
    }
}

// ---- parameter lists -----------------------------------------------------------------------

/// List delimiter: parameter `conf_name` (a regular expression) or `default`.
fn delimiter(cx: &Ctx, conf_name: &str, default: &str) -> Result<(String, Rc<Rx>)> {
    let d = cx.conf.get(conf_name);
    let d = if d.truthy() {
        d.str().to_string()
    } else {
        default.to_string()
    };
    let r = compile(&d)?;
    Ok((d, r))
}

fn compile(pattern: &str) -> Result<Rc<Rx>> {
    rx(pattern).map_err(|e| Error::other("bad_regex", e))
}

const RECORD_DELIM: &str = r"\s*[;,]\s*";

/// `"hs1:0.5;hs2:0.25"` -> `{hs1=>0.5, hs2=>0.25}`. Delimiters are `list_record_delim` and
/// `list_field_delim`.
pub(crate) fn make_parameter_list_hash(cx: &Ctx, list: &str) -> Result<V> {
    let (_, record_delim) = delimiter(cx, "list_record_delim", RECORD_DELIM)?;
    let (_, field_delim) = delimiter(cx, "list_field_delim", r"\s*[:=]\s*")?;
    let parameter_hash = V::hash();
    for pair in split_rx(&record_delim, list) {
        let mut f = split_rx(&field_delim, &pair).into_iter();
        let parameter = f.next().unwrap_or_default();
        if parameter_hash.exists(&parameter) {
            return Err(fatal_error(
                cx,
                "configuration",
                "multiple_defn_in_list",
                &[list.into(), parameter.into()],
            ));
        }
        parameter_hash.set(&parameter, f.next());
    }
    Ok(parameter_hash)
}

pub(crate) fn make_parameter_list_array(cx: &Ctx, list: &str) -> Result<Vec<V>> {
    let (delim, _) = delimiter(cx, "list_record_delim", RECORD_DELIM)?;
    make_parameter_list_array_delim(list, &delim)
}
/// `make_parameter_list_array($list, qr/$record_delim/)`
pub(crate) fn make_parameter_list_array_delim(list: &str, record_delim: &str) -> Result<Vec<V>> {
    let r = compile(record_delim)?;
    Ok(split_rx(&r, list).into_iter().map(V::from).collect())
}

/// `parse_var_value("a=b")`
pub(crate) fn parse_var_value(cx: &Ctx, s: &str) -> Result<(String, String)> {
    let (delim, _) = delimiter(cx, "list_field_delim", r"\s*=\s*")?;
    let caps = compile(&format!("(.+)?(?:{delim})(.+)"))?.captures(s);
    if let Some(mut c) = caps
        && let Some(value) = c.pop().flatten()
        && let Some(var) = c.get_mut(1).and_then(Option::take)
    {
        return Ok((var, value));
    }
    Err(fatal_error(
        cx,
        "configuration",
        "bad_var_value",
        &[s.into(), delim.into()],
    ))
}

// ---- dump ------------------------------------------------------------------------------------

/// `dump_config(%OPT)` as text (upstream prints and exits). `cdump` is `path/to/block:regex`.
pub(crate) fn dump_config(cx: &Ctx) -> Result<String> {
    let cdump = cx.opt.get("cdump");
    if !cdump.truthy() {
        return Ok(dumper(&cx.conf, "CONF", None));
    }
    let cdump = cdump.str();
    let (path, filter) = cdump.split_once(':').unwrap_or((&cdump, ""));
    let mut path: Vec<&str> = path.split(['.', '/']).collect();
    while path.last().is_some_and(|p| p.is_empty()) {
        path.pop();
    }
    let mut varname = format!("CONF{}", path.join("_"));
    let mut r = None;
    if !filter.is_empty() && filter != "0" {
        varname = format!("{varname}:{filter}");
        r = Some(compile(filter)?);
    }
    let leaf = if path.is_empty() {
        cx.conf.clone()
    } else {
        get_hash_leaf(cx, &cx.conf, &path)?
    };
    Ok(dumper(&leaf, &varname, r.as_deref()))
}

/// `Data::Dumper` with `Indent=2`, `Quotekeys=0`, `Sortkeys=1`. Only hash keys matching
/// `filter` are shown.
fn dumper(v: &V, varname: &str, filter: Option<&Rx>) -> String {
    let mut out = format!("${varname}1 = ");
    let col = out.chars().count();
    dump_value(v, col, filter, &mut out);
    out.push_str(";\n");
    out
}

fn dump_value(v: &V, col: usize, filter: Option<&Rx>, out: &mut String) {
    let quote = |s: &str| format!("'{}'", s.replace('\\', r"\\").replace('\'', r"\'"));
    let pad = |out: &mut String, n: usize| out.extend(std::iter::repeat_n(' ', n));
    match v {
        V::Undef => out.push_str("undef"),
        V::Num(n) => {
            let s = v.str();
            if n.fract() == 0.0 && s.len() <= 10 {
                out.push_str(&s);
            } else {
                out.push_str(&quote(&s));
            }
        }
        V::Hash(_) => {
            static BARE: LazyLock<Option<Regex>> = LazyLock::new(|| {
                Regex::new(r"^(?:[A-Za-z_][A-Za-z0-9_]*(?:::[A-Za-z0-9_]+)*|0|-?[1-9][0-9]{0,8})$")
                    .ok()
            });
            let mut keys = v.keys();
            keys.retain(|k| filter.is_none_or(|r| r.is_match(k)));
            if keys.is_empty() {
                return out.push_str("{}");
            }
            out.push('{');
            for (i, k) in keys.iter().enumerate() {
                out.push_str(if i == 0 { "\n" } else { ",\n" });
                pad(out, col + 2);
                let key = if BARE.as_ref().is_some_and(|r| r.is_match(k)) {
                    k.to_string()
                } else {
                    quote(k)
                };
                out.push_str(&key);
                out.push_str(" => ");
                dump_value(&v.get(k), col + 6 + key.chars().count(), filter, out);
            }
            out.push('\n');
            pad(out, col);
            out.push('}');
        }
        V::Arr(_) => {
            let items = v.list();
            if items.is_empty() {
                return out.push_str("[]");
            }
            out.push('[');
            for (i, x) in items.iter().enumerate() {
                out.push_str(if i == 0 { "\n" } else { ",\n" });
                pad(out, col + 2);
                dump_value(x, col + 2, filter, out);
            }
            out.push('\n');
            pad(out, col);
            out.push(']');
        }
        other => out.push_str(&quote(&other.str())),
    }
}

// ---- populate --------------------------------------------------------------------------------

/// `populateconfiguration(%OPT)` from `cx.opt`.
pub(crate) fn populateconfiguration(cx: &Ctx) -> Result<()> {
    let conf = &cx.conf;
    for key in cx.opt.keys() {
        let opt = cx.opt.get(&key);
        if opt.is_undef() {
            continue;
        }
        match key.as_str() {
            "debug_group" => set_debug_group(cx, &opt.str()),
            "param" => {
                let pairs = if opt.is_arr() { opt.list() } else { vec![opt] };
                for pair in pairs {
                    set_param(cx, &pair.str())?;
                }
            }
            _ => conf.set(&key, opt),
        }
    }

    // Combine top level hashes. This allows overriding values in blocks that are included.
    merge_top_hashes(cx, conf)?;
    resolve_synonyms(cx, conf, "");

    // The first pass evaluates counters. Two passes let parameters refer to parameters that
    // are themselves expressions.
    repopulateconfiguration(cx, conf, None, None, None, true)?;
    repopulateconfiguration(cx, conf, None, None, None, false)?;

    override_values(conf);
    check_multivalues(cx, conf, None)?;
    postprocess_values(conf);

    if !conf.get("housekeeping").truthy() {
        return Err(fatal_error(cx, "configuration", "no_housekeeping", &[]));
    }
    Ok(())
}

/// `-debug_group a,+b,-c`: replace, add to or remove from the configured groups.
fn set_debug_group(cx: &Ctx, new_groups: &str) {
    let current = cx.conf.get("debug_group").str();
    let mut groups: BTreeSet<&str> = current.split(',').filter(|g| !g.is_empty()).collect();
    let mut reset = false;
    for g in new_groups.split(',').filter(|g| !g.is_empty()) {
        if let Some(name) = g.strip_prefix('-').filter(|n| !n.is_empty()) {
            groups.remove(name);
        } else if let Some(name) = g.strip_prefix('+').filter(|n| !n.is_empty()) {
            groups.insert(name);
        } else {
            if !reset {
                groups.clear();
                reset = true;
            }
            groups.insert(g);
        }
    }
    if !groups.is_empty() {
        let joined = groups.into_iter().collect::<Vec<_>>().join(",");
        cx.conf.set("debug_group", joined);
    }
}

/// `-param block/block/name=value`
fn set_param(cx: &Ctx, pair: &str) -> Result<()> {
    let (param, value) = match pair.split_once('=') {
        Some((p, v)) => (p, V::from(v)),
        None => (pair, V::Undef),
    };
    let value = match value.str().to_ascii_lowercase().as_str() {
        "no" | "n" => V::from(0.0),
        "yes" | "y" => V::from(1.0),
        _ => value,
    };
    let mut path: Vec<&str> = param.split('/').collect();
    while path.last().is_some_and(|p| p.is_empty()) {
        path.pop();
    }
    let last = path.pop().unwrap_or("");
    let fail = |id: &str, p: &str| {
        fatal_error(
            cx,
            "configuration",
            id,
            &[param.into(), value.clone(), p.into()],
        )
    };
    let mut leaf = cx.conf.clone();
    for p in &path {
        // Upstream has the two messages the other way round.
        if !leaf.is_hash() {
            return Err(fail("parampath_nothash", p));
        }
        if !leaf.exists(p) {
            return Err(fail("parampath_missing", p));
        }
        leaf = leaf.get(p);
    }
    let targets = if leaf.is_arr() {
        leaf.list()
    } else {
        vec![leaf]
    };
    for l in targets {
        if !l.is_hash() {
            return Err(fail("parampath_nothash", path.last().unwrap_or(&"")));
        }
        l.set(last, value.clone());
    }
    Ok(())
}

/// Iteratively run apply_synonym() on all configuration tree nodes. `tree` holds the names of
/// the enclosing blocks joined by ':'.
fn resolve_synonyms(cx: &Ctx, root: &V, tree: &str) {
    for key in root.keys() {
        let value = root.get(&key);
        let nodes = match &value {
            V::Hash(_) => vec![value.clone()],
            V::Arr(_) => value.list(),
            _ => {
                if let Some((new_key, action)) = apply_synonym(cx, &key, tree) {
                    root.set(new_key, value);
                    if action != "copy" {
                        root.delete(&key);
                    }
                }
                continue;
            }
        };
        let sub = if tree.is_empty() {
            key.to_string()
        } else {
            format!("{tree}:{key}")
        };
        for n in nodes {
            resolve_synonyms(cx, &n, &sub);
        }
    }
}

/// Some configuration items may have more than one addressable name.
/// Returns (new key, action).
fn apply_synonym(cx: &Ctx, key: &str, tree: &str) -> Option<(&'static str, &'static str)> {
    // (key_rx /.*::NAME/, new_key, action)
    const SYNONYMS: &[(&str, &str, &str)] = &[("label_tangential", "label_parallel", "copy")];
    for &(name, new_key, action) in SYNONYMS {
        if key.starts_with(name) {
            dbg_group!(
                cx,
                "conf",
                "applying synonym",
                action,
                format!("{tree}::{key}"),
                new_key
            );
            return Some((new_key, action));
        }
    }
    None
}

/// Parameters with *, **, ***, etc suffixes override those with fewer "*".
fn override_values(root: &V) {
    if !root.is_hash() {
        return;
    }
    let keys = root.keys();
    let stars = |k: &str| k.len() - k.trim_end_matches('*').len();
    let lengths: BTreeSet<usize> = keys.iter().map(|k| stars(k)).filter(|&n| n > 0).collect();
    let mut delete_queue = Vec::new();
    for len in lengths {
        for key in keys.iter().filter(|k| stars(k) >= len && k.len() > len) {
            root.set(&key[..key.len() - len], root.get(key));
            delete_queue.push(key);
        }
    }
    for k in delete_queue {
        root.delete(k);
    }
    for key in root.keys() {
        let value = root.get(&key);
        if value.is_arr() {
            value.list().iter().for_each(override_values);
        } else {
            override_values(&value);
        }
    }
}

fn merge_top_hashes(cx: &Ctx, root: &V) -> Result<()> {
    const OK: &[&str] = &[
        "ideogram",
        "colors",
        "fonts",
        "patterns",
        "image",
        "plots",
        "links",
        "highlights",
    ];
    for key in OK {
        let value = root.get(key);
        if value.is_arr() {
            dbg_group!(cx, "conf", format!("merging top level block [{key}]"));
            let blocks = value.list();
            if !blocks.iter().all(V::is_hash) {
                // A scalar parameter with the name of a block.
                return Err(fatal_error(
                    cx,
                    "configuration",
                    "multivalue",
                    &[(*key).into(), "_root".into()],
                ));
            }
            root.set(key, clone_merge(&blocks));
        }
    }
    Ok(())
}

/// Multiple values are allowed if the parent block is the plural of the parameter, or if the
/// parent block name matches the regular expression listed here.
fn check_multivalues(cx: &Ctx, root: &V, root_name: Option<&str>) -> Result<()> {
    if !root.is_hash() {
        return Ok(());
    }
    let root_name = root_name.unwrap_or("_root");
    let lc = root_name.to_ascii_lowercase();
    for key in root.keys() {
        if !root.get(&key).is_arr() {
            continue;
        }
        let pass = match key.as_str() {
            "flow" | "condition" => lc.contains("rule"),
            "radius" => lc.contains("tick"),
            "axis" => lc.contains("axes"),
            "param" => lc.contains("_root"),
            "post_increment_counter" => lc.contains("plot"),
            k => root_name.strip_suffix('s') == Some(k),
        };
        if !pass {
            return Err(fatal_error(
                cx,
                "configuration",
                "multivalue",
                &[key.into(), root_name.into()],
            ));
        }
    }
    for key in root.keys() {
        let value = root.get(&key);
        if value.is_arr() {
            for v in value.list() {
                check_multivalues(cx, &v, Some(&key))?;
            }
        } else {
            check_multivalues(cx, &value, Some(&key))?;
        }
    }
    Ok(())
}

/// Values containing "undef" become undefined.
fn postprocess_values(node: &V) {
    for key in node.keys() {
        match node.get(&key) {
            v @ V::Hash(_) => postprocess_values(&v),
            v @ V::Arr(_) => v.list().iter().for_each(postprocess_values),
            V::Str(s) if s.to_ascii_lowercase().contains("undef") => node.set(&key, V::Undef),
            _ => {}
        }
    }
}

/// Merge hashes recursively; later ones take precedence.
fn merge(hashes: &[V]) -> V {
    let Some((last, init)) = hashes.split_last() else {
        return V::Undef;
    };
    init.iter()
        .rfold(last.clone(), |right, left| merge_pair(left, &right))
}
fn merge_pair(left: &V, right: &V) -> V {
    let merged = left.shallow_clone();
    for key in right.keys() {
        let (l, r) = (left.get(&key), right.get(&key));
        merged.set(
            &key,
            if l.is_hash() && r.is_hash() {
                merge_pair(&l, &r)
            } else {
                r
            },
        );
    }
    merged
}
fn clone_merge(hashes: &[V]) -> V {
    merge(hashes).deep_clone()
}

/// `$node->{type} || $parent_node->{type}` for nodes of a `<plot>` block, which also count
/// under the name of their type.
fn plot_type(node: &V, parent_node_name: Option<&str>, parent_node: Option<&V>) -> Option<SmolStr> {
    if parent_node_name != Some("plot") {
        return None;
    }
    let t = node
        .get("type")
        .or(parent_node.map_or(V::Undef, |p| p.get("type")));
    t.truthy().then(|| t.str())
}

type CounterFn = fn(&Ctx, Option<&str>, &V) -> Result<()>;

/// Returns the names of the counters that were set.
fn set_counters(
    cx: &Ctx,
    node: &V,
    parent_node_name: Option<&str>,
    parent_node: Option<&V>,
    paramfn: &[(&str, CounterFn)],
) -> Result<HashSet<SmolStr>> {
    let mut names = HashSet::new();
    for (param, f) in paramfn {
        let values = match node.get(param) {
            v @ V::Arr(_) => v.list(),
            v => vec![v],
        };
        for value in values {
            for txt in value.str().split(',').filter(|t| !t.is_empty()) {
                let mut fields = txt.split(':');
                let first = fields.next().unwrap_or("");
                let (counter, incr) = if txt.contains(':') {
                    (
                        Some(first),
                        V::from(fields.next().filter(|x| !x.is_empty())),
                    )
                } else {
                    (parent_node_name, V::from(txt))
                };
                f(cx, counter, &incr)?;
                names.insert(SmolStr::new(counter.unwrap_or("")));
                if let Some(t) = plot_type(node, parent_node_name, parent_node) {
                    f(cx, Some(&t), &incr)?;
                    names.insert(t);
                }
            }
        }
    }
    Ok(names)
}

/// Expand `counter()`, `conf()` and `eval()` in every value below `node`. `curr` is the view of
/// the parameters inherited from the enclosing blocks.
fn repopulateconfiguration(
    cx: &Ctx,
    node: &V,
    parent_node_name: Option<&str>,
    parent_node: Option<&V>,
    curr: Option<&V>,
    do_counter: bool,
) -> Result<()> {
    let curr = match curr {
        Some(c) => {
            let c = c.shallow_clone();
            for k in node.keys() {
                c.set(&k, node.get(&k));
            }
            c
        }
        None => node.shallow_clone(),
    };

    if do_counter {
        let names = set_counters(
            cx,
            node,
            parent_node_name,
            parent_node,
            &[
                ("init_counter", init_counter),
                ("pre_increment_counter", increment_counter),
                ("pre_set_counter", set_counter),
            ],
        )?;
        // default initializer, if init_counter was not called
        if let Some(name) = parent_node_name {
            if !names.contains(name) {
                init_counter(cx, Some(name), &0.0.into())?;
            }
            if let Some(t) = plot_type(node, parent_node_name, parent_node)
                && !names.contains(&t)
            {
                init_counter(cx, Some(&t), &0.0.into())?;
            }
        }
    }

    for key in node.keys() {
        match node.get(&key) {
            v @ V::Hash(_) => {
                repopulateconfiguration(cx, &v, Some(&key), Some(node), Some(&curr), do_counter)?
            }
            V::Arr(a) => {
                let n = a.borrow().len();
                for i in 0..n {
                    let item = a.borrow().get(i).cloned().unwrap_or_default();
                    if item.is_ref() {
                        repopulateconfiguration(
                            cx,
                            &item,
                            Some(&key),
                            Some(node),
                            Some(&curr),
                            do_counter,
                        )?;
                    } else {
                        let new = parse_field(cx, &item, &key, parent_node_name, node, &curr, 0)?;
                        if let Some(x) = a.borrow_mut().get_mut(i) {
                            *x = new;
                        }
                    }
                }
            }
            value => {
                // excluding the counter key is required because blocks like
                // <pairwise /hs/ /hs/ >
                // will trigger the multi_word_key error
                if parent_node_name != Some("counter")
                    && key.contains(|c| matches!(c, '\t'..='\r' | ' '))
                {
                    return Err(fatal_error(
                        cx,
                        "configuration",
                        "multi_word_key",
                        &[key.into()],
                    ));
                }
                let new = parse_field(cx, &value, &key, parent_node_name, node, &curr, 0)?;
                node.set(&key, new);
            }
        }
    }

    if do_counter {
        let names = set_counters(
            cx,
            node,
            parent_node_name,
            parent_node,
            &[
                ("post_increment_counter", increment_counter),
                ("post_set_counter", set_counter),
            ],
        )?;
        // default post increment counter
        if let Some(name) = parent_node_name {
            let default_increment = cx.counter.path(&[name, "increment"]).dor(1.0);
            if let Some(t) = plot_type(node, parent_node_name, parent_node)
                && !names.contains(&t)
            {
                increment_counter(cx, Some(&t), &default_increment)?;
            }
            if !names.contains(name) {
                increment_counter(cx, Some(name), &default_increment)?;
            }
        }
    }
    Ok(())
}

/// `s/\Q$template\E/$value/g` with a limit on the length of the result.
fn substitute(s: &str, template: &str, value: &str) -> Result<String> {
    let n = s.matches(template).count();
    let len = (s.len() - n * template.len()).saturating_add(n.saturating_mul(value.len()));
    if len > MAX_EXPANDED_LEN.max(s.len()) {
        return Err(circular(template));
    }
    Ok(s.replace(template, value))
}

fn parse_field(
    cx: &Ctx,
    value: &V,
    key: &str,
    parent_node_name: Option<&str>,
    node: &V,
    curr: &V,
    depth: usize,
) -> Result<V> {
    static COUNTER: LazyLock<Option<Regex>> =
        LazyLock::new(|| Regex::new(r"counter\([\t-\r ]*(.+?)[\t-\r ]*\)").ok());
    static VAR: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"var[\t-\r ]*\(").ok());

    if value.is_undef() {
        return Err(fatal_error(
            cx,
            "configuration",
            "undefined_string",
            &[key.into(), parent_node_name.unwrap_or("_root").into()],
        ));
    }
    let orig = value.str();
    if !orig.contains('(') {
        return Ok(value.clone());
    }
    let mut s = orig.to_string();

    // replace counters
    // counter(NAME)
    let mut n = 0;
    while let Some(c) = COUNTER.as_ref().and_then(|r| r.captures(&s)) {
        n += 1;
        if n > MAX_EXPANSIONS {
            return Err(circular(&c[0]));
        }
        let new = get_counter(cx, &c[1])?;
        dbg_group!(cx, "counter", "fetch", &c[0], &c[1], &new);
        s = substitute(&s, &c[0], &new.str())?;
    }

    // replace configuration field
    // conf(LEAF,LEAF,...)
    s = parse_conf_fn(cx, &s, node, curr)?;

    if parent_node_name != Some("rule") && !VAR.as_ref().is_some_and(|r| r.is_match(&s)) {
        s = eval_conf(cx, s, depth)?;
    }
    Ok(if s == orig { value.clone() } else { s.into() })
}

/// Replace `conf(a,b)` and `optconf(a,b)` with the parameter's value; `conf(.,a)` looks in the
/// current block and its parents. `node` and `curr` are undef outside of a configuration block.
/// References to values that contain `eval()` or `var()` are left alone.
pub(crate) fn parse_conf_fn(cx: &Ctx, s: &str, node: &V, curr: &V) -> Result<String> {
    static CONF: LazyLock<Option<Regex>> =
        LazyLock::new(|| Regex::new(r"(opt)?conf\([\t-\r ]*([^()]+?)[\t-\r ]*\)").ok());
    let mut s = s.to_string();
    let mut pos = 0;
    let mut n = 0;
    while let Some(c) = CONF.as_ref().and_then(|r| r.captures_at(&s, pos)) {
        let (template, checkonly, leaf) = (&c[0], c.get(1).is_some(), &c[2]);
        let mut path: Vec<&str> = leaf
            .split(',')
            .map(|l| l.trim_matches(|c| matches!(c, '\t'..='\r' | ' ')))
            .collect();
        while path.last().is_some_and(|p| p.is_empty()) {
            path.pop();
        }
        let new = match path[..] {
            [".", name] if curr.exists(name) => curr.get(name),
            [".", name] => node.get(name),
            _ => cx.fetch_conf(&path),
        };
        dbg_group!(cx, "conf", "fetch", template, path.join(","), &new);
        let new = match new.opt_str() {
            None if !checkonly => {
                return Err(fatal_error(
                    cx,
                    "configuration",
                    "no_such_conf_item",
                    &[template.into(), leaf.into()],
                ));
            }
            None => SmolStr::new_static("undef"),
            Some(v) if v.contains("var(") || v.contains("eval(") => {
                pos = c.get(0).map_or(s.len(), |m| m.end());
                continue;
            }
            Some(v) => v,
        };
        n += 1;
        if n > MAX_EXPANSIONS {
            return Err(circular(template));
        }
        let next = if checkonly {
            substitute(&s, template, &new)?
        } else {
            // conf(x) must not match inside optconf(x)
            let t = substitute(&s, &format!("opt{template}"), &new)?;
            substitute(&t, template, &new)?
        };
        s = next;
        pos = 0;
    }
    Ok(s)
}

/// Evaluate every `eval(...)`.
fn eval_conf(cx: &Ctx, mut s: String, depth: usize) -> Result<String> {
    let mut n = 0;
    while s.contains("eval")
        && let Some((template, arg)) = extract_balanced(&s, "eval", '(', ')')
    {
        n += 1;
        if n > MAX_EXPANSIONS || depth > MAX_EVAL_DEPTH {
            return Err(circular(&s));
        }
        let nested = ["eval", "counter", "conf"]
            .iter()
            .any(|f| arg.contains(f) && extract_balanced(&arg, f, '(', ')').is_some());
        let for_eval = if nested {
            let u = V::Undef;
            parse_field(cx, &arg.into(), "", None, &u, &u, depth + 1)?
                .str()
                .to_string()
        } else {
            arg
        };
        let value = crate::perl::eval::eval(&for_eval, &mut || cx.rand()).map_err(|e| {
            fatal_error(
                cx,
                "rules",
                "parse_error",
                &[for_eval.as_str().into(), e.into()],
            )
        })?;
        let Some((a, b)) = find_call(&s, "eval", &template) else {
            return Ok(s);
        };
        let value = value.str();
        if value.len() > MAX_EXPANDED_LEN {
            return Err(circular(&s));
        }
        s.replace_range(a..b, &value);
    }
    Ok(s)
}

/// Byte range of the first `/$name\s*\Q$args\E/`.
fn find_call(s: &str, name: &str, args: &str) -> Option<(usize, usize)> {
    s.match_indices(name).find_map(|(i, _)| {
        let rest = s[i + name.len()..].trim_start_matches(|c| matches!(c, '\t'..='\r' | ' '));
        rest.starts_with(args)
            .then(|| (i, s.len() - rest.len() + args.len()))
    })
}

// ---- load ------------------------------------------------------------------------------------

/// `loadconfiguration($file)`: parse into `cx.conf`.
pub(crate) fn loadconfiguration(cx: &Ctx, arg: &str) -> Result<()> {
    let new = loadconfiguration_return(cx, arg)?;
    if let (V::Hash(conf), V::Hash(new)) = (&cx.conf, &new) {
        conf.swap(new);
    }
    Ok(())
}

/// `loadconfiguration($file, 1)`: parse and return without touching `cx.conf`.
pub(crate) fn loadconfiguration_return(cx: &Ctx, arg: &str) -> Result<V> {
    dbg_group!(cx, "conf", "looking for conf file", arg);
    let app = super::constants::APP_NAME;
    let bins = cx.realbin();
    let mut possibilities = vec![arg.to_string()];
    for bin in &bins {
        possibilities.extend(
            ["", "..", "etc", "../etc"]
                .iter()
                .map(|d| catfile(&format!("{bin}/{d}"), arg)),
        );
    }
    if let Ok(user) = std::env::var("LOGNAME") {
        possibilities.push(format!("/home/{user}/.{app}.conf"));
    }
    for bin in &bins {
        possibilities.extend(
            ["", "etc", "../etc"]
                .iter()
                .map(|d| catfile(&format!("{bin}/{d}"), &format!("{app}.conf"))),
        );
    }
    let Some(file) = possibilities.into_iter().find(|f| cx.file_exists(f)) else {
        return Err(fatal_error(cx, "configuration", "missing", &[arg.into()]));
    };
    dbg_group!(cx, "summary", "found conf file", &file);

    let dir = dirname(&file);
    let mut configpath = vec![dir.to_string(), format!("{dir}/etc")];
    for bin in &bins {
        configpath.extend([
            format!("{bin}/etc"),
            format!("{bin}/../etc"),
            format!("{bin}/.."),
            bin.clone(),
        ]);
    }

    let read_error = RefCell::new(None);
    let open = |name: &str| {
        let path = std::iter::once(name.to_string())
            .chain(configpath.iter().map(|d| catfile(d, name)))
            .find(|f| cx.file_exists(f))?;
        match cx.read_file(&path) {
            Ok(bytes) => Some((path, bytes)),
            Err(e) => {
                *read_error.borrow_mut() = Some(e);
                None
            }
        }
    };
    config_general::parse(&file, &open).map_err(|msg| {
        if let Some(e) = read_error.take() {
            e
        } else if msg.contains("does not exist within ConfigPath") {
            fatal_error(
                cx,
                "configuration",
                "cannot_find_include",
                &[configpath.join("\n").into(), msg.into()],
            )
        } else {
            fatal_error(cx, "configuration", "cannot_parse_file", &[msg.into()])
        }
    })
}

/// `File::Basename::dirname` of a file.
fn dirname(file: &str) -> &str {
    match file.rsplit_once('/') {
        None => ".",
        Some((d, _)) => match d.trim_end_matches('/') {
            "" => "/",
            d => d,
        },
    }
}

/// `File::Spec::Functions::catfile`: join and drop empty and `.` components.
fn catfile(dir: &str, file: &str) -> String {
    let joined = format!("{dir}/{file}");
    let parts: Vec<&str> = joined
        .split('/')
        .filter(|p| !p.is_empty() && *p != ".")
        .collect();
    let root = if joined.starts_with('/') { "/" } else { "" };
    format!("{root}{}", parts.join("/"))
}

pub(crate) fn validateconfiguration(cx: &Ctx) -> Result<()> {
    let conf = &cx.conf;
    if conf.get("chromosomes_display_default").is_undef() {
        conf.set("chromosomes_display_default", 1.0);
    }
    for key in ["chromosomes_units", "svg_font_scale"] {
        conf.set(key, conf.get(key).or(1.0));
    }

    if !conf.get("karyotype").truthy() {
        return Err(fatal_error(cx, "configuration", "no_karyotype", &[]));
    }
    for block in ["ideogram", "image", "colors", "fonts"] {
        if !conf.get(block).is_hash() {
            return Err(fatal_error(
                cx,
                "configuration",
                "no_block",
                &[block.into()],
            ));
        }
    }

    let image = conf.get("image");
    for key in [
        "image_map_name",
        "image_map_use",
        "image_map_file",
        "image_map_missing_parameter",
    ] {
        image.set(key, image.get(key).or(conf.get(key)));
    }
    image.set("24bit", 1.0);
    for key in ["png", "svg"] {
        if conf.exists(key) {
            image.set(key, conf.get(key));
        }
    }
    for (key, alt) in [("outputfile", "file"), ("outputdir", "dir")] {
        let v = conf.get(key).or(conf.get(alt));
        if v.truthy() {
            image.set(alt, v);
        }
    }
    let background = conf.get("background");
    if background.truthy() {
        image.set("background", background);
    }

    let mut angle_offset = image.get("angle_offset").num();
    if angle_offset > 0.0 {
        if angle_offset.is_infinite() {
            return Err(Error::other("angle_offset", "angle_offset is not finite"));
        }
        if angle_offset > 3.6e6 {
            angle_offset %= 360.0;
        }
        while angle_offset > 0.0 {
            angle_offset -= 360.0;
        }
        image.set("angle_offset", angle_offset);
    }

    // Make sure these fields are initialized
    for f in ["chromosomes", "chromosomes_breaks", "chromosomes_radius"] {
        if conf.get(f).is_undef() {
            conf.set(f, "");
        }
    }
    Ok(())
}

// ---- counters --------------------------------------------------------------------------------

fn get_counter(cx: &Ctx, counter: &str) -> Result<V> {
    let v = cx.conf.path(&["counter", counter]);
    if v.is_undef() {
        return Err(fatal_error(
            cx,
            "configuration",
            "no_counter",
            &[counter.into()],
        ));
    }
    Ok(v)
}

/// Assign `$CONF{counter}{$counter}`.
fn store_counter(cx: &Ctx, counter: &str, value: V) -> Result<()> {
    let c = cx.conf.get("counter");
    if c.defined() && !c.is_hash() {
        return Err(Error::other(
            "counter",
            "The parameter [counter] conflicts with the block of the same name that holds the counters.",
        ));
    }
    cx.conf.set_path(&["counter", counter], value);
    Ok(())
}

fn counter_name(counter: Option<&str>) -> Result<&str> {
    counter.ok_or_else(|| {
        Error::other(
            "counter",
            "A counter set outside of any block must be named, as in init_counter = NAME:VALUE.",
        )
    })
}

fn increment_counter(cx: &Ctx, counter: Option<&str>, value: &V) -> Result<()> {
    init_counter(cx, counter, &0.0.into())?;
    let counter = counter_name(counter)?;
    if value.defined() {
        cx.counter.set_path(&[counter, "increment"], value.clone());
        let now = cx.conf.path(&["counter", counter]).num() + value.num();
        store_counter(cx, counter, now.into())?;
        dbg_group!(
            cx,
            "counter",
            "incrementing counter",
            counter,
            value,
            "now",
            now
        );
    }
    Ok(())
}

fn set_counter(cx: &Ctx, counter: Option<&str>, value: &V) -> Result<()> {
    let counter = counter_name(counter)?;
    if value.defined() {
        store_counter(cx, counter, value.clone())?;
        dbg_group!(cx, "counter", "set counter", counter, value);
    }
    Ok(())
}

fn init_counter(cx: &Ctx, counter: Option<&str>, value: &V) -> Result<()> {
    let counter = counter_name(counter)?;
    if cx.counter_seen.borrow_mut().insert(counter.to_string()) && value.defined() {
        store_counter(cx, counter, value.clone())?;
        dbg_group!(cx, "counter", "init counter", counter, "with value", value);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn load(conf: &str) -> Ctx {
        let files = [("t.conf".to_string(), conf.as_bytes().into())].into();
        let cx = Ctx::new(files, false);
        loadconfiguration(&cx, "t.conf").unwrap();
        cx
    }
    fn populate(conf: &str) -> Result<Ctx> {
        let cx = load(&format!("housekeeping = yes\n{conf}"));
        populateconfiguration(&cx)?;
        Ok(cx)
    }

    // Expected values in these tests are from upstream.
    #[test]
    fn counters_and_conf() {
        let cx = populate(
            "<plots>\ntype = line\ninit_counter = foo:3,bar:2\n\
             <plot>\nb = counter(plot) counter(foo) counter(line)\npost_increment_counter = foo:2\n</plot>\n\
             <plot>\ntype = tile\nb = counter(plot) counter(foo) counter(tile)\ny = conf(.,type) conf( plots , type )\n</plot>\n\
             <plot>\npre_increment_counter = 5\nb = counter(plot)\n</plot>\n\
             <plot>\npre_set_counter = plot:100\nb = counter(plot)\n</plot>\n</plots>\n",
        )
        .unwrap();
        let plots = cx.conf.path(&["plots", "plot"]).list();
        let b: Vec<_> = plots.iter().map(|p| p.get("b").str()).collect();
        assert_eq!(b, ["0 3 0", "1 5 0", "7", "100"]);
        assert!(plots[1].get("y").eq_str("tile line"));
    }

    #[test]
    fn zero_increment() {
        // Upstream ignores the 0 and increments by 1.
        let cx = populate(
            "<plots>\n<plot>\npost_increment_counter = 0\n</plot>\n<plot>\nb = counter(plot)\n</plot>\n</plots>\n",
        )
        .unwrap();
        assert!(cx.conf.path(&["plots", "plot"]).at(1).get("b").eq_str("0"));
    }

    #[test]
    fn overrides_and_merge() {
        let cx = populate(
            "<ideogram>\nr* = 1\nr** = 2\nlabel_tangential = yes\nu = undefined\n<spacing>\ndefault = 1\n</spacing>\n</ideogram>\n\
             <ideogram>\nr = 3\n<spacing>\nbreak = 2\n</spacing>\n</ideogram>\n",
        )
        .unwrap();
        assert_eq!(
            format!("{:?}", cx.conf.get("ideogram")),
            r#"{"label_parallel": 1, "label_tangential": 1, "r": "2", "spacing": {"break": "2", "default": 1}, "u": undef}"#
        );
    }

    #[test]
    fn options() {
        let cx = load("housekeeping = 1\ndebug_group = summary,output\n<image>\n</image>\n");
        cx.opt.set("debug_group", "+a,-summary");
        cx.opt
            .set("param", vec!["image/file=q.png".into(), "x=no".into()]);
        populateconfiguration(&cx).unwrap();
        assert!(cx.conf.get("debug_group").eq_str("a,output"));
        assert!(cx.conf.path(&["image", "file"]).eq_str("q.png"));
        assert!(cx.conf.get("x").eq_str("0"));
        cx.opt.set("cdump", ":image|file");
        assert_eq!(
            dump_config(&cx).unwrap_or_default(),
            "$CONF:image|file1 = {\n                      image => {\n                                 file => 'q.png'\n                               }\n                    };\n"
        );
        cx.opt.set("param", vec!["nope/x=1".into()]);
        assert_eq!(
            populateconfiguration(&cx).unwrap_err().id,
            "parampath_missing"
        );
    }

    #[test]
    fn errors() {
        let id = |c: &str| populate(c).err().map(|e| e.id).unwrap_or_default();
        assert_eq!(id("a = conf(b)\n"), "no_such_conf_item");
        assert_eq!(id("a = optconf(b)\n"), "");
        assert_eq!(id("a = counter(b)\n"), "no_counter");
        assert_eq!(id("a = 1\na = 2\n"), "multivalue");
        assert_eq!(id("a b = 1\n"), "multi_word_key");
        assert_eq!(id("abc\n"), "undefined_string");
        // Upstream never returns for these.
        assert_eq!(id("a = conf(a)\n"), "circular_reference");
        assert_eq!(
            id("a = conf(b) conf(b)\nb = conf(a) conf(a)\n"),
            "circular_reference"
        );
        assert_eq!(
            id("init_counter = c:counter(c)counter(c)\nx = counter(c)\n"),
            "circular_reference"
        );
        let cx = Ctx::new(Default::default(), false);
        let e = loadconfiguration(&cx, "no/such.conf").unwrap_err();
        assert_eq!(e.id, "missing");
    }

    #[test]
    fn lists() {
        let cx = Ctx::new(Default::default(), false);
        let l = "hs1:0.5; hs2=0.25,hs3";
        assert_eq!(
            format!("{:?}", make_parameter_list_hash(&cx, l).unwrap()),
            r#"{"hs1": "0.5", "hs2": "0.25", "hs3": undef}"#
        );
        assert!(make_parameter_list_hash(&cx, "a:1;a:2").is_err());
        assert_eq!(make_parameter_list_array(&cx, l).unwrap().len(), 3);
        assert_eq!(
            parse_var_value(&cx, "a=b= c").unwrap(),
            ("a=b".into(), "c".into())
        );
        assert!(parse_var_value(&cx, "abc").is_err());
    }

    #[test]
    fn embedded_etc() {
        let cx = load(
            "karyotype = k\n<<include etc/housekeeping.conf>>\n<<include etc/colors_fonts_patterns.conf>>\n<ideogram>\n</ideogram>\n<image>\nangle_offset = 750.5\n</image>\n",
        );
        populateconfiguration(&cx).unwrap();
        validateconfiguration(&cx).unwrap();
        assert!(cx.conf.path(&["image", "angle_offset"]).eq_str("-329.5"));
        assert!(cx.conf.path(&["colors", "red"]).defined());
    }
}
