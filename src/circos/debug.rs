//! Circos::Debug. Timers only feed `-debug_group timer`, so they are not carried over at the
//! call sites; see DEVIATIONS.md.
use super::ctx::Ctx;
use super::error::{Result, fatal_error, warning};
use crate::perl::V;

pub(crate) const DEFAULT_DEBUG_GROUPS: &[&str] = &[
    "summary",
    "output",
    "image",
    "layer",
    "io",
    "karyotype",
    "timer",
];
pub(crate) const DEFAULT_GROUPS: &[&str] = &["summary", "output"];
pub(crate) const DEBUG_GROUPS: &[&str] = &[
    "angle",
    "anglepos",
    "axis",
    "band",
    "background",
    "bezier",
    "brush",
    "cache",
    "chrfilter",
    "color",
    "conf",
    "counter",
    "cover",
    "eval",
    "font",
    "heatmap",
    "ideogram",
    "image",
    "io",
    "karyotype",
    "layer",
    "legend",
    "link",
    "output",
    "parse",
    "png",
    "rule",
    "scale",
    "spacing",
    "stats",
    "summary",
    "svg",
    "text",
    "textplace",
    "tick",
    "tile",
    "timer",
    "unit",
    "url",
    "zoom",
];

/// Resolve `-debug`, `-debug_group` and `-timer` into `$CONF{debug_group}`. False if the groups
/// were listed instead, after which upstream exits.
pub(crate) fn register_debug_groups(cx: &Ctx) -> Result<bool> {
    let opt = &cx.opt;
    let base = if opt.get("debug").truthy() {
        DEFAULT_DEBUG_GROUPS
    } else {
        DEFAULT_GROUPS
    };
    let mut group: std::collections::BTreeSet<String> =
        base.iter().map(|s| s.to_string()).collect();
    let dg = opt.get("debug_group");
    if dg.truthy() {
        let dg = dg.str();
        if !dg.contains(['+', '-']) {
            group.clear();
        }
        for g in dg.split(',').filter(|g| !g.is_empty()) {
            let (add, name) = match g.strip_prefix('-') {
                Some(n) => (false, n),
                None => (true, g.strip_prefix('+').unwrap_or(g)),
            };
            if !DEBUG_GROUPS.contains(&name) && name != "_all" {
                return Err(fatal_error(
                    cx,
                    "configuration",
                    "no_debug_group",
                    &[g.into(), DEBUG_GROUPS.join(", ").into()],
                ));
            }
            if add {
                group.insert(name.to_string());
            } else {
                group.remove(name);
            }
        }
    } else if opt.exists("debug_group") {
        let info = |s: String| printinfo(cx, &[s.into()]);
        info("The following debug report groups are available. Those marked by * are on by default. Use with -debug_group".into());
        for g in DEBUG_GROUPS {
            let on = DEFAULT_DEBUG_GROUPS.contains(g);
            info(format!("{} {g}", if on { "*" } else { " " }));
        }
        return Ok(false);
    }
    if ["time", "timer", "timers"]
        .iter()
        .any(|k| opt.get(k).truthy())
    {
        group.insert("timer".into());
    }
    let joined = group.into_iter().collect::<Vec<_>>().join(",");
    cx.conf.set("debug_group", &joined);
    opt.set("debug_group", &joined);
    Ok(true)
}

/// Is any of the comma separated `group`s enabled? Cheap; guard expensive messages with it.
pub(crate) fn debug_or_group(cx: &Ctx, group: &str) -> bool {
    let key = cx.conf.get("debug_group");
    if !key.truthy() {
        return false;
    }
    let mut g = cx.debug_groups.borrow_mut();
    if !key.eq_str(&g.0) {
        let k = key.str();
        *g = (k.to_string(), k.split(',').map(str::to_string).collect());
    }
    g.1.contains("_all") || group.split(',').any(|x| g.1.contains(x))
}

fn list_as_string(cx: &Ctx, msg: &[V]) -> String {
    if msg.is_empty() {
        return cx
            .conf
            .get("debug_empty_text")
            .or("_emptylist_")
            .str()
            .to_string();
    }
    let sep = cx.conf.get("debug_word_separator").or(" ").str();
    let undef = cx.conf.get("debug_undef_text").or("_undef_").str();
    let words: Vec<_> = msg
        .iter()
        .map(|m| if m.defined() { m.str() } else { undef.clone() })
        .collect();
    words.join(sep.as_str())
}

pub(crate) fn printinfo(cx: &Ctx, msg: &[V]) {
    cx.printout(&list_as_string(cx, msg));
}

/// `printdebug_group`; prefer the `dbg_group!` macro, which skips formatting when disabled.
pub(crate) fn printdebug_group(cx: &Ctx, group: &str, msg: &[V]) {
    if debug_or_group(cx, group) {
        let t = cx.start.elapsed().as_secs_f64();
        cx.printout(&format!(
            "debuggroup {group} {t:.2}s {}",
            list_as_string(cx, msg)
        ));
    }
}

/// `printwarning(...)`: an error if `paranoid` is set.
pub(crate) fn printwarning(cx: &Ctx, msg: &[V]) -> Result<()> {
    let paranoid = cx.conf.get("paranoid").truthy();
    if paranoid || cx.conf.get("warnings").truthy() {
        warning(cx, "general", &[list_as_string(cx, msg).into()]);
    }
    if paranoid {
        return Err(fatal_error(cx, "warning", "paranoid", &[]));
    }
    Ok(())
}

/// `printdebug_group($group, ...)`: arguments are anything `Into<V>` and are only evaluated
/// when the group is enabled.
macro_rules! dbg_group {
    ($cx:expr, $group:expr $(, $arg:expr)* $(,)?) => {
        if $crate::circos::debug::debug_or_group($cx, $group) {
            $crate::circos::debug::printdebug_group($cx, $group, &[$($crate::perl::V::from($arg)),*]);
        }
    };
}
pub(crate) use dbg_group;
