//! Small runtime giving the translated code Perl's data semantics: shared mutable
//! hashes/arrays, string<->number coercion, `sprintf`, regexes and a sandboxed `eval`.
pub(crate) mod config_general;
pub(crate) mod eval;
pub(crate) mod intspan;
pub(crate) mod num;
pub(crate) mod rx;
pub(crate) mod value;

pub(crate) use intspan::IntSpan;
pub(crate) use num::{fmt_num, sprintf, str_to_num};
pub(crate) use rx::{Rx, quotemeta, rx, rxi, split_rx};
pub(crate) use value::{PHash, V};
