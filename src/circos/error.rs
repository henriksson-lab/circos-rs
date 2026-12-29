//! Circos::Error. `fatal_error` returns the error instead of dying, so callers write
//! `return Err(fatal_error(cx, "cat", "id", &[...]))`.
use super::ctx::Ctx;
use super::error_table::{ERROR, GROUPERROR};
use crate::perl::{V, sprintf};

/// Failure while reading the configuration or data, or while drawing.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Error {
    /// Error category, e.g. `configuration` (the first argument of upstream `fatal_error`).
    pub category: String,
    /// Identifier within the category, e.g. `no_karyotype`.
    pub id: String,
    /// Human readable description.
    pub message: String,
}

pub(crate) type Result<T> = std::result::Result<T, Error>;

impl Error {
    /// Error without an entry in the upstream table (Perl `die`/`confess`).
    pub(crate) fn other(id: &str, message: impl Into<String>) -> Self {
        Error {
            category: "internal".into(),
            id: id.into(),
            message: message.into(),
        }
    }
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if let Some((_, g)) = GROUPERROR.iter().find(|g| g.0 == self.category) {
            write!(f, "{}: ", g.to_uppercase())?;
        }
        f.write_str(&self.message)
    }
}
impl std::error::Error for Error {}

fn error_text(cx: &Ctx, cat: &str, id: &str) -> String {
    let Some(&(_, _, text)) = ERROR.iter().find(|e| e.0 == cat && e.1 == id) else {
        return format!("Unknown error [{cat}] [{id}].");
    };
    match text.strip_prefix("file(").and_then(|t| t.strip_suffix(')')) {
        Some(file) => cx
            .read_asset(file)
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .unwrap_or_else(|| format!("...error text from [{file}] could not be read...")),
        None => text.to_string(),
    }
}

/// Format `$ERROR{cat}{id}` with `args`.
pub(crate) fn fatal_error(cx: &Ctx, cat: &str, id: &str, args: &[V]) -> Error {
    let undef = cx.conf.get("debug_undef_text").or("_undef_");
    let args: Vec<V> = args.iter().map(|a| a.clone().dor(undef.clone())).collect();
    Error {
        category: cat.into(),
        id: id.into(),
        message: sprintf(&error_text(cx, cat, id), &args),
    }
}

/// `error("warning", id, ...)`: report on the message stream; fatal warnings are raised by
/// `printwarning`.
pub(crate) fn warning(cx: &Ctx, id: &str, args: &[V]) {
    let text = sprintf(&error_text(cx, "warning", id), args);
    cx.printout(&if cx.conf.get("paranoid").truthy() {
        format!("WARNING *** {text}")
    } else {
        format!("circoswarning {text}")
    });
}
