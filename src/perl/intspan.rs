//! Port of the parts of `Set::IntSpan` used by Circos.
//!
//! Sorted, disjoint, non-adjacent inclusive runs. `NEG`/`POS` stand for the open ends of
//! `(-5`, `5-)` and `(-)`.

const NEG: i64 = i64::MIN;
const POS: i64 = i64::MAX;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct IntSpan {
    runs: Vec<(i64, i64)>,
}

/// One past `x`, keeping infinities.
fn succ(x: i64) -> i64 {
    if x == NEG { NEG } else { x.saturating_add(1) }
}
fn pred(x: i64) -> i64 {
    if x == POS { POS } else { x.saturating_sub(1) }
}

impl IntSpan {
    /// Empty set.
    pub fn new() -> Self {
        Self::default()
    }

    /// `lo..=hi`; empty if `lo > hi`.
    pub fn from_range(lo: i64, hi: i64) -> Self {
        IntSpan {
            runs: if lo <= hi { vec![(lo, hi)] } else { Vec::new() },
        }
    }

    /// `Set::IntSpan->new($run_list)`. Accepts `""`, `-`, `5`, `1-10,20`, `-5--2`, `(-5`,
    /// `5-)` and `(-)`.
    pub fn from_runlist(s: &str) -> Result<Self, String> {
        let bad = || format!("malformed run list [{s}]");
        let t: String = s.chars().filter(|c| !c.is_whitespace()).collect();
        if t.is_empty() || t == "-" {
            return Ok(Self::new());
        }
        let mut runs = Vec::new();
        for part in t.split(',') {
            let run = if part == "(-)" {
                (NEG, POS)
            } else if let Some(r) = part.strip_prefix("(-") {
                (NEG, r.parse().map_err(|_| bad())?)
            } else if let Some(r) = part.strip_suffix("-)") {
                (r.parse().map_err(|_| bad())?, POS)
            } else {
                // The separator is the first '-' that is not the sign of the first number.
                match part.char_indices().skip(1).find(|&(_, c)| c == '-') {
                    Some((i, _)) => (
                        part[..i].parse().map_err(|_| bad())?,
                        part[i + 1..].parse().map_err(|_| bad())?,
                    ),
                    None => {
                        let v = part.parse().map_err(|_| bad())?;
                        (v, v)
                    }
                }
            };
            if run.0 > run.1 {
                return Err(bad());
            }
            runs.push(run);
        }
        Ok(Self::normalize(runs))
    }

    fn normalize(mut runs: Vec<(i64, i64)>) -> Self {
        runs.sort_unstable();
        let mut out: Vec<(i64, i64)> = Vec::with_capacity(runs.len());
        for (s, e) in runs {
            match out.last_mut() {
                Some(l) if s <= succ(l.1) => l.1 = l.1.max(e),
                _ => out.push((s, e)),
            }
        }
        IntSpan { runs: out }
    }

