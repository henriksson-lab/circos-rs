//! Circular data visualization: a Rust version of [Circos](http://circos.ca).
//!
//! [`run`] draws the image described by a Circos configuration file, [`run_with_options`] adds
//! the equivalent of the command line options and in-memory files. [`api::CircosPlot`] builds a
//! plot without any files. Nothing is written to disk and there is no global state: runs are
//! independent and can take place in several threads at once.
//!
//! ```no_run
//! # fn main() -> Result<(), circos_rs::Error> {
//! use circos_rs::{RunOptions, run_with_options};
//!
//! let options = RunOptions {
//!     params: vec![("image/radius".into(), "500p".into())],
//!     ..Default::default()
//! };
//! let output = run_with_options(Some("circos.conf".as_ref()), &options)?;
//! println!("{}", output.svg.len());
//! let png: Vec<u8> = output.render_png()?;
//! # Ok(())
//! # }
//! ```
pub mod api;
mod assets;
mod circos;
mod perl;
mod png;

pub use circos::error::Error;

use circos::ctx::Ctx;
use perl::V;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Version of Circos whose behaviour this library follows.
pub const CIRCOS_VERSION: &str = circos::constants::VERSION;
/// Release date of [`CIRCOS_VERSION`].
pub const CIRCOS_VERSION_DATE: &str = circos::run::VERSION_DATE;

/// Options of the `circos` command that [`RunOptions::options`] accepts.
const OPTION_NAMES: &[&str] = &[
    "cdump",
    "color_cache_rebuild",
    "color_cache_static",
    "debug",
    "debug_group",
    "dir",
    "fakeerror",
    "file",
    "imagemap",
    "outputdir",
    "outputfile",
    "paranoid",
    "png",
    "randomcolor",
    "show_tick_labels",
    "show_ticks",
    "silent",
    "svg",
    "time",
    "timer",
    "timers",
    "warnings",
    "wmmn",
];

/// Settings for [`run_with_options`].
#[derive(Debug, Clone, Default)]
pub struct RunOptions {
    /// Command line options of `circos` by their full name without dash, e.g.
    /// `("outputdir", "/tmp")` or `("debug_group", "+io")`. Switches take `"1"` or `"0"`:
    /// `-nopng` is `("png", "0")`.
    pub options: Vec<(String, String)>,
    /// Configuration parameters to override, like `-param image/radius=500p`.
    pub params: Vec<(String, String)>,
    /// In-memory files, used in preference to files on disk. The key is the path by which the
    /// configuration refers to the file. This may include the configuration file itself.
    pub files: HashMap<String, Vec<u8>>,
    /// Produce no messages.
    pub silent: bool,
    /// Print messages on standard output while running instead of returning them.
    pub echo: bool,
    /// Fail before drawing if the directory for the image files does not exist.
    pub check_output_dir: bool,
}

/// Result of [`run_with_options`].
#[derive(Debug, Clone)]
pub struct Output {
    /// The SVG document. Empty if nothing was drawn (options `cdump` and `fakeerror`, or
    /// `debug_group` without a value).
    pub svg: String,
    /// Where the configuration and options place the SVG file; `None` if they ask for no SVG.
    pub svg_path: Option<PathBuf>,
    /// Where they place the PNG file; `None` if they ask for no PNG.
    pub png_path: Option<PathBuf>,
    /// HTML image map, if enabled.
    pub map: Option<String>,
    /// Where the image map goes, if enabled.
    pub map_path: Option<PathBuf>,
    /// The configuration, if the option `cdump` was given.
    pub config_dump: Option<String>,
    /// Progress messages and warnings, unless `silent` or `echo` was set.
    pub messages: Vec<String>,
    /// Whether the settings ask for a message about each output file.
    pub report_files: bool,
    /// SVG elements that upstream draws on the bitmap only.
    png_overlay: String,
    /// Differences of the bitmap (plain labels, thin shapes): position in `svg`, the text there, and the replacement.
    png_edits: Vec<circos::ctx::PngEdit>,
    /// Hash of `svg` as it was drawn, to which `png_edits` apply
    svg_hash: u64,
    fonts: Vec<png::NamedFont>,
    anti_aliasing: bool,
}

fn hash(s: &str) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut h = DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}

impl Output {
    /// Rasterise the image. Works regardless of `png_path`. If `svg` has been changed, it is drawn
    /// as any other program would: without the adaptations for bitmaps, which give thin shapes a
    /// width of at least a pixel and show `_` and `^` in labels as they are.
    pub fn render_png(&self) -> Result<Vec<u8>, Error> {
        let mut svg = std::borrow::Cow::Borrowed(self.svg.as_str());
        if !self.png_edits.is_empty() && self.svg_hash == hash(&self.svg) {
            let mut new = String::with_capacity(svg.len());
            let mut done = 0;
            for (start, from, to) in &self.png_edits {
                if self
                    .svg
                    .get(*start..)
                    .is_some_and(|s| s.starts_with(&**from))
                    && *start >= done
                {
                    new.push_str(&self.svg[done..*start]);
                    new.push_str(to);
                    done = start + from.len();
                }
            }
            new.push_str(&self.svg[done..]);
            svg = new.into();
        }
        if !self.png_overlay.is_empty()
            && let Some(body) = svg.trim_end().strip_suffix("</svg>")
        {
            svg = format!("{body}{}</svg>\n", self.png_overlay).into();
        }
        png::render_png(&svg, &self.fonts, self.anti_aliasing).map_err(|e| Error {
            category: "image".into(),
            id: "png".into(),
            message: format!("Cannot create the PNG image: {e}"),
        })
    }
}

