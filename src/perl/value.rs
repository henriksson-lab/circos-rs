//! Perl-like scalar/reference value.
use super::intspan::IntSpan;
use super::num::{fmt_num, str_to_num};
use smol_str::SmolStr;
use std::cell::{Ref, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;

/// Perl hash. Keys are kept sorted, which pins down the iteration order that Perl randomises.
pub(crate) type PHash = BTreeMap<SmolStr, V>;

/// A Perl scalar. `Arr`/`Hash` are references: cloning a `V` aliases the container, exactly
/// like copying a Perl reference. Use [`V::deep_clone`] for `Clone::clone`.
#[derive(Clone, Default)]
pub(crate) enum V {
    #[default]
    Undef,
    Num(f64),
    Str(SmolStr),
    Arr(Rc<RefCell<Vec<V>>>),
    Hash(Rc<RefCell<PHash>>),
    /// `Set::IntSpan` object. Immutable; mutate by replacing the value.
    Set(Rc<IntSpan>),
}

impl V {
    /// New empty `{}`.
    pub fn hash() -> V {
        V::Hash(Rc::new(RefCell::new(PHash::new())))
    }
    pub fn from_hash(h: PHash) -> V {
        V::Hash(Rc::new(RefCell::new(h)))
    }
    /// `{ k => v, ... }`
    pub fn hash_of<const N: usize>(kv: [(&str, V); N]) -> V {
        V::from_hash(kv.into_iter().map(|(k, v)| (SmolStr::new(k), v)).collect())
    }
    pub fn arr(v: Vec<V>) -> V {
        V::Arr(Rc::new(RefCell::new(v)))
    }
    pub fn set_of(s: IntSpan) -> V {
        V::Set(Rc::new(s))
    }

    pub fn defined(&self) -> bool {
        !matches!(self, V::Undef)
    }
    pub fn is_undef(&self) -> bool {
        matches!(self, V::Undef)
    }
    pub fn is_hash(&self) -> bool {
        matches!(self, V::Hash(_))
    }
    pub fn is_arr(&self) -> bool {
        matches!(self, V::Arr(_))
    }
    /// `ref $x`: true for any reference.
    pub fn is_ref(&self) -> bool {
        matches!(self, V::Arr(_) | V::Hash(_) | V::Set(_))
    }
    /// The string returned by Perl `ref`.
    pub fn ref_type(&self) -> &'static str {
        match self {
            V::Arr(_) => "ARRAY",
            V::Hash(_) => "HASH",
            V::Set(_) => "Set::IntSpan",
            _ => "",
        }
    }

    /// Perl truthiness.
    pub fn truthy(&self) -> bool {
        match self {
            V::Undef => false,
            V::Num(n) => *n != 0.0,
            V::Str(s) => !s.is_empty() && s != "0",
            _ => true,
        }
    }
    /// Numeric value; undef and non-numeric strings are 0, leading numeric prefixes count.
    pub fn num(&self) -> f64 {
        match self {
            V::Undef => 0.0,
            V::Num(n) => *n,
            V::Str(s) => str_to_num(s),
            _ => 1.0,
        }
    }
    /// `Some(num)` if defined.
    pub fn opt_num(&self) -> Option<f64> {
        self.defined().then(|| self.num())
    }
    /// Perl `int($x)` as i64, saturating.
    pub fn int(&self) -> i64 {
        self.num() as i64
    }
    /// String value; undef is "".
    pub fn str(&self) -> SmolStr {
        match self {
            V::Undef => SmolStr::default(),
            V::Num(n) => fmt_num(*n),
            V::Str(s) => s.clone(),
            other => SmolStr::new(other.ref_type()),
        }
    }
    /// `Some(string)` if defined.
    pub fn opt_str(&self) -> Option<SmolStr> {
        self.defined().then(|| self.str())
    }
    /// `$x eq "s"` (undef eq "").
    pub fn eq_str(&self, s: &str) -> bool {
        match self {
            V::Str(x) => x == s,
            V::Undef => s.is_empty(),
            _ => self.str() == s,
        }
    }
    /// `$x || default`
    pub fn or(self, default: impl Into<V>) -> V {
        if self.truthy() { self } else { default.into() }
    }
    /// `$x // default`
    pub fn dor(self, default: impl Into<V>) -> V {
        if self.defined() { self } else { default.into() }
    }

    // ---- hash access -------------------------------------------------------------------
    /// `$h->{key}`; undef if missing or not a hash.
    pub fn get(&self, key: &str) -> V {
        match self {
            V::Hash(h) => h.borrow().get(key).cloned().unwrap_or_default(),
            _ => V::Undef,
        }
    }
    /// `$h->{a}{b}{c}` without autovivification.
    pub fn path(&self, keys: &[&str]) -> V {
        let mut cur = self.clone();
        for k in keys {
            cur = cur.get(k);
        }
        cur
    }
    /// `$h->{key} = value`. No-op unless `self` is a hash.
    pub fn set(&self, key: impl AsRef<str>, value: impl Into<V>) {
        if let V::Hash(h) = self {
            h.borrow_mut()
                .insert(SmolStr::new(key.as_ref()), value.into());
        }
    }
    /// `$h->{a}{b} = value` with autovivification of the intermediate hashes.
    pub fn set_path(&self, keys: &[&str], value: impl Into<V>) {
        let Some((last, init)) = keys.split_last() else {
            return;
        };
        let mut cur = self.clone();
        for k in init {
            let mut next = cur.get(k);
            if !next.is_hash() {
                next = V::hash();
                cur.set(k, next.clone());
            }
            cur = next;
        }
        cur.set(last, value);
    }
    /// `exists $h->{key}`
    pub fn exists(&self, key: &str) -> bool {
        matches!(self, V::Hash(h) if h.borrow().contains_key(key))
    }
    /// `delete $h->{key}`
    pub fn delete(&self, key: &str) -> V {
        match self {
            V::Hash(h) => h.borrow_mut().remove(key).unwrap_or_default(),
            _ => V::Undef,
        }
    }
    /// `sort keys %$h`
    pub fn keys(&self) -> Vec<SmolStr> {
        match self {
            V::Hash(h) => h.borrow().keys().cloned().collect(),
            _ => Vec::new(),
        }
    }

    // ---- array access ------------------------------------------------------------------
    /// `$a->[i]`
    pub fn at(&self, i: usize) -> V {
        match self {
            V::Arr(a) => a.borrow().get(i).cloned().unwrap_or_default(),
            _ => V::Undef,
        }
    }
    /// `@$a` (snapshot); empty for non-arrays.
    pub fn list(&self) -> Vec<V> {
        match self {
            V::Arr(a) => a.borrow().clone(),
            _ => Vec::new(),
        }
    }
    /// `scalar @$a` / `scalar keys %$h`
    pub fn len(&self) -> usize {
        match self {
            V::Arr(a) => a.borrow().len(),
            V::Hash(h) => h.borrow().len(),
            _ => 0,
        }
    }
    pub fn push(&self, v: impl Into<V>) {
        if let V::Arr(a) = self {
            a.borrow_mut().push(v.into());
        }
    }
    /// Borrow the array without cloning it. `None` for non-arrays.
    pub fn arr_ref(&self) -> Option<Ref<'_, Vec<V>>> {
        match self {
            V::Arr(a) => Some(a.borrow()),
            _ => None,
        }
    }

    /// The `Set::IntSpan` held here, if any.
    pub fn span(&self) -> Option<Rc<IntSpan>> {
        match self {
            V::Set(s) => Some(s.clone()),
            _ => None,
        }
    }

    /// Reference identity.
    pub fn ptr_eq(&self, o: &V) -> bool {
        match (self, o) {
            (V::Arr(a), V::Arr(b)) => Rc::ptr_eq(a, b),
            (V::Hash(a), V::Hash(b)) => Rc::ptr_eq(a, b),
            (V::Set(a), V::Set(b)) => Rc::ptr_eq(a, b),
            _ => false,
        }
    }
    /// `Clone::clone`. Must not be called on cyclic data.
    pub fn deep_clone(&self) -> V {
        match self {
            V::Arr(a) => V::arr(a.borrow().iter().map(V::deep_clone).collect()),
            V::Hash(h) => V::from_hash(
                h.borrow()
                    .iter()
                    .map(|(k, v)| (k.clone(), v.deep_clone()))
                    .collect(),
            ),
            other => other.clone(),
        }
    }
    /// `{ %$h }`: a new hash sharing the values.
    pub fn shallow_clone(&self) -> V {
        match self {
            V::Arr(a) => V::arr(a.borrow().clone()),
            V::Hash(h) => V::from_hash(h.borrow().clone()),
            other => other.clone(),
        }
    }
}

