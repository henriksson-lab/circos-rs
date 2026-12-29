//! Circos::DataPoint.
use super::ctx::Ctx;
use super::error::Result;
use super::utils::make_set;
use crate::perl::V;

/// `apply_filter("minsize", $value, $datum)`
pub(crate) fn apply_filter(cx: &Ctx, filter: &str, value: f64, datum: &V) -> Result<()> {
    if filter == "minsize" {
        apply_filter_minsize(cx, value, datum)?;
    }
    Ok(())
}

/// `_apply_filter_minsize`: widen each coordinate of the point to at least `value`.
fn apply_filter_minsize(cx: &Ctx, value: f64, datum: &V) -> Result<()> {
    for point in datum.get("data").list() {
        let start = point.get("start").num();
        let size = point.get("end").num() - start + 1.0;
        let d = value - size;
        if d > 0.0 {
            let start = (start - (d / 2.0).trunc()).max(0.0);
            point.set("start", start);
            point.set("end", start + value - 1.0);
            if point.get("set").truthy() {
                let set = make_set(cx, &point.get("start"), &point.get("end"), false)?;
                point.set("set", set);
            }
        }
    }
    Ok(())
}
