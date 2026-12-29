//! Circos::Rule.
use super::ctx::Ctx;
use super::datapoint::apply_filter;
use super::debug::dbg_group;
use super::error::{Error, Result, fatal_error};
use super::expression::{eval_expression, format_condition};
use super::utils::{make_list, not_defined_or_one, seek_parameter};
use crate::perl::V;
use smol_str::SmolStr;

/// Jumps (`goto`, `restart`) allowed per data point before the rules are taken to be circular.
const MAX_JUMPS: usize = 10_000;

/// Rules sorted by decreasing `importance`, those without it last.
pub(crate) fn make_rule_list(cx: &Ctx, conf_leaf: &V) -> Result<Vec<V>> {
    let rules = make_list(conf_leaf);
    if let Some(r) = rules.iter().find(|r| !r.is_hash()) {
        return Err(Error::other(
            "bad_rule",
            format!("Expected a <rule> block but saw [{}].", r.str()),
        ));
    }
    let (mut rules, rest): (Vec<V>, Vec<V>) = rules
        .into_iter()
        .partition(|r| r.get("importance").defined());
    rules.sort_by(|a, b| {
        let key = |r: &V| r.get("importance").num();
        // total_cmp, but 0 and -0 are equal
        (key(b) + 0.0).total_cmp(&(key(a) + 0.0))
    });
    rules.extend(rest);
    for (i, rule) in rules.iter().enumerate() {
        if !rule.exists("condition") && !rule.exists("flow") {
            return Err(fatal_error(
                cx,
                "rule",
                "no_condition_no_flow",
                &[format!("{rule:?}").into()],
            ));
        }
        if !rule.get("tag").defined() {
            dbg_group!(cx, "rule", format!("assigning auto rule tag [{i}]"));
            rule.set("tag", i);
        }
        let param = match rule.get("__param") {
            p if p.is_hash() => p,
            _ => V::hash(),
        };
        rule.set("__param", &param);
        for key in rule.keys() {
            if !matches!(
                key.as_str(),
                "condition" | "importance" | "tag" | "flow" | "__param"
            ) {
                param.set(&key, param.get(&key).num() + 1.0);
            }
        }
    }
    Ok(rules)
}

/// What to do once a rule has been tested.
enum Next {
    Rule,
    /// Start again from the first rule.
    Restart,
    Point,
}

pub(crate) fn apply_rules_to_track(
    cx: &Ctx,
    track: &V,
    rules: &[V],
    param_path: &[V],
) -> Result<()> {
    let points = if track.exists("__data") {
        track.get("__data").list()
    } else {
        track.list()
    };
    let track_rules = track.get("rules");
    // Flows do not depend on the point.
    let flows: Vec<Vec<SmolStr>> = rules
        .iter()
        .map(|r| {
            let f = seek_parameter("flow", &[r.clone(), track_rules.clone()]);
            make_list(&f).iter().map(V::str).collect()
        })
        .collect();
    let mut goto_rule_tag: Option<SmolStr> = None;
    let mut path = Vec::with_capacity(param_path.len() + 1);
    for point in &points {
        path.clear();
        path.push(point.clone());
        path.extend_from_slice(param_path);
        let mut have_restarted = false;
        let mut jumps = 0;
        'chain: loop {
            for (rule, flows) in rules.iter().zip(&flows) {
                if let Some(tag) = &goto_rule_tag {
                    if !rule.get("tag").eq_str(tag) {
                        dbg_group!(
                            cx,
                            "rule",
                            format!(
                                "going to rule [{tag}] and skipping rule [{}]",
                                rule.get("tag").str()
                            )
                        );
                        continue;
                    }
                    dbg_group!(cx, "rule", format!("found rule [{tag}]"));
                    goto_rule_tag = None;
                }
                let condition = rule.get("condition");
                let mut pass = condition.defined();
                match &condition {
                    V::Arr(_) => {
                        for c in condition.list().iter().filter(|c| c.defined()) {
                            pass = pass && test_rule(cx, point, c, &path)?;
                        }
                    }
                    c => pass = pass && test_rule(cx, point, c, &path)?,
                }
                if pass {
                    apply_rule_to_point(cx, point, rule, &path)?;
                }
                match next_step(
                    cx,
                    rule,
                    flows,
                    pass,
                    &mut goto_rule_tag,
                    &mut have_restarted,
                )? {
                    Next::Rule => {}
                    Next::Point => break 'chain,
                    Next::Restart => {
                        jumps += 1;
                        if jumps > MAX_JUMPS {
                            return Err(Error::other(
                                "rule_loop",
                                format!(
                                    "The flow parameters of the rules never end; last saw rule [{}].",
                                    rule.get("tag").str()
                                ),
                            ));
                        }
                        continue 'chain;
                    }
                }
            }
            break;
        }
        if let Some(tag) = goto_rule_tag {
            return Err(fatal_error(cx, "rule", "bad_tag", &[tag.into()]));
        }
        if have_restarted {
            for r in rules {
                r.delete("restart");
            }
        }
    }
    Ok(())
}

