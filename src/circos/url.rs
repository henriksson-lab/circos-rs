//! Circos::URL.
use super::ctx::Ctx;
use super::debug::dbg_group;
use super::error::{Result, fatal_error, warning};
use super::utils::seek_parameter;
use crate::perl::V;

/// `format_url(url=>..,param_path=>[..])`: replace each `[PARAM]` by the value of the parameter
/// found in `param_path`. Undef if the element is to have no url.
pub(crate) fn format_url(cx: &Ctx, url: &V, param_path: &[V]) -> Result<V> {
    let Some(url) = url.opt_str() else {
        return Ok(V::Undef);
    };
    let missing = cx
        .fetch_conf(&["image", "image_map_missing_parameter"])
        .str();
    let point = param_path
        .first()
        .map(|p| p.get("data").at(0))
        .unwrap_or_default();
    let mut out = String::with_capacity(url.len());
    let mut rest = url.as_str();
    while let Some(close) = rest.find(']') {
        let head = &rest[..close];
        // The innermost opening bracket; `[]` is not a parameter.
        let Some(open) = head.rfind('[').filter(|o| o + 1 < close) else {
            out.push_str(&rest[..=close]);
            rest = &rest[close + 1..];
            continue;
        };
        let param = &head[open + 1..];
        out.push_str(&head[..open]);
        rest = &rest[close + 1..];
        let value = Some(point.get(param))
            .filter(V::defined)
            .unwrap_or_else(|| seek_parameter(param, param_path));
        dbg_group!(cx, "url", "format_url", &url, param, &value);
        if value.defined() {
            out.push_str(&value.str());
        } else if missing == "exit" {
            return Err(fatal_error(
                cx,
                "map",
                "url_param_not_set",
                &[(&url).into(), param.into()],
            ));
        } else if missing.contains("removeurl") {
            return Ok(V::Undef);
        } else if missing.contains("ignoreparam") {
            out.push_str(&format!("[{param}]"));
        } else {
            // removeparam
            warning(
                cx,
                "general",
                &[format!("You have tried to use the URL {url} for an image map, but the parameter in the url [{param}] has no value defined for this data point or data set. This parameter is being removed from the URL of this element. Use the image_map_missing_parameter setting in the <image> block to adjust this behaviour.").into()],
            );
        }
    }
    out.push_str(rest);
    dbg_group!(cx, "url", "format_url_done", &out);
    Ok(out.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    // Expected values are from Circos::URL, except for `removeparam`, where upstream exits.
    #[test]
    fn parameters_in_urls() {
        let point = V::hash_of([
            (
                "data",
                V::arr(vec![V::hash_of([
                    ("chr", "hs1".into()),
                    ("start", 10.into()),
                ])]),
            ),
            ("param", V::hash_of([("id", "q1".into())])),
        ]);
        for (missing, url, want) in [
            (
                "exit",
                "http://x/[id]?c=[chr]&s=[start]",
                Some("http://x/q1?c=hs1&s=10"),
            ),
            ("ignoreparam", "[nope]-[id]", Some("[nope]-q1")),
            ("ignoreparam", "a[]b[x[id]]", Some("a[]b[xq1]")),
            ("removeurl", "[nope]-[id]", None),
            ("removeparam", "[nope]-[id]", Some("-q1")),
        ] {
            let cx = Ctx::new(Default::default(), false);
            cx.conf
                .set_path(&["image", "image_map_missing_parameter"], missing);
            let got = format_url(&cx, &url.into(), std::slice::from_ref(&point)).unwrap();
            assert_eq!(got.opt_str().as_deref(), want, "{url}");
        }
    }
}
