//! Perl number formatting/parsing and `sprintf`.
use super::value::V;
use smol_str::{SmolStr, format_smolstr};

/// Stringify a number like Perl (`%.15g`).
pub(crate) fn fmt_num(n: f64) -> SmolStr {
    if n == 0.0 {
        return SmolStr::new_static("0");
    }
    if n.fract() == 0.0 && n.abs() < 1e15 {
        return format_smolstr!("{}", n as i64);
    }
    if n.is_nan() {
        return SmolStr::new_static("NaN");
    }
    if n.is_infinite() {
        return SmolStr::new_static(if n > 0.0 { "Inf" } else { "-Inf" });
    }
    // Perl keeps integers in the i64/u64 range exact.
    if n.fract() == 0.0 && n.abs() < 9.2e18 {
        return format_smolstr!("{}", n as i64);
    }
    SmolStr::from(fmt_g(n, 15, false))
}

/// C `%.{prec}g`.
pub(crate) fn fmt_g(n: f64, prec: usize, alt: bool) -> String {
    let p = prec.max(1);
    if n == 0.0 {
        return if n.is_sign_negative() {
            "-0".into()
        } else {
            "0".into()
        };
    }
    let e = format!("{:.*e}", p - 1, n);
    let (mant, exp) = e.split_once('e').unwrap_or((&e, "0"));
    let exp: i32 = exp.parse().unwrap_or(0);
    let strip = |s: &str| -> String {
        if alt || !s.contains('.') {
            s.to_string()
        } else {
            s.trim_end_matches('0').trim_end_matches('.').to_string()
        }
    };
    if exp < -4 || exp >= p as i32 {
        let sign = if exp < 0 { '-' } else { '+' };
        format!("{}e{}{:02}", strip(mant), sign, exp.abs())
    } else {
        strip(&format!("{:.*}", (p as i32 - 1 - exp).max(0) as usize, n))
    }
}

/// Length in bytes of the numeric prefix of `s` (no leading whitespace), 0 if none.
fn num_prefix(s: &str) -> usize {
    let b = s.as_bytes();
    let mut i = 0;
    if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
        i += 1;
    }
    let ds = i;
    while i < b.len() && b[i].is_ascii_digit() {
        i += 1;
    }
    let mut digits = i - ds;
    if i < b.len() && b[i] == b'.' {
        let fs = i + 1;
        let mut j = fs;
        while j < b.len() && b[j].is_ascii_digit() {
            j += 1;
        }
        digits += j - fs;
        if digits > 0 {
            i = j;
        }
    }
    if digits == 0 {
        return 0;
    }
    if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
        let mut j = i + 1;
        if j < b.len() && (b[j] == b'+' || b[j] == b'-') {
            j += 1;
        }
        let es = j;
        while j < b.len() && b[j].is_ascii_digit() {
            j += 1;
        }
        if j > es {
            i = j;
        }
    }
    i
}

/// Perl string-to-number coercion.
pub(crate) fn str_to_num(s: &str) -> f64 {
    let t = s.trim_start();
    let n = num_prefix(t);
    if n > 0 {
        return t[..n].parse().unwrap_or(0.0);
    }
    let (neg, u) = match t.as_bytes().first() {
        Some(b'-') => (true, &t[1..]),
        Some(b'+') => (false, &t[1..]),
        _ => (false, t),
    };
    let pre = |p: &str| u.get(..3).is_some_and(|x| x.eq_ignore_ascii_case(p));
    let v = if pre("inf") {
        f64::INFINITY
    } else if pre("nan") {
        f64::NAN
    } else {
        return 0.0;
    };
    if neg { -v } else { v }
}

/// `Scalar::Util::looks_like_number` for strings.
pub(crate) fn looks_like_number(s: &str) -> bool {
    let t = s.trim_start();
    let n = num_prefix(t);
    n > 0 && t[n..].trim_end().is_empty()
}

/// Perl `Math::Round::round`: half away from zero (with its fudge constant).
pub(crate) fn round(x: f64) -> f64 {
    const HALF: f64 = 0.500_000_000_000_08;
    if x >= 0.0 {
        (x + HALF).floor()
    } else {
        (x - HALF).ceil()
    }
}

/// Perl `<=>` as a total order: NaN sorts last, so it is safe for `sort_by`.
pub(crate) fn cmp_num(a: f64, b: f64) -> std::cmp::Ordering {
    a.partial_cmp(&b)
        .unwrap_or_else(|| a.is_nan().cmp(&b.is_nan()))
}