impl std::fmt::Debug for V {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            V::Undef => write!(f, "undef"),
            V::Num(n) => write!(f, "{}", fmt_num(*n)),
            V::Str(s) => write!(f, "{s:?}"),
            V::Arr(a) => f.debug_list().entries(a.borrow().iter()).finish(),
            // `next`/`prev` link ideograms into a ring.
            V::Hash(h) => f
                .debug_map()
                .entries(
                    h.borrow()
                        .iter()
                        .filter(|(k, _)| *k != "next" && *k != "prev"),
                )
                .finish(),
            V::Set(s) => write!(f, "span({})", s.run_list()),
        }
    }
}

macro_rules! from_num { ($($t:ty),*) => { $(impl From<$t> for V { fn from(x: $t) -> V { V::Num(x as f64) } })* } }
from_num!(f64, f32, i64, i32, u32, u8, usize);
impl From<bool> for V {
    /// Perl booleans: 1 or "".
    fn from(b: bool) -> V {
        if b {
            V::Num(1.0)
        } else {
            V::Str(SmolStr::default())
        }
    }
}
impl From<&str> for V {
    fn from(s: &str) -> V {
        V::Str(SmolStr::new(s))
    }
}
impl From<String> for V {
    fn from(s: String) -> V {
        V::Str(SmolStr::from(s))
    }
}
impl From<&String> for V {
    fn from(s: &String) -> V {
        V::Str(SmolStr::new(s))
    }
}
impl From<SmolStr> for V {
    fn from(s: SmolStr) -> V {
        V::Str(s)
    }
}
impl From<&SmolStr> for V {
    fn from(s: &SmolStr) -> V {
        V::Str(s.clone())
    }
}
impl From<&V> for V {
    fn from(v: &V) -> V {
        v.clone()
    }
}
impl From<IntSpan> for V {
    fn from(s: IntSpan) -> V {
        V::set_of(s)
    }
}
impl From<Rc<IntSpan>> for V {
    fn from(s: Rc<IntSpan>) -> V {
        V::Set(s)
    }
}
impl From<Vec<V>> for V {
    fn from(v: Vec<V>) -> V {
        V::arr(v)
    }
}
impl<T: Into<V>> From<Option<T>> for V {
    fn from(o: Option<T>) -> V {
        o.map_or(V::Undef, Into::into)
    }
}
