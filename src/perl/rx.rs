//! Regex support. Patterns can come from user configuration, so Perl-only syntax
//! (look-around, backreferences) is accepted and invalid patterns are errors, not panics.
use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

/// Byte ranges of `$&, $1, $2, ...`.
pub(crate) type Spans = Vec<Option<(usize, usize)>>;

/// Told the work before it is done, in units of about 0.2 µs. May refuse.
type Charge<'a> = &'a mut dyn FnMut(usize) -> Result<(), String>;

/// Compiled regex.
pub(crate) struct Rx {
    kind: Kind,
    /// Approximate size in bytes.
    size: usize,
    /// Has `\b` or `\B`, which are slow on text that is not ASCII.
    boundary: bool,
    /// Bytes to search until the engine's cache of states is assumed to be filled.
    fresh: Cell<usize>,
}
enum Kind {
    /// Linear time.
    Plain(regex::Regex),
    /// Needs backtracking. The regexes are the same, but for the limit on steps.
    Backtrack {
        tiers: Box<[OnceCell<Option<fancy_regex::Regex>>; STEPS.len()]>,
        pattern: String,
        /// Bytes of text that a step may scan in 0.05 µs; None if it does not scan.
        scan: Option<usize>,
    },
}
/// Limits on backtracking steps, tried in turn so that ordinary searches are cheap.
const STEPS: [usize; 4] = [50, 1500, 8000, 50_000];
/// Bytes searched, at most, while the engine still builds its states.
const FRESH: usize = 1 << 15;

impl Rx {
    /// First match at or after `from`. Exceeding the backtracking limit is an error.
    pub fn search(&self, s: &str, from: usize, charge: Charge) -> Result<Option<Spans>, String> {
        let rest = s.len().saturating_sub(from);
        let fresh = self.fresh.get().min(rest);
        if fresh > 0 {
            charge(fresh * 3)?;
            self.fresh.set(self.fresh.get() - fresh);
            CACHE.with(|c| c.borrow_mut().bytes += fresh * 16);
        }
        let slow = self.boundary && !s.as_bytes().get(from..).unwrap_or_default().is_ascii();
        let slow = if slow { 32 } else { 1 };
        charge(20 + (rest * slow / 256).saturating_mul(1 + self.size / 8192))?;
        let (tiers, pattern, scan) = match &self.kind {
            Kind::Plain(re) => {
                return Ok(if re.captures_len() == 1 {
                    re.find_at(s, from)
                        .map(|m| vec![Some((m.start(), m.end()))])
                } else {
                    re.captures_at(s, from)
                        .map(|c| c.iter().map(|m| m.map(|m| (m.start(), m.end()))).collect())
                });
            }
            Kind::Backtrack {
                tiers,
                pattern,
                scan,
            } => (tiers, pattern, *scan),
        };
        let scan = scan.map_or(0, |n| rest * slow / n);
        let mut error = String::new();
        for (tier, steps) in tiers.iter().zip(STEPS) {
            charge((steps / 4).saturating_mul(1 + scan))?;
            if tier.get().is_none() {
                charge(self.size / 16)?;
                CACHE.with(|c| c.borrow_mut().bytes += self.size);
            }
            let re = tier
                .get_or_init(|| backtracking(pattern, steps).ok())
                .as_ref()
                .ok_or("invalid regular expression")?;
            match re.captures_from_pos(s, from) {
                Ok(c) => {
                    let spans = |c: fancy_regex::Captures| {
                        c.iter().map(|m| m.map(|m| (m.start(), m.end()))).collect()
                    };
                    return Ok(c.map(spans));
                }
                Err(e) => error = e.to_string(),
            }
        }
        Err(error)
    }
    fn first(&self, s: &str, from: usize) -> Option<Spans> {
        self.search(s, from, &mut |_| Ok(())).ok()?
    }
    /// `$s =~ /rx/`. A pattern that exceeds the backtracking limit counts as no match.
    pub fn is_match(&self, s: &str) -> bool {
        match &self.kind {
            Kind::Plain(re) => re.is_match(s),
            _ => self.first(s, 0).is_some(),
        }
    }
    /// Capture groups `[$&, $1, $2, ...]` of the first match.
    pub fn captures(&self, s: &str) -> Option<Vec<Option<String>>> {
        self.first(s, 0).map(|c| groups(s, &c))
    }
    /// Byte range of the first match at or after `from`.
    pub fn find_at(&self, s: &str, from: usize) -> Option<(usize, usize)> {
        self.first(s, from)?[0]
    }
    /// `s/rx/rep/` (or `/g` if `global`) with a literal replacement.
    pub fn replace_literal(&self, s: &str, rep: &str, global: bool) -> String {
        let (mut out, mut pos, mut last) = (String::with_capacity(s.len()), 0, 0);
        while pos <= s.len()
            && let Some((a, b)) = self.find_at(s, pos)
        {
            out.push_str(&s[last..a]);
            out.push_str(rep);
            last = b;
            pos = next_pos(s, a, b);
            if !global {
                break;
            }
        }
        out + &s[last..]
    }
}
/// The text of `spans`.
pub(crate) fn groups(s: &str, spans: &Spans) -> Vec<Option<String>> {
    let text = |m: &Option<(usize, usize)>| m.map(|(a, b)| s[a..b].to_string());
    spans.iter().map(text).collect()
}
/// Where the search for the match after `a..b` starts.
pub(crate) fn next_pos(s: &str, a: usize, b: usize) -> usize {
    if a < b {
        b
    } else {
        b + s[b..].chars().next().map_or(1, char::len_utf8)
    }
}