/// Stable bottom-up merge sort that tolerates an inconsistent or failing comparison.
/// `le(a, b)`: may `a` stay before `b`?
pub(crate) fn merge_sort<T, E>(
    v: Vec<T>,
    mut le: impl FnMut(&T, &T) -> Result<bool, E>,
) -> Result<Vec<T>, E> {
    let mut runs: std::collections::VecDeque<Vec<T>> = v.into_iter().map(|x| vec![x]).collect();
    while runs.len() > 1 {
        let mut next = std::collections::VecDeque::with_capacity(runs.len() / 2 + 1);
        while let Some(a) = runs.pop_front() {
            let Some(b) = runs.pop_front() else {
                next.push_back(a);
                break;
            };
            let mut out = Vec::with_capacity(a.len() + b.len());
            let (mut a, mut b) = (a.into_iter().peekable(), b.into_iter().peekable());
            while let (Some(x), Some(y)) = (a.peek(), b.peek()) {
                let first = le(x, y)?;
                out.extend(if first { a.next() } else { b.next() });
            }
            out.extend(a);
            out.extend(b);
            next.push_back(out);
        }
        runs = next;
    }
    Ok(runs.pop_front().unwrap_or_default())
}

/// Upper bound for user supplied width/precision, so a config cannot request gigabytes.
const MAX_FIELD: usize = 4096;

