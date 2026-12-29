//! Circos::Geometry.
use super::constants::DEG2RAD;
use super::ctx::Ctx;
use super::error::{Result, fatal_error};
use crate::perl::V;

/// `getxypos($angle,$radius)`; error if either is undefined/NaN.
pub(crate) fn getxypos(cx: &Ctx, angle: f64, radius: f64) -> Result<(f64, f64)> {
    if angle.is_nan() || radius.is_nan() {
        let arg = |x: f64| if x.is_nan() { V::Undef } else { V::Num(x) };
        return Err(fatal_error(
            cx,
            "geometry",
            "bad_angle_or_radius",
            &[arg(angle), arg(radius)],
        ));
    }
    let centre = cx.dims.get("image").get("radius").num();
    Ok((
        centre + radius * (angle * DEG2RAD).cos(),
        centre + radius * (angle * DEG2RAD).sin(),
    ))
}

/// Quadrant 0..=3, counted clockwise from -90 degrees (12 o'clock).
pub(crate) fn angle_quadrant(cx: &Ctx, angle: f64) -> Result<u8> {
    let mut a = angle;
    if a.abs() > 36000.0 {
        // Keeps the loops below short; infinity becomes NaN.
        a %= 360.0;
    }
    if a.is_nan() {
        return Err(fatal_error(
            cx,
            "geometry",
            "angle_out_of_bounds",
            &[angle.into()],
        ));
    }
    while a < -90.0 {
        a += 360.0;
    }
    while a > 270.0 {
        a -= 360.0;
    }
    Ok(if a <= 0.0 {
        0
    } else if a <= 90.0 {
        1
    } else if a <= 180.0 {
        2
    } else {
        3
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_perl() {
        let cx = Ctx::new(Default::default(), false);
        cx.dims.set_path(&["image", "radius"], "1500");
        let (x, y) = getxypos(&cx, 33.3, 1234.5).unwrap();
        assert_eq!((x, y), (2531.8041880592436, 2177.7686681334603));
        let q: Vec<u8> = [
            -90.0, 0.0, 0.1, 90.0, 180.0, 180.5, 270.0, 271.0, -91.0, 1e6,
        ]
        .iter()
        .map(|&a| angle_quadrant(&cx, a).unwrap())
        .collect();
        assert_eq!(q, [0, 0, 1, 1, 2, 3, 3, 0, 3, 0]);
    }

    #[test]
    fn degenerate_input() {
        let cx = Ctx::new(Default::default(), false);
        assert!(getxypos(&cx, f64::NAN, 1.0).is_err());
        assert!(angle_quadrant(&cx, f64::INFINITY).is_err());
        assert!(angle_quadrant(&cx, 1e300).is_ok());
    }
}