/// Limits on the size of a compiled pattern. The smallest that suffices is its assumed size.
const SIZES: [usize; 5] = [1 << 14, 1 << 16, 1 << 18, 1 << 20, MAX_SIZE];
const MAX_SIZE: usize = 10 << 20;

fn backtracking(p: &str, steps: usize) -> Result<fancy_regex::Regex, String> {
    fancy_regex::RegexBuilder::new(p)
        .backtrack_limit(steps)
        .build()
        .map_err(|e| e.to_string())
}
/// Estimates for a pattern: work of parsing it once, and size in bytes when compiled.
fn estimate(p: &str) -> (usize, usize) {
    // Part that is compiled separately, for look-around and references.
    const PART: usize = 40_000;
    let nocase = p.match_indices("(?").any(|(i, _)| {
        let mut flags = p[i + 2..].bytes().take_while(u8::is_ascii_alphabetic);
        flags.any(|c| c == b'i')
    });
    // Ignoring case goes through all characters of a range.
    let fold = |c: u32| match c {
        _ if !nocase => 5,
        0x1_0000.. => 100_000,
        0x800.. => 15_000,
        _ => 200,
    };
    let mut work = p.len();
    // Sizes of the open groups, and of the last atom, which a quantifier repeats.
    let mut groups: Vec<usize> = vec![0];
    let mut atom = 0usize;
    let mut set: Option<usize> = None;
    let mut i = 0;
    while let Some(c) = p[i..].chars().next() {
        i += c.len_utf8();
        let rest = &p[i..];
        let size = match c {
            '\\' => {
                let e = rest.chars().next().unwrap_or('\\');
                i += e.len_utf8();
                match e {
                    'p' | 'w' => {
                        work += if nocase { 2000 } else { 300 };
                        50_000
                    }
                    'D' | 'S' if set.is_none() => 4000,
                    'P' | 'W' | 'D' | 'S' => {
                        work += if set.is_some() { fold(0x1_0000) } else { 300 };
                        50_000
                    }
                    'd' => 4000,
                    's' | 'h' | 'v' => 1000,
                    'x' if set.is_some() => {
                        let hex = rest[1..]
                            .strip_prefix('{')
                            .and_then(|r| r.split('}').next());
                        let c = hex.and_then(|h| u32::from_str_radix(h.trim(), 16).ok());
                        work += fold(c.unwrap_or(0));
                        500
                    }
                    '1'..='9' | 'k' | 'g' if set.is_none() => PART,
                    _ => 50,
                }
            }
            '[' if set.is_none() => {
                set = Some(500);
                work += fold(0);
                i += rest.len() - rest.trim_start_matches('^').len();
                if p[i..].starts_with(']') {
                    i += 1;
                }
                continue;
            }
            ']' if set.is_some() => set.take().unwrap_or(0),
            '(' if set.is_none() => {
                let special = ["?=", "?!", "?<=", "?<!", "?>", "?("];
                let part = special.iter().any(|x| rest.starts_with(x));
                if let Some(g) = groups.last_mut() {
                    *g = g.saturating_add(atom);
                }
                atom = 0;
                groups.push(if part { PART } else { 100 });
                continue;
            }
            ')' if set.is_none() && groups.len() > 1 => {
                groups.pop().unwrap_or(0).saturating_add(atom)
            }
            '{' if set.is_none() => {
                let n = rest.split('}').next().unwrap_or("");
                let max = n
                    .split(',')
                    .filter_map(|n| n.trim().parse::<usize>().ok())
                    .max();
                if let Some(n) = max {
                    atom = atom.saturating_mul(n);
                    i += rest.find('}').map_or(0, |i| i + 1);
                    continue;
                }
                50
            }
            '.' if set.is_none() => 1000,
            c if set.is_some() && !c.is_ascii() => {
                work += fold(c as u32);
                500
            }
            _ => 50,
        };
        match &mut set {
            Some(s) => *s += size,
            None => {
                // At `)` the last atom is part of the group, which is the new one.
                if c != ')'
                    && let Some(g) = groups.last_mut()
                {
                    *g = g.saturating_add(atom);
                }
                atom = size;
            }
        }
    }
    let size = groups.into_iter().fold(atom, usize::saturating_add);
    (work, size)
}
fn compile(p: &str, charge: Charge) -> Result<Rx, String> {
    // Possessive quantifiers and a literal `{,` are something else to the `regex` crate.
    let special = ["++", "*+", "?+", "}+", "{,"].iter().any(|x| p.contains(x));
    let (work, estimate) = estimate(p);
    // References within look-around are slow, and their steps are not counted.
    let nested = ["(?=", "(?!", "(?<", "(?>"].iter().any(|x| p.contains(x))
        && p.as_bytes()
            .windows(2)
            .any(|w| w[0] == b'\\' && matches!(w[1], b'1'..=b'9' | b'k' | b'g'));
    let mut error = String::new();
    for size in SIZES {
        charge(work + if size == SIZES[0] { 300 } else { size / 16 })?;
        let plain = regex::RegexBuilder::new(p)
            .size_limit(size)
            .dfa_size_limit(1 << 19)
            .build();
        let kind =
            match plain {
                Ok(re) if !special => Ok(Kind::Plain(re)),
                Err(regex::Error::CompiledTooBig(_)) => Err("it is too big".into()),
                // The limit on the size does not apply to these.
                _ if estimate > 6 * MAX_SIZE => Err("it is too big".into()),
                _ => charge(estimate / 16)
                    .and_then(|()| backtracking(p, STEPS[0]))
                    .map(|re| {
                        let tiers: Box<[OnceCell<_>; STEPS.len()]> = Box::default();
                        let _ = tiers[0].set(Some(re));
                        Kind::Backtrack {
                            tiers,
                            pattern: p.to_string(),
                            scan: (p.contains(['*', '+']) || p.contains(",}"))
                                .then_some(if nested { 16 } else { 64 }),
                        }
                    }),
            };
        match kind {
            Ok(kind) => {
                let size = match kind {
                    Kind::Plain(_) => size,
                    Kind::Backtrack { .. } => estimate,
                };
                return Ok(Rx {
                    kind,
                    size,
                    boundary: ["\\b", "\\B", "\\<", "\\>"].iter().any(|x| p.contains(x)),
                    fresh: Cell::new(FRESH),
                });
            }
            Err(e) => error = e,
        }
    }
    Err(error)
}