/// Perl `sprintf`. Missing arguments behave as undef.
pub(crate) fn sprintf(fmt: &str, args: &[V]) -> String {
    sprintf_max(fmt, args, usize::MAX).unwrap_or_default().0
}
/// [`sprintf`], or `None` once the result is longer than about `max` bytes.
pub(crate) fn sprintf_max(fmt: &str, args: &[V], max: usize) -> Option<(String, usize)> {
    let mut out = String::with_capacity(fmt.len() + args.len().min(fmt.len()) * 8);
    let mut it = fmt.char_indices().peekable();
    let mut argi = 0;
    let mut digits = 0; // calculated, but not necessarily written
    let mut next = || {
        let v = args.get(argi).cloned().unwrap_or_default();
        argi += 1;
        v
    };
    while let Some((start, c)) = it.next() {
        if out.len() + digits > max {
            return None;
        }
        if c != '%' {
            out.push(c);
            continue;
        }
        let (mut left, mut plus, mut space, mut zero, mut alt) =
            (false, false, false, false, false);
        while let Some(&(_, f)) = it.peek() {
            match f {
                '-' => left = true,
                '+' => plus = true,
                ' ' => space = true,
                '0' => zero = true,
                '#' => alt = true,
                _ => break,
            }
            it.next();
        }
        let mut width = 0usize;
        if let Some(&(_, '*')) = it.peek() {
            it.next();
            let w = next().int();
            left |= w < 0;
            width = w.unsigned_abs() as usize;
        } else {
            while let Some(d) = it.peek().and_then(|&(_, d)| d.to_digit(10)) {
                width = (width * 10 + d as usize).min(MAX_FIELD);
                it.next();
            }
        }
        let mut prec = None;
        if let Some(&(_, '.')) = it.peek() {
            it.next();
            let mut p = 0usize;
            if let Some(&(_, '*')) = it.peek() {
                it.next();
                p = next().int().max(0) as usize;
            } else {
                while let Some(d) = it.peek().and_then(|&(_, d)| d.to_digit(10)) {
                    p = (p * 10 + d as usize).min(MAX_FIELD);
                    it.next();
                }
            }
            prec = Some(p.min(MAX_FIELD));
            digits += p.min(MAX_FIELD);
        }
        let width = width.min(MAX_FIELD);
        while let Some(&(_, 'l' | 'h' | 'q' | 'L' | 'V')) = it.peek() {
            it.next();
        }
        let Some((ci, conv)) = it.next() else {
            out.push_str(&fmt[start..]);
            break;
        };
        let sign = |neg: bool| {
            if neg {
                "-"
            } else if plus {
                "+"
            } else if space {
                " "
            } else {
                ""
            }
        };
        let radix =
            |pre, n, f: fn(i64) -> String| (if alt && n != 0 { pre } else { "" }, f(n), true);
        let (pre, body, numeric): (&str, String, bool) = match conv {
            '%' => {
                out.push('%');
                continue;
            }
            'c' => (
                "",
                char::from_u32(next().num() as u32)
                    .map(String::from)
                    .unwrap_or_default(),
                false,
            ),
            's' => {
                let s = next().str();
                (
                    "",
                    prec.map_or_else(|| s.to_string(), |p| s.chars().take(p).collect()),
                    false,
                )
            }
            'd' | 'i' | 'u' => {
                let x = next().num();
                if x.is_finite() {
                    // the range of 64-bit integers; -1 is the greatest unsigned one
                    let x = if conv == 'u' && x < 0.0 {
                        i128::from(x as i64 as u64)
                    } else {
                        i128::from(x as i64)
                    };
                    zero &= prec.is_none();
                    let b = format!("{:0p$}", x.abs(), p = prec.unwrap_or(0));
                    (sign(x < 0), b, true)
                } else {
                    zero = false;
                    ("", "-1".to_string(), true)
                }
            }
            'x' => radix("0x", next().int(), |n| format!("{n:x}")),
            'X' => radix("0X", next().int(), |n| format!("{n:X}")),
            'o' => radix("0", next().int(), |n| format!("{n:o}")),
            'b' => radix("0b", next().int(), |n| format!("{n:b}")),
            'f' | 'F' | 'e' | 'E' | 'g' | 'G' => {
                let x = next().num();
                if !x.is_finite() {
                    zero = false;
                    (
                        sign(x < 0.0),
                        if x.is_nan() { "NaN" } else { "Inf" }.to_string(),
                        true,
                    )
                } else {
                    let a = x.abs();
                    let p = prec.unwrap_or(6);
                    let b = match conv {
                        'f' | 'F' => format!("{a:.p$}"),
                        'g' | 'G' => fmt_g(a, p, alt),
                        _ => {
                            let e = format!("{a:.p$e}");
                            let (m, x) = e.split_once('e').unwrap_or((&e, "0"));
                            let x: i32 = x.parse().unwrap_or(0);
                            format!("{m}e{}{:02}", if x < 0 { '-' } else { '+' }, x.abs())
                        }
                    };
                    let b = if conv.is_ascii_uppercase() {
                        b.to_uppercase()
                    } else {
                        b
                    };
                    (sign(x.is_sign_negative()), b, true)
                }
            }
            _ => {
                // Invalid conversion: Perl emits it verbatim.
                out.push_str(&fmt[start..ci + conv.len_utf8()]);
                continue;
            }
        };
        let len = pre.chars().count() + body.chars().count();
        let pad = width.saturating_sub(len);
        if left {
            out.push_str(pre);
            out.push_str(&body);
            out.extend(std::iter::repeat_n(' ', pad));
        } else if zero && (numeric || conv == 's') {
            out.push_str(pre);
            out.extend(std::iter::repeat_n('0', pad));
            out.push_str(&body);
        } else {
            out.extend(std::iter::repeat_n(' ', pad));
            out.push_str(pre);
            out.push_str(&body);
        }
    }
    let work = out.len() + digits;
    Some((out, work))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn numbers_format_like_perl() {
        for (n, s) in [
            (0.1 + 0.2, "0.3"),
            (1e15, "1000000000000000"),
            (1e20, "1e+20"),
            (1.0 / 3.0, "0.333333333333333"),
            (0.00001234, "1.234e-05"),
            (-2.5, "-2.5"),
            (123456789.123, "123456789.123"),
        ] {
            assert_eq!(fmt_num(n), s);
        }
    }
    #[test]
    fn strings_parse_like_perl() {
        for (s, n) in [
            ("12abc", 12.0),
            (" 3.5r", 3.5),
            ("abc", 0.0),
            (".5", 0.5),
            ("1e3x", 1000.0),
            ("1e", 1.0),
            ("-", 0.0),
            ("5.", 5.0),
        ] {
            assert_eq!(str_to_num(s), n, "{s}");
        }
    }
    #[test]
    fn sprintf_matches_perl() {
        let a = [V::from(3.13666), V::from("ab"), V::from(7)];
        assert_eq!(
            sprintf(
                "%.2f|%5s|%03d|%%|%-4s|",
                &[a[0].clone(), a[1].clone(), a[2].clone(), a[1].clone()]
            ),
            "3.14|   ab|007|%|ab  |"
        );
        assert_eq!(sprintf("%d", &[V::from(-3.9)]), "-3");
        assert_eq!(sprintf("%.1f", &[V::from(-0.04)]), "-0.0");
        assert_eq!(
            sprintf("%d %.3d %u", &[V::from(1e30), V::from(-5), V::from(-1)]),
            "9223372036854775807 -005 18446744073709551615"
        );
        assert_eq!(
            sprintf("%#x %#06x", &[V::from(255), V::from(10)]),
            "0xff 0x000a"
        );
        assert!(sprintf_max(&"%4096d".repeat(100), &[], 10_000).is_none());
        assert_eq!(sprintf("%+g %y %", &[V::from(1e-7)]), "+1e-07 %y %");
    }
}