/// Interpret the `flow` parameters of a rule.
fn next_step(
    cx: &Ctx,
    rule: &V,
    flows: &[SmolStr],
    pass: bool,
    goto_rule_tag: &mut Option<SmolStr>,
    have_restarted: &mut bool,
) -> Result<Next> {
    if flows.is_empty() {
        return Ok(if pass {
            dbg_group!(cx, "rule", "quitting rule chain");
            Next::Point
        } else {
            dbg_group!(cx, "rule", "trying next rule");
            Next::Rule
        });
    }
    for flow in flows {
        dbg_group!(cx, "rule", "parsing flow", flow);
        let bad_flow = || {
            fatal_error(
                cx,
                "rules",
                "flow_syntax_error",
                &[flow.into(), rule.get("tag")],
            )
        };
        let words: Vec<&str> = flow.split_whitespace().collect();
        // "... if true" and "... if false" depend on the outcome of the rule
        let toggle_flow = match words.last() {
            _ if !words.iter().skip(1).any(|w| *w == "if") => true,
            Some(&"true") => pass,
            Some(&"false") => !pass,
            _ => return Err(bad_flow()),
        };
        dbg_group!(cx, "rule", "rule pass", pass, "flow", toggle_flow);
        if flow.starts_with("stop") {
            if toggle_flow {
                return Ok(Next::Point);
            }
        } else if flow.starts_with("goto") {
            if toggle_flow {
                let tag = *words.get(1).ok_or_else(bad_flow)?;
                *goto_rule_tag = Some(tag.into());
                dbg_group!(cx, "rule", format!("goto to rule [{tag}]"));
                return Ok(Next::Restart);
            }
        } else if flow.starts_with("restart") {
            if toggle_flow {
                if rule.get("restart").truthy() {
                    dbg_group!(
                        cx,
                        "rule",
                        "cannot restart from rule more than once - quitting rule chain"
                    );
                    return Ok(Next::Point);
                }
                rule.set("restart", 1);
                *have_restarted = true;
                dbg_group!(cx, "rule", "restarting rule chain");
                return Ok(Next::Restart);
            }
        } else if flow.starts_with("continue") {
            if toggle_flow {
                dbg_group!(cx, "rule", "continuing to next rule");
                return Ok(Next::Rule);
            }
        } else {
            return Err(bad_flow());
        }
    }
    Ok(Next::Rule)
}