/// Rewrite what Perl and the regex crates read differently. `newline`: the text ends with a
/// newline, before which `$` matches too.
fn translate(p: &str, newline: bool) -> String {
    let multiline = p.match_indices("(?").any(|(i, _)| {
        let flags = p[i + 2..].bytes().take_while(u8::is_ascii_alphabetic);
        flags.into_iter().any(|c| c == b'm')
    });
    let end = if newline { r"(?=\n?\z)" } else { r"\z" };
    let mut o = String::with_capacity(p.len() + 8);
    // Within [...]; after an element that cannot start a range.
    let (mut class, mut no_range) = (false, false);
    let mut i = 0;
    while let Some(c) = p[i..].chars().next() {
        i += c.len_utf8();
        let rest = &p[i..];
        let range_next = !std::mem::take(&mut no_range);
        match c {
            '\\' => {
                let Some(e) = rest.chars().next() else {
                    o.push(c);
                    break;
                };
                i += e.len_utf8();
                no_range = "dswhvDSWHV".contains(e);
                match e {
                    '<' | '>' => o.push(e),
                    'h' if class => o.push_str(r" \t"),
                    'h' => o.push_str(r"[ \t]"),
                    'H' => o.push_str(r"[^ \t]"),
                    'N' if !class => o.push_str(r"[^\n]"),
                    'R' if !class => o.push_str(r"(?:\r\n|[\n\x0B\f\r\x{85}\x{2028}\x{2029}])"),
                    'Z' if !class => o.push_str(end),
                    'g' if !class => {
                        let (name, n) = match rest[1..].strip_prefix('{') {
                            Some(r) => r.split_once('}').map_or(("", 0), |(n, _)| (n, n.len() + 2)),
                            None => {
                                let n = rest[1..].bytes().take_while(u8::is_ascii_digit).count();
                                (&rest[1..1 + n], n)
                            }
                        };
                        i += n;
                        if name.bytes().all(|c| c.is_ascii_digit()) {
                            o.push_str(&format!(r"(?:\{name})"));
                        } else {
                            o.push_str(&format!(r"\k<{name}>"));
                        }
                    }
                    _ => o.extend([c, e]),
                }
            }
            '[' if !class => {
                class = true;
                no_range = true;
                o.push(c);
                if rest.starts_with('^') {
                    o.push('^');
                    i += 1;
                }
                if p[i..].starts_with(']') {
                    o.push_str(r"\]");
                    i += 1;
                    no_range = false;
                }
            }
            '[' => match rest.strip_prefix(':').and_then(|r| r.find(":]")) {
                Some(n) => {
                    o.push_str(&p[i - 1..i + n + 3]);
                    i += n + 3;
                    no_range = true;
                }
                None => o.push_str(r"\["),
            },
            ']' if class => {
                class = false;
                o.push(c);
            }
            '-' if class && !range_next => o.push_str(r"\-"),
            '-' if class && rest.starts_with('-') => {
                o.push_str(r"-\-");
                i += 1;
            }
            '&' | '~' if class => o.extend(['\\', c]),
            '$' if newline && !class && !multiline => o.push_str(end),
            _ => o.push(c),
        }
    }
    o
}