    pub fn is_empty(&self) -> bool {
        self.runs.is_empty()
    }
    /// True if either end is open.
    pub fn is_infinite(&self) -> bool {
        self.runs.first().is_some_and(|r| r.0 == NEG)
            || self.runs.last().is_some_and(|r| r.1 == POS)
    }
    /// Number of elements; -1 if infinite, as in Set::IntSpan.
    pub fn cardinality(&self) -> i64 {
        if self.is_infinite() {
            return -1;
        }
        self.runs.iter().fold(0i64, |a, &(s, e)| {
            a.saturating_add(e.saturating_sub(s).saturating_add(1))
        })
    }
    /// Smallest element; `None` if empty or unbounded below.
    pub fn min(&self) -> Option<i64> {
        self.runs.first().map(|r| r.0).filter(|&x| x != NEG)
    }
    /// Largest element; `None` if empty or unbounded above.
    pub fn max(&self) -> Option<i64> {
        self.runs.last().map(|r| r.1).filter(|&x| x != POS)
    }
    pub fn member(&self, x: i64) -> bool {
        let i = self.runs.partition_point(|r| r.1 < x);
        self.runs.get(i).is_some_and(|r| r.0 <= x)
    }
    /// The maximal contiguous runs (`$set->sets` / `spans`).
    pub fn runs(&self) -> &[(i64, i64)] {
        &self.runs
    }
    pub fn intersect(&self, o: &IntSpan) -> IntSpan {
        let (mut i, mut j) = (0, 0);
        let mut runs = Vec::new();
        while let (Some(a), Some(b)) = (self.runs.get(i), o.runs.get(j)) {
            let (lo, hi) = (a.0.max(b.0), a.1.min(b.1));
            if lo <= hi {
                runs.push((lo, hi));
            }
            if a.1 < b.1 { i += 1 } else { j += 1 }
        }
        IntSpan { runs }
    }
    pub fn union(&self, o: &IntSpan) -> IntSpan {
        // Fast path used heavily by text placement.
        if let ([a], [b]) = (&self.runs[..], &o.runs[..])
            && b.0 <= succ(a.1)
            && a.0 <= succ(b.1)
        {
            return IntSpan {
                runs: vec![(a.0.min(b.0), a.1.max(b.1))],
            };
        }
        let mut r = self.runs.clone();
        r.extend_from_slice(&o.runs);
        Self::normalize(r)
    }
    pub fn complement(&self) -> IntSpan {
        let mut runs = Vec::with_capacity(self.runs.len() + 1);
        let mut lo = NEG;
        for &(s, e) in &self.runs {
            if s != NEG && lo <= pred(s) {
                runs.push((lo, pred(s)));
            }
            if e == POS {
                return IntSpan { runs };
            }
            lo = succ(e);
        }
        runs.push((lo, POS));
        IntSpan { runs }
    }
    /// `$self - $o`
    pub fn diff(&self, o: &IntSpan) -> IntSpan {
        self.intersect(&o.complement())
    }
    /// `$set->run_list`; `-` for the empty set as in Set::IntSpan.
    pub fn run_list(&self) -> String {
        if self.runs.is_empty() {
            return "-".into();
        }
        let one = |&(s, e): &(i64, i64)| match (s, e) {
            (NEG, POS) => "(-)".to_string(),
            (NEG, e) => format!("(-{e}"),
            (s, POS) => format!("{s}-)"),
            (s, e) if s == e => s.to_string(),
            (s, e) => format!("{s}-{e}"),
        };
        self.runs.iter().map(one).collect::<Vec<_>>().join(",")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn s(x: &str) -> IntSpan {
        IntSpan::from_runlist(x).unwrap()
    }
    #[test]
    fn parse_and_print() {
        for x in [
            "-",
            "5",
            "1-10,20-30",
            "-10--5",
            "(-5",
            "5-)",
            "(-)",
            "(-3,7-9,20-)",
        ] {
            assert_eq!(s(x).run_list(), x);
        }
        assert_eq!(s("1-3,4-6,2").run_list(), "1-6");
        for x in ["a", "5-1", "1-2-3", "9999999999999999999999"] {
            assert!(IntSpan::from_runlist(x).is_err(), "{x}");
        }
    }
    #[test]
    fn algebra() {
        assert_eq!(s("1-10").diff(&s("3-4,8")).run_list(), "1-2,5-7,9-10");
        assert_eq!(s("(-)").diff(&s("3-4")).run_list(), "(-2,5-)");
        assert_eq!(
            s("1-10,20-30").intersect(&s("5-25")).run_list(),
            "5-10,20-25"
        );
        assert_eq!(s("1-3").union(&s("4-6,10")).run_list(), "1-6,10");
        assert_eq!(s("(-5").cardinality(), -1);
        assert!(s("1-3,7").member(7) && !s("1-3,7").member(5));
    }
}