/// `path` starts with `point`.
fn apply_rule_to_point(cx: &Ctx, point: &V, rule: &V, path: &[V]) -> Result<()> {
    let data_field = |p: &str| matches!(p, "chr" | "start" | "end" | "value" | "rev");
    let data = point.get("data");
    let overwrite = not_defined_or_one(&rule.get("overwrite"));
    // All values are computed before any is assigned, so that they refer to the same point.
    let mut values = Vec::new();
    for param in rule.get("__param").keys() {
        let mut value = rule.get(&param);
        dbg_group!(cx, "rule", "applying rule var", &param, "value", &value);
        if value.defined() {
            value = eval_expression(cx, point, &value, path, false)?;
            dbg_group!(cx, "rule", "parsed var", &param, "value", &value);
        }
        values.push((param, value));
    }
    for (param, value) in values {
        if param == "minsize" {
            apply_filter(cx, "minsize", value.num(), point)?;
            continue;
        }
        let target = if data_field(&param) {
            data.at(0)
        } else {
            let p = point.get("param");
            if !p.is_hash() {
                point.set("param", V::hash());
            }
            point.get("param")
        };
        if value.is_undef() || value.eq_str("undef") {
            let root = param.trim_end_matches(|c: char| c.is_ascii_digit());
            if root == "start" || root == "end" {
                return Err(fatal_error(cx, "rule", "cannot_undefine", &[param.into()]));
            }
            target.set(&param, V::Undef);
            continue;
        }
        if !overwrite && target.exists(&param) {
            continue;
        }
        // chr1, start2, ... address one end of a link
        let end = match param.as_bytes() {
            [.., n @ (b'1' | b'2')] if data.len() == 2 => param
                .get(..param.len() - 1)
                .filter(|f| data_field(f))
                .map(|f| (f, usize::from(*n - b'1'))),
            _ => None,
        };
        match end {
            Some((field, i)) => {
                let d = data.at(i);
                d.set_path(&["param", "_modpos"], 1);
                d.set(field, value);
            }
            None => target.set(&param, value),
        }
    }
    Ok(())
}