const CACHE_ENTRIES: usize = 4096;
const CACHE_BYTES: usize = 48 << 20;
type Compiled = Result<Rc<Rx>, String>;
#[derive(Default)]
struct Cache {
    /// For ordinary texts and for those that end with a newline.
    maps: [HashMap<String, Compiled>; 2],
    bytes: usize,
}
thread_local! {
    static CACHE: RefCell<Cache> = RefCell::default();
}

/// Compile (cached per thread) a Perl pattern. `Err` holds the message for an invalid pattern.
pub(crate) fn rx(pattern: &str) -> Compiled {
    rx_for(pattern, false, &mut |_| Ok(()))
}
/// [`rx`] for a text that ends with a newline or not.
pub(crate) fn rx_for(pattern: &str, newline: bool, charge: Charge) -> Compiled {
    let newline = newline && (pattern.contains('$') || pattern.contains("\\Z"));
    let map = usize::from(newline);
    if let Some(r) = CACHE.with(|c| c.borrow().maps[map].get(pattern).cloned()) {
        return r;
    }
    let mut refused = None;
    let r = compile(&translate(pattern, newline), &mut |n| {
        charge(n).inspect_err(|e| refused = Some(e.clone()))
    });
    if let Some(e) = refused {
        return Err(e);
    }
    let r = r
        .map(Rc::new)
        .map_err(|e| format!("invalid regular expression [{pattern}]: {e}"));
    let size = pattern.len() + r.as_ref().map_or(0, |r| r.size);
    CACHE.with(|c| {
        let mut c = c.borrow_mut();
        c.bytes += size;
        if c.bytes > CACHE_BYTES || c.maps.iter().any(|m| m.len() >= CACHE_ENTRIES) {
            *c = Cache {
                bytes: size,
                ..Cache::default()
            };
        }
        c.maps[map].insert(pattern.to_string(), r.clone());
    });
    r
}

