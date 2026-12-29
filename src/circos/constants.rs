//! Circos::Constants. The low-precision values are upstream's and affect output.
#![allow(dead_code, clippy::approx_constant, clippy::excessive_precision)]
pub(crate) const APP_NAME: &str = "circos";
pub(crate) const DEG2RAD: f64 = 0.0174532925;
pub(crate) const RAD2DEG: f64 = 57.29577951;
pub(crate) const DEGRANGE: f64 = 360.0;
pub(crate) const PI_HALF: f64 = 1.570796327;
pub(crate) const PI: f64 = 3.141592654;
pub(crate) const TWOPI: f64 = 6.283185307;
pub(crate) const SQRT2: f64 = 1.414213562;
pub(crate) const SQRT3: f64 = 1.732050808;
pub(crate) const SQRT3_HALF: f64 = 0.866025404;
/// Upstream version tracked by this translation.
pub(crate) const VERSION: &str = "0.69-10";