fn test_rule(cx: &Ctx, point: &V, condition: &V, path: &[V]) -> Result<bool> {
    for c in make_list(condition) {
        let cfmt = format_condition(&c.str());
        let pass = eval_expression(cx, point, &cfmt.into(), path, true)?.truthy();
        dbg_group!(
            cx,
            "rule",
            format!("condition [{}] pass", condition.str()),
            if pass { "PASS" } else { "FAIL" }
        );
        if !pass {
            return Ok(false);
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::circos::utils::make_set;

    /// `key=value` pairs separated by `;`
    fn rule(s: &str) -> V {
        let h = V::hash();
        for kv in s.split(';') {
            let (k, v) = kv.split_once('=').unwrap();
            h.set(k, v);
        }
        h
    }
    /// Apply the rules to links hs1:10-20 hs2:500-520 with value 1, 2 and 3.
    fn apply(rules: &[&str]) -> Result<Vec<String>> {
        let cx = Ctx::new(Default::default(), false);
        let links = (1..=3).map(|i| {
            let end = |chr: &str, a: i32, b: i32| {
                let set = make_set(&cx, &a.into(), &b.into(), false).unwrap();
                V::hash_of([
                    ("chr", chr.into()),
                    ("start", a.into()),
                    ("end", b.into()),
                    ("set", set.into()),
                    ("value", i.into()),
                ])
            };
            V::hash_of([
                (
                    "data",
                    V::arr(vec![end("hs1", 10, 20), end("hs2", 500, 520)]),
                ),
                ("param", V::hash()),
            ])
        });
        let track = V::hash_of([("__data", V::arr(links.collect()))]);
        let conf = V::arr(rules.iter().map(|r| rule(r)).collect());
        track.set("rules", V::hash_of([("rule", conf.clone())]));
        let list = make_rule_list(&cx, &conf)?;
        apply_rules_to_track(&cx, &track, &list, std::slice::from_ref(&track))?;
        let show = |h: V| {
            let kv = h.keys().into_iter().map(|k| match h.get(&k) {
                V::Set(s) => s.run_list().to_string(),
                v if v.is_hash() => format!("{k}+"),
                V::Undef => format!("{k}=undef"),
                v => format!("{k}={}", v.str()),
            });
            kv.collect::<Vec<_>>().join(",")
        };
        Ok(track
            .get("__data")
            .list()
            .iter()
            .map(|p| {
                format!(
                    "{} {} {}",
                    show(p.get("data").at(0)),
                    show(p.get("data").at(1)),
                    show(p.get("param"))
                )
            })
            .collect())
    }
    const E1: &str = "chr=hs1,end=20,10-20,start=10,value=";
    const E2: &str = "chr=hs2,end=520,500-520,start=500,value=";
    fn params(rules: &[&str]) -> Vec<String> {
        let r = apply(rules).unwrap();
        r.iter()
            .enumerate()
            .map(|(i, s)| {
                let i = i + 1;
                s.strip_prefix(&format!("{E1}{i} {E2}{i} "))
                    .unwrap()
                    .to_string()
            })
            .collect()
    }

    // Expected values are from Circos::Rule.
    #[test]
    fn order_and_flow() {
        assert_eq!(
            params(&[
                "condition=1;color=red",
                "condition=var(value) > 2;importance=5;color=eval('b'.var(value))",
                "condition=1;importance=10;thickness=3;flow=continue",
            ]),
            [
                "color=red,thickness=3",
                "color=red,thickness=3",
                "color=b3,thickness=3"
            ]
        );
        assert_eq!(
            params(&[
                "condition=var(value) > 2;flow=goto last if true;a=1",
                "condition=1;b=1;flow=continue",
                "condition=1;tag=last;c=1",
            ]),
            ["b=1,c=1", "b=1,c=1", "a=1,c=1"]
        );
        assert_eq!(
            params(&[
                "condition=var(value) == 1;flow=stop if false;x=1",
                "condition=1;y=2",
            ]),
            ["x=1,y=2", "", ""]
        );
    }
    #[test]
    fn restart_once() {
        let r = apply(&[
            "condition=var(value1) < 3;value=eval(var(value1)+1);flow=restart if true",
            "condition=1;done=yes",
        ]);
        let done = |v: i32, i: i32| format!("{E1}{v} {E2}{i} done=yes");
        assert_eq!(
            r.unwrap(),
            [format!("{E1}3 {E2}1 "), done(3, 2), done(3, 3)]
        );
    }
    #[test]
    fn data_fields() {
        let r =
            apply(&["condition=1;start1=5;end2=eval(var(end2)+10);chr=hsX;show=undef;value=undef"]);
        assert_eq!(
            r.unwrap()[0],
            "chr=hsX,end=20,param+,10-20,start=5,value=undef chr=hs2,end=530,param+,500-520,start=500,value=1 show=undef"
        );
        let r = apply(&["condition=1;overwrite=0;value=9;color=blue;start=3"]);
        assert_eq!(r.unwrap()[1], format!("{E1}2 {E2}2 color=blue,overwrite=0"));
        let r = apply(&["condition=1;minsize=100"]);
        assert_eq!(
            r.unwrap()[2],
            "chr=hs1,end=99,0-99,start=0,value=3 chr=hs2,end=560,461-560,start=461,value=3 "
        );
    }
    #[test]
    fn bad_rules_are_errors() {
        let id = |r: &[&str]| apply(r).unwrap_err().id;
        assert_eq!(id(&["color=red"]), "no_condition_no_flow");
        assert_eq!(id(&["condition=1;flow=goto x"]), "bad_tag");
        assert_eq!(id(&["condition=1;tag=x;flow=goto x"]), "rule_loop");
        assert_eq!(id(&["condition=1;flow=hop"]), "flow_syntax_error");
        assert_eq!(id(&["condition=1;start=undef"]), "cannot_undefine");
        assert_eq!(id(&["condition=1 +"]), "parse_error");
    }
}