/// Draw the image described by the configuration file `conf_path` and return it as SVG.
pub fn run(conf_path: &Path) -> Result<String, Error> {
    let options = RunOptions {
        silent: true,
        ..Default::default()
    };
    run_with_options(Some(conf_path), &options).map(|o| o.svg)
}

/// Draw the image described by the configuration file `conf_path`. If it is `None`,
/// `circos.conf` is searched for in and around the current directory.
pub fn run_with_options(conf_path: Option<&Path>, options: &RunOptions) -> Result<Output, Error> {
    let files = options
        .files
        .iter()
        .map(|(k, v)| (k.clone(), Arc::from(v.as_slice())))
        .collect();
    run_with_files(conf_path, options, files)
}

pub(crate) fn run_with_files(
    conf_path: Option<&Path>,
    options: &RunOptions,
    files: circos::ctx::VirtualFiles,
) -> Result<Output, Error> {
    let cx = Ctx::new(files, options.echo);
    set_options(&cx.opt, conf_path, options)?;
    let out = circos::run::run(&cx)?;
    let svg = cx.svg.take();
    let svg_hash = hash(&svg);
    Ok(Output {
        fonts: circos::font::used_fonts(&cx)?,
        svg,
        svg_path: out.svg.map(PathBuf::from),
        png_path: out.png.map(PathBuf::from),
        map: out.map.is_some().then_some(out.map_html),
        map_path: out.map.map(PathBuf::from),
        config_dump: out.config_dump,
        report_files: !cx.conf.get("silent").truthy()
            && !cx.opt.get("silent").truthy()
            && circos::debug::debug_or_group(&cx, "output"),
        messages: cx.messages.take(),
        png_overlay: out.png_overlay,
        png_edits: cx.png_edits.take(),
        svg_hash,
        anti_aliasing: circos::utils::not_defined_or_one(&cx.conf.get("anti_aliasing")),
    })
}

/// Fill `%OPT`.
fn set_options(opt: &V, conf_path: Option<&Path>, options: &RunOptions) -> Result<(), Error> {
    let bad = |what: &str| Error {
        category: "configuration".into(),
        id: "bad_command_line_options".into(),
        message: format!(
            "Some of the command-line options you provided [{what}] are either unknown or ambiguous."
        ),
    };
    if let Some(p) = conf_path {
        let p = p
            .to_str()
            .ok_or_else(|| bad("configfile: path is not valid UTF-8"))?;
        opt.set("configfile", p);
    }
    for (name, value) in &options.options {
        if !OPTION_NAMES.contains(&name.as_str()) {
            return Err(bad(name));
        }
        opt.set(name, value);
    }
    if options.check_output_dir {
        opt.set("_check_dir", 1);
    }
    if options.silent {
        opt.set("silent", 1);
    }
    if !options.params.is_empty() {
        let mut params = Vec::new();
        for (name, value) in &options.params {
            if name.is_empty() || name.contains('=') {
                return Err(bad(&format!("param {name}")));
            }
            params.push(V::from(format!("{name}={value}")));
        }
        opt.set("param", V::arr(params));
    }
    let mut argv = Vec::new();
    argv.extend(conf_path.map(|p| format!("-conf {}", p.display())));
    argv.extend(options.options.iter().map(|(k, v)| format!("-{k} {v}")));
    argv.extend(
        options
            .params
            .iter()
            .map(|(k, v)| format!("-param {k}={v}")),
    );
    if !argv.is_empty() {
        opt.set("_argv", argv.join(" "));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_can_cross_threads() {
        fn check<T: Send + Sync>() {}
        check::<Output>();
        check::<RunOptions>();
        check::<Error>();
    }

    #[test]
    fn options_are_checked() {
        let set = |o: &str, p: &str| {
            let opt = V::hash();
            let r = RunOptions {
                options: vec![(o.into(), "1".into())],
                params: vec![(p.into(), "a=b".into())],
                ..Default::default()
            };
            set_options(&opt, Some(Path::new("x.conf")), &r).map(|()| opt)
        };
        let opt = set("png", "image/radius").unwrap();
        assert_eq!(opt.get("param").at(0).str(), "image/radius=a=b");
        assert_eq!(opt.get("configfile").str(), "x.conf");
        assert!(set("nopng", "x").is_err());
        assert!(set("png", "a=b").is_err());
    }
}