/// Case-insensitive [`rx`].
pub(crate) fn rxi(pattern: &str) -> Result<Rc<Rx>, String> {
    rx(&format!("(?i){pattern}"))
}

/// Perl `split(/rx/, $s)`: drops trailing empty fields; a leading empty field is kept unless
/// produced by a zero-width match.
pub(crate) fn split_rx(r: &Rx, s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut last = 0;
    let mut pos = 0;
    while pos <= s.len() {
        let Some((a, b)) = r.find_at(s, pos) else {
            break;
        };
        if a == b {
            // Zero-width: split between characters.
            if a >= s.len() {
                break;
            }
            if a > last {
                out.push(s[last..a].to_string());
                last = a;
            }
            pos = next_pos(s, a, b);
        } else {
            out.push(s[last..a].to_string());
            last = b;
            pos = b;
        }
    }
    out.push(s[last..].to_string());
    while out.last().is_some_and(String::is_empty) {
        out.pop();
    }
    out
}

/// Perl `quotemeta` / `\Q..\E`.
pub(crate) fn quotemeta(s: &str) -> String {
    let mut o = String::with_capacity(s.len() * 2);
    for c in s.chars() {
        if c.is_ascii() && !c.is_ascii_alphanumeric() && c != '_' {
            o.push('\\');
        }
        o.push(c);
    }
    o
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn split_like_perl() {
        let s = |p: &str, t: &str| split_rx(&rx(p).unwrap(), t);
        assert_eq!(s(",", "a,b,,"), ["a", "b"]);
        assert_eq!(s(",", ",a"), ["", "a"]);
        assert_eq!(s("", "abc"), ["a", "b", "c"]);
        assert_eq!(s(r"\s*[;,]\s*", "a ; b,c"), ["a", "b", "c"]);
        assert!(s(",", "").is_empty());
    }
    #[test]
    fn invalid_pattern_is_error() {
        assert!(rx("(").is_err());
    }
    #[test]
    fn patterns_as_in_perl() {
        for (p, s, want) in [
            (r"^[^[]+", "a[1]", Some("a")),
            ("[[(]", "a(1)", Some("(")),
            ("[][]", "a]", Some("]")),
            ("[+--]+", "a-,b", Some("-,")),
            ("[&&~~]+", "a&~b", Some("&~")),
            (r"[\w-.]+", "a-.b", Some("a-.b")),
            (r"p\<0\>", "p<0>", Some("p<0>")),
            (r"\h+", "cafe \tx", Some(" \t")),
            (r"\H+", " ab", Some("ab")),
            (r"\R\N", "a\r\nb", Some("\r\nb")),
            (r"(a)\g1\g{1}", "aaa", Some("aaa")),
            (r"b$", "ab\n", Some("b")),
            (r"b\Z", "ab\n", Some("b")),
            (r"b\z", "ab\n", None),
            (r"a++a", "aaa", None),
            (r"[[:alpha:]-]+", "1a-b", Some("a-b")),
        ] {
            let re = rx_for(p, s.ends_with('\n'), &mut |_| Ok(())).unwrap();
            let got = re.find_at(s, 0).map(|(a, b)| &s[a..b]);
            assert_eq!(got, want, "{p}");
        }
    }
}
