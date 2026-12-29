//! Circos::Text.
use super::constants::{DEG2RAD, RAD2DEG};
use super::ctx::Ctx;
use super::debug::dbg_group;
use super::draw::{image_map_transform, report_image_map};
use super::error::{Error, Result};
use super::font::{get_font_file_from_key, get_label_size, string_ttf};
use super::geometry::{angle_quadrant, getxypos};
use super::svg::draw_line;
use super::utils::not_defined_or_one;
use crate::perl::V;
use smol_str::SmolStr;

/// Named arguments of `Circos::Text::draw_text`; `V::Undef` means not given.
#[derive(Default, Clone)]
pub(crate) struct DrawText {
    pub text: V,
    pub font: V,
    pub size: V,
    pub color: V,
    pub angle: f64,
    pub radius: f64,
    pub is_parallel: V,
    pub is_rotated: V,
    pub rotation: V,
    pub guides: V,
    /** svg => {attr=>..} */
    pub attr: V,
    /** mapoptions => {url=>..} */
    pub url: V,
}

/// Font key to use for a possibly undefined `font` argument.
pub(super) fn default_font(cx: &Ctx, font: &V) -> SmolStr {
    if font.defined() {
        font.str()
    } else {
        cx.conf.get("default_font").or("default").str()
    }
}

pub(crate) fn draw_text(cx: &Ctx, p: &DrawText) -> Result<()> {
    let is_parallel = p.is_parallel.truthy();
    let is_rotated = not_defined_or_one(&p.is_rotated);
    let rotation = p.rotation.truthy().then(|| p.rotation.num());
    dbg_group!(
        cx,
        "text",
        "label",
        "text",
        &p.text,
        "font",
        &p.font,
        "size",
        &p.size,
        "color",
        &p.color,
        "angle",
        p.angle,
        "radius",
        p.radius,
        "is_rotated",
        is_rotated,
        "is_parallel",
        is_parallel,
        "rotation",
        &p.rotation
    );
    let quadrant = angle_quadrant(cx, p.angle)?;
    let text_angle = text_angle_2(cx, p.angle, is_rotated, is_parallel)? + rotation.unwrap_or(0.0);

    let font_file = get_font_file_from_key(cx, &default_font(cx, &p.font), "")?;
    let text = p.text.str();
    let size = p.size.num();
    let (w, h) = get_label_size(cx, &font_file, size, &text)?;
    if p.radius == 0.0 {
        return Err(Error::other(
            "text_radius",
            format!("Cannot place text [{text}] at radius 0."),
        ));
    }

    // adjust angle
    let extent = if is_parallel { w } else { h };
    let offset = RAD2DEG * extent / 2.0 / p.radius;
    let mut angle_offset = 0.0;
    if let Some(rotation) = rotation {
        angle_offset += RAD2DEG * extent * (DEG2RAD * rotation).cos() / p.radius;
    }
    angle_offset += match (is_parallel, is_rotated) {
        (false, true) if quadrant >= 2 => -offset,
        (false, _) => offset,
        (true, true) if quadrant == 1 || quadrant == 2 => offset,
        (true, _) => -offset,
    };

    // adjust radius
    let radius_offset = match (is_parallel, is_rotated) {
        (false, true) if quadrant >= 2 => w,
        (true, true) if quadrant == 1 || quadrant == 2 => h,
        _ => 0.0,
    };

    let (x, y) = getxypos(cx, p.angle + angle_offset, p.radius + radius_offset)?;
    let bounds = || string_ttf(cx, &font_file, size, text_angle * DEG2RAD, x, y, &text);

    if cx.map_make.get() && p.url.truthy() {
        let b = bounds()?;
        let coords: Vec<f64> = image_map_transform(
            cx,
            &[(b[0], b[1]), (b[2], b[3]), (b[4], b[5]), (b[6], b[7])],
        );
        report_image_map(cx, "poly", &coords, &p.url)?;
    }

    super::svg::draw_text(cx, p, angle_offset)?;

    if p.guides.truthy() {
        let b = bounds()?;
        let guide_size = cx.fetch_conf(&["guides", "size"]).num();
        let color = cx
            .fetch_conf(&["guides", "color", "text"])
            .or(cx.fetch_conf(&["guides", "color", "default"]));
        let thickness = cx.fetch_conf(&["guides", "thickness"]).or(1.0);
        let guide_type = cx.fetch_conf(&["guides", "type"]).opt_str();
        let has = |names: &[&str]| {
            guide_type
                .as_ref()
                .is_none_or(|t| names.iter().any(|n| t.contains(n)))
        };
        let line = |points| draw_line(cx, points, &thickness, &color, &V::Undef);
        if has(&["cross", "hatch", "position"]) {
            line([x - guide_size, y, x + guide_size, y])?;
            line([x, y - guide_size, x, y + guide_size])?;
        }
        if has(&["outline", "box"]) {
            line([b[6], b[7], b[4], b[5]])?;
            line([b[4], b[5], b[2], b[3]])?;
            line([b[2], b[3], b[0], b[1]])?;
            line([b[0], b[1], b[6], b[7]])?;
        }
    }
    Ok(())
}

pub(super) fn text_angle_2(
    cx: &Ctx,
    angle: f64,
    is_rotated: bool,
    is_parallel: bool,
) -> Result<f64> {
    let quadrant = angle_quadrant(cx, angle)?;
    let mut textangle = if quadrant == 0 { -angle } else { 360.0 - angle };
    if is_rotated && quadrant >= 2 {
        textangle += 180.0;
    }
    if is_parallel {
        if is_rotated && (quadrant == 1 || quadrant == 3) {
            textangle += 90.0;
        } else {
            textangle -= 90.0;
        }
    }
    Ok(textangle)
}
