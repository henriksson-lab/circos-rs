//! Build Circos plots in code, without configuration or data files.
//!
//! The plot is translated to a configuration and drawn like any other, so its appearance is
//! that of the corresponding configuration file.
//!
//! ```no_run
//! # fn main() -> Result<(), circos_rs::Error> {
//! use circos_rs::api::{CircosPlot, PlotType};
//!
//! let mut plot = CircosPlot::new();
//!
//! // Define chromosomes
//! plot.add_chromosome("chr1", "1", 0, 247249719, "chr1");
//! plot.add_chromosome("chr2", "2", 0, 242951149, "chr2");
//!
//! // Add cytogenetic bands
//! plot.add_band("chr1", "p36.33", 0, 2300000, "gneg");
//!
//! // Add links between regions
//! plot.add_link("link1", "chr1", 1000, 5000, "chr2", 80000, 90000)
//!     .color("red")
//!     .thickness(3.0);
//!
//! // Add a histogram track
//! plot.add_plot(PlotType::Histogram)
//!     .r0(0.5)
//!     .r1(0.8)
//!     .add_point("chr1", 0, 5000000, 0.75)
//!     .add_point("chr1", 5000000, 10000000, -0.3);
//!
//! // Add highlights
//! plot.add_highlight("chr1", 50000000, 80000000)
//!     .color("blue")
//!     .r0(0.9)
//!     .r1(0.95);
//!
//! // Render
//! let svg = plot.render_svg()?;
//! # Ok(())
//! # }
//! ```
//!
//! Colors are names from the Circos palettes (`red`, `chr1`, `gpos50`, `blue_a3`,
//! `reds-7-seq-4`, ...), names given to [`CircosPlot::define_color`], or `r,g,b`. As in
//! Circos, elements with an unknown color name are drawn black. Text is checked when rendering: names and labels that Circos data files cannot represent are errors.

use crate::circos::ctx::VirtualFiles;
use crate::{Error, Output, RunOptions, run_with_files};
use regex::Regex;
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt::Write;
use std::path::Path;
use std::sync::{Arc, LazyLock};

/// A Circos plot built entirely in code.
#[derive(Debug, Clone)]
pub struct CircosPlot {
    /// Image radius in pixels.
    pub image_radius: f64,
    /// Angle offset in degrees (default -90, puts 0bp at top).
    pub angle_offset: f64,
    /// Background color; `transparent` for none. If this is not a color but the name of an image
    /// file, that image is used.
    pub background: String,
    /// Chromosomes units (e.g. 1_000_000 for Mb).
    pub chromosomes_units: f64,
    /// Whether to show the ticks defined with [`CircosPlot::add_ticks`].
    pub show_ticks: bool,
    /// Whether to show chromosome labels.
    pub show_labels: bool,
    /// Ideogram thickness in pixels.
    pub ideogram_thickness: f64,
    /// Ideogram radius as fraction of image radius.
    pub ideogram_radius_frac: f64,
    /// Default spacing between ideograms as fraction of total genome size.
    pub spacing_frac: f64,

    colors: BTreeMap<String, [u8; 3]>,
    chromosomes: Vec<Region>,
    bands: Vec<Region>,
    link_sets: Vec<LinkSet>,
    highlights: Vec<HighlightEntry>,
    highlight_r0: f64,
    highlight_r1: f64,
    plot_sets: Vec<PlotSet>,
    tick_defs: Vec<TickDef>,
}

/// A chromosome or a band.
#[derive(Debug, Clone)]
struct Region {
    chr: String,
    label: String,
    start: i64,
    end: i64,
    color: String,
}

#[derive(Debug, Clone)]
struct Link {
    ends: [(String, i64, i64); 2],
    color: Option<String>,
    thickness: Option<f64>,
}

/// A set of links with shared default styling.
#[derive(Debug, Clone)]
struct LinkSet {
    links: Vec<Link>,
    radius_frac: f64,
    bezier_radius_frac: f64,
    color: String,
    ribbon: bool,
}

#[derive(Debug, Clone)]
struct HighlightEntry {
    chr: String,
    start: i64,
    end: i64,
    color: Option<String>,
}

#[derive(Debug, Clone)]
enum Value {
    Number(f64),
    Text(String),
}

/// A data plot track. `None` leaves a setting at the default of the track type.
#[derive(Debug, Clone)]
struct PlotSet {
    plot_type: PlotType,
    data: Vec<(String, i64, i64, Value)>,
    r0_frac: f64,
    r1_frac: f64,
    color: Option<String>,
    fill_color: Option<String>,
    thickness: Option<f64>,
    glyph_size: Option<f64>,
    label_size: Option<f64>,
}

#[derive(Debug, Clone)]
struct TickDef {
    spacing_bp: f64,
    size_px: f64,
    show_label: bool,
}

/// Plot type for data tracks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlotType {
    Histogram,
    Heatmap,
    Scatter,
    Line,
    Text,
    Tile,
    Connector,
    Highlight,
}

impl PlotType {
    fn name(self) -> &'static str {
        match self {
            PlotType::Histogram => "histogram",
            PlotType::Heatmap => "heatmap",
            PlotType::Scatter => "scatter",
            PlotType::Line => "line",
            PlotType::Text => "text",
            PlotType::Tile => "tile",
            PlotType::Connector => "connector",
            PlotType::Highlight => "highlight",
        }
    }
}

// ---- builder helpers returned by add_* methods ---------------------------------------------

/// Builder for configuring a link that was just added.
pub struct LinkBuilder<'a>(&'a mut Link);

impl LinkBuilder<'_> {
    /// Set the color of this specific link, overriding the link set's default.
    pub fn color(self, color: &str) -> Self {
        self.0.color = Some(color.into());
        self
    }
    /// Set the stroke thickness of this specific link in pixels. Ribbons have no stroke.
    pub fn thickness(self, t: f64) -> Self {
        self.0.thickness = Some(t);
        self
    }
}

/// Builder for configuring a highlight that was just added.
pub struct HighlightBuilder<'a> {
    entry: &'a mut HighlightEntry,
    r0: &'a mut f64,
    r1: &'a mut f64,
}

impl HighlightBuilder<'_> {
    /// Set the color of this specific highlight entry (default red).
    pub fn color(self, color: &str) -> Self {
        self.entry.color = Some(color.into());
        self
    }
    /// Set the inner radius of all highlights, relative to the ideograms.
    pub fn r0(self, r0: f64) -> Self {
        *self.r0 = r0;
        self
    }
    /// Set the outer radius of all highlights, relative to the ideograms.
    pub fn r1(self, r1: f64) -> Self {
        *self.r1 = r1;
        self
    }
}

/// Builder for configuring a plot track that was just added.
pub struct PlotBuilder<'a>(&'a mut PlotSet);

impl PlotBuilder<'_> {
    /// Set the inner radius of this plot track, relative to the ideograms.
    pub fn r0(self, r0: f64) -> Self {
        self.0.r0_frac = r0;
        self
    }
    /// Set the outer radius of this plot track, relative to the ideograms.
    pub fn r1(self, r1: f64) -> Self {
        self.0.r1_frac = r1;
        self
    }
    /// Set the stroke/line color of this plot track. For heatmaps this can be a comma separated
    /// list of color names or a palette such as `blues-9-seq`.
    pub fn color(self, color: &str) -> Self {
        self.0.color = Some(color.into());
        self
    }
    /// Set the fill color of this plot track (used by histograms, for example).
    pub fn fill_color(self, color: &str) -> Self {
        self.0.fill_color = Some(color.into());
        self
    }
    /// Set the thickness in pixels of lines, connectors and of the outlines of histograms, heatmaps,
    /// highlights and scatter glyphs. For tiles this is their height. Text is not affected.
    pub fn thickness(self, t: f64) -> Self {
        self.0.thickness = Some(t);
        self
    }
    /// Set the glyph size (used by scatter plots) in pixels.
    pub fn glyph_size(self, s: f64) -> Self {
        self.0.glyph_size = Some(s);
        self
    }
    /// Set the label font size (used by text plots) in pixels.
    pub fn label_size(self, s: f64) -> Self {
        self.0.label_size = Some(s);
        self
    }
    /// Append a numeric data point at the given genomic region to this plot track.
    pub fn add_point(self, chr: &str, start: i64, end: i64, value: f64) -> Self {
        self.0
            .data
            .push((chr.into(), start, end, Value::Number(value)));
        self
    }
    /// Append a labeled text entry at the given genomic region to this plot track.
    pub fn add_text(self, chr: &str, start: i64, end: i64, label: &str) -> Self {
        self.0
            .data
            .push((chr.into(), start, end, Value::Text(label.into())));
        self
    }
}

/// `push` returning a reference to the new element.
fn push<T>(v: &mut Vec<T>, x: T) -> &mut T {
    let i = v.len();
    v.push(x);
    &mut v[i]
}

// ---- CircosPlot ----------------------------------------------------------------------------

impl CircosPlot {
    /// Create a new empty Circos plot with sensible defaults.
    pub fn new() -> Self {
        CircosPlot {
            image_radius: 1500.0,
            angle_offset: -90.0,
            background: "white".into(),
            chromosomes_units: 1_000_000.0,
            show_ticks: false,
            show_labels: true,
            ideogram_thickness: 100.0,
            ideogram_radius_frac: 0.85,
            spacing_frac: 0.005,
            colors: BTreeMap::new(),
            chromosomes: Vec::new(),
            bands: Vec::new(),
            link_sets: Vec::new(),
            highlights: Vec::new(),
            highlight_r0: 0.9,
            highlight_r1: 0.95,
            plot_sets: Vec::new(),
            tick_defs: Vec::new(),
        }
    }

    /// Define a named color or redefine an existing one. Case is ignored.
    pub fn define_color(&mut self, name: &str, r: u8, g: u8, b: u8) -> &mut Self {
        self.colors.insert(name.to_ascii_lowercase(), [r, g, b]);
        self
    }

    /// Add a chromosome.
    pub fn add_chromosome(
        &mut self,
        name: &str,
        label: &str,
        start: i64,
        end: i64,
        color: &str,
    ) -> &mut Self {
        self.chromosomes.push(Region {
            chr: name.into(),
            label: label.into(),
            start,
            end,
            color: color.into(),
        });
        self
    }

    /// Add a cytogenetic band on a chromosome.
    pub fn add_band(
        &mut self,
        chr: &str,
        name: &str,
        start: i64,
        end: i64,
        color: &str,
    ) -> &mut Self {
        self.bands.push(Region {
            chr: chr.into(),
            label: name.into(),
            start,
            end,
            color: color.into(),
        });
        self
    }

    /// Start a new link set with default settings. The `link_*` methods configure it.
    pub fn new_link_set(&mut self) -> &mut Self {
        self.push_link_set();
        self
    }
    fn push_link_set(&mut self) {
        self.link_sets.push(LinkSet {
            links: Vec::new(),
            radius_frac: 0.9,
            bezier_radius_frac: 0.2,
            color: "lgrey".into(),
            ribbon: false,
        });
    }

    /// Add a link between two genomic regions. Creates a new link set if none exists.
    /// `_id` is for the reader of the code; it does not affect the image.
    #[allow(clippy::too_many_arguments)]
    pub fn add_link(
        &mut self,
        _id: &str,
        chr1: &str,
        start1: i64,
        end1: i64,
        chr2: &str,
        start2: i64,
        end2: i64,
    ) -> LinkBuilder<'_> {
        if self.link_sets.is_empty() {
            self.push_link_set();
        }
        let last = self.link_sets.len() - 1;
        LinkBuilder(push(
            &mut self.link_sets[last].links,
            Link {
                ends: [(chr1.into(), start1, end1), (chr2.into(), start2, end2)],
                color: None,
                thickness: None,
            },
        ))
    }

    /// Set the current (last) link set's radius, relative to the ideograms.
    pub fn link_radius(&mut self, frac: f64) -> &mut Self {
        if let Some(ls) = self.link_sets.last_mut() {
            ls.radius_frac = frac;
        }
        self
    }

    /// Set the current link set's bezier radius.
    pub fn link_bezier_radius(&mut self, frac: f64) -> &mut Self {
        if let Some(ls) = self.link_sets.last_mut() {
            ls.bezier_radius_frac = frac;
        }
        self
    }

    /// Draw the current link set as ribbons.
    pub fn link_ribbon(&mut self, ribbon: bool) -> &mut Self {
        if let Some(ls) = self.link_sets.last_mut() {
            ls.ribbon = ribbon;
        }
        self
    }

    /// Set the default color for the current link set.
    pub fn link_color(&mut self, color: &str) -> &mut Self {
        if let Some(ls) = self.link_sets.last_mut() {
            ls.color = color.into();
        }
        self
    }

    /// Add a highlight region.
    pub fn add_highlight(&mut self, chr: &str, start: i64, end: i64) -> HighlightBuilder<'_> {
        HighlightBuilder {
            entry: push(
                &mut self.highlights,
                HighlightEntry {
                    chr: chr.into(),
                    start,
                    end,
                    color: None,
                },
            ),
            r0: &mut self.highlight_r0,
            r1: &mut self.highlight_r1,
        }
    }

    /// Add a new data plot track. Use the returned builder to configure it and add data.
    pub fn add_plot(&mut self, plot_type: PlotType) -> PlotBuilder<'_> {
        PlotBuilder(push(
            &mut self.plot_sets,
            PlotSet {
                plot_type,
                data: Vec::new(),
                r0_frac: 0.5,
                r1_frac: 0.8,
                color: None,
                fill_color: None,
                thickness: None,
                glyph_size: None,
                label_size: None,
            },
        ))
    }

    /// Add tick marks every `spacing_bp` bases, `size_px` pixels long, and turn ticks on. In small
    /// images long tick labels can reach the chromosome labels.
    pub fn add_ticks(&mut self, spacing_bp: f64, size_px: f64, show_label: bool) -> &mut Self {
        self.show_ticks = true;
        self.tick_defs.push(TickDef {
            spacing_bp,
            size_px,
            show_label,
        });
        self
    }

    /// Render the plot to an SVG string. At least one chromosome is required.
    pub fn render_svg(&self) -> Result<String, Error> {
        self.render().map(|o| o.svg)
    }

    /// Render to PNG bytes.
    pub fn render_png(&self) -> Result<Vec<u8>, Error> {
        self.render()?.render_png()
    }

    /// Render once for use as both SVG and PNG.
    pub fn render(&self) -> Result<Output, Error> {
        let mut files = VirtualFiles::new();
        for (k, v) in self.files()? {
            files.insert(k, Arc::from(v.into_bytes()));
        }
        files.extend(ETC.iter().map(|(k, v)| (k.clone(), v.clone())));
        let options = RunOptions {
            silent: true,
            ..Default::default()
        };
        run_with_files(Some(Path::new(CONF)), &options, files).map_err(|mut e| {
            for c in &self.chromosomes {
                if let Ok(Cow::Owned(id)) = chr(&c.chr) {
                    e.message = e
                        .message
                        .replace(&format!("[{id}]"), &format!("[{}]", c.chr));
                }
            }
            e
        })
    }

    /// The configuration file [`CONF`] and the data files it refers to.
    fn files(&self) -> Result<Vec<(String, String)>, Error> {
        let mut files = Vec::new();
        let mut add = |name: &str, body: String| {
            let path = format!("{DIR}/{name}");
            files.push((path.clone(), body));
            path
        };

        let mut data = String::new();
        for c in &self.chromosomes {
            line(&mut data, |o| {
                *o += &format!("chr\t-\t{}\t{}\t", chr(&c.chr)?, label(&c.label)?);
                *o += &format!("{}\t{}\t{}", c.start, c.end, karyotype_color(&c.color)?);
                Ok(())
            })?;
        }
        for b in &self.bands {
            line(&mut data, |o| {
                let name = label(&b.label)?;
                *o += &format!("band\t{}\t{name}\t{name}\t", chr(&b.chr)?);
                *o += &format!("{}\t{}\t{}", b.start, b.end, karyotype_color(&b.color)?);
                Ok(())
            })?;
        }
        if self.chromosomes.is_empty() {
            return Err(invalid("The plot has no chromosomes.".into()));
        }

        let mut conf = String::new();
        let o = &mut conf;
        put(o, "karyotype", add("karyotype.txt", data));
        let units = positive(self.chromosomes_units, "chromosomes_units")?;
        put(o, "chromosomes_units", units);
        put(o, "chromosomes_display_default", "yes");

        open(o, "image");
        put(o, "dir", ".");
        put(o, "file", "circos.svg");
        put(o, "png", "no");
        put(o, "svg", "yes");
        put(
            o,
            "radius",
            px(positive(self.image_radius, "image_radius")?, "image_radius")?,
        );
        put(
            o,
            "angle_offset",
            finite(self.angle_offset, "angle_offset")?,
        );
        put(o, "background", color(&self.background)?);
        put(o, "auto_alpha_colors", "yes");
        put(o, "auto_alpha_steps", "5");
        close(o, "image");

        open(o, "ideogram");
        open(o, "spacing");
        put(o, "default", rel(self.spacing_frac, "spacing_frac")?);
        close(o, "spacing");
        put(
            o,
            "radius",
            rel(self.ideogram_radius_frac, "ideogram_radius_frac")?,
        );
        put(
            o,
            "thickness",
            px(self.ideogram_thickness, "ideogram_thickness")?,
        );
        put(o, "fill", "yes");
        put(o, "stroke_thickness", "2p");
        put(o, "stroke_color", "black");
        put(o, "show_bands", "yes");
        put(o, "fill_bands", "yes");
        put(o, "show_label", if self.show_labels { "yes" } else { "no" });
        put(o, "label_font", "default");
        put(o, "label_radius", "dims(ideogram,radius_outer) + 29p");
        put(o, "label_size", "36p");
        put(o, "label_parallel", "no");
        close(o, "ideogram");

        if self.show_ticks && !self.tick_defs.is_empty() {
            put(o, "show_ticks", "yes");
            put(o, "show_tick_labels", "yes");
            open(o, "ticks");
            put(o, "radius", "dims(ideogram,radius_outer)");
            put(o, "color", "black");
            put(o, "thickness", "2p");
            put(o, "multiplier", "1");
            put(o, "format", "%d");
            for t in &self.tick_defs {
                open(o, "tick");
                put(
                    o,
                    "spacing",
                    format!("{}b", positive(t.spacing_bp, "tick spacing")?),
                );
                put(o, "size", px(t.size_px, "tick size")?);
                put(o, "show_label", if t.show_label { "yes" } else { "no" });
                put(o, "label_size", "12p");
                put(o, "label_offset", "5p");
                close(o, "tick");
            }
            close(o, "ticks");
        }

        if !self.highlights.is_empty() {
            let mut data = String::new();
            for h in &self.highlights {
                line(&mut data, |o| {
                    *o += &format!("{}\t{}\t{}\t", chr(&h.chr)?, h.start, h.end);
                    let c = h.color.as_deref().unwrap_or("red");
                    *o += &format!("fill_color={}", option_color(c)?);
                    Ok(())
                })?;
            }
            open(o, "highlights");
            open(o, "highlight");
            put(o, "file", add("highlights.txt", data));
            put(o, "r0", rel(self.highlight_r0, "highlight r0")?);
            put(o, "r1", rel(self.highlight_r1, "highlight r1")?);
            close(o, "highlight");
            close(o, "highlights");
        }

        let mut max_links = 25_000;
        open(o, "links");
        for (i, ls) in self.link_sets.iter().enumerate() {
            if ls.links.is_empty() {
                continue;
            }
            max_links = max_links.max(ls.links.len());
            let mut data = String::new();
            for l in &ls.links {
                line(&mut data, |o| {
                    for (c, start, end) in &l.ends {
                        *o += &format!("{}\t{start}\t{end}\t", chr(c)?);
                    }
                    let mut opts = Vec::new();
                    if let Some(c) = &l.color {
                        opts.push(format!("color={}", option_color(c)?));
                    }
                    if let Some(t) = l.thickness {
                        opts.push(format!("thickness={}", px(t, "link thickness")?));
                    }
                    o.push_str(opts.join(",").trim_end());
                    Ok(())
                })?;
            }
            open(o, "link");
            put(o, "file", add(&format!("links{i}.txt"), data));
            put(o, "radius", rel(ls.radius_frac, "link radius")?);
            put(
                o,
                "bezier_radius",
                rel(ls.bezier_radius_frac, "link bezier radius")?,
            );
            put(o, "crest", "1");
            put(o, "color", color(&ls.color)?);
            put(o, "thickness", "1p");
            put(o, "ribbon", if ls.ribbon { "yes" } else { "no" });
            close(o, "link");
        }
        close(o, "links");

        let mut max_points = 25_000.max(self.highlights.len());
        open(o, "plots");
        for (i, p) in self.plot_sets.iter().enumerate() {
            if p.data.is_empty() {
                continue;
            }
            max_points = max_points.max(p.data.len());
            let mut data = String::new();
            for (c, start, end, value) in &p.data {
                line(&mut data, |o| {
                    *o += &format!("{}\t{start}\t{end}\t", chr(c)?);
                    match value {
                        Value::Number(n) => *o += &format!("{}", finite(*n, "data value")?),
                        // A last field with "=" would be taken for options.
                        Value::Text(t) if t.contains('=') => *o += &format!("{}\tz=0", label(t)?),
                        Value::Text(t) => *o += label(t)?,
                    }
                    Ok(())
                })?;
            }
            open(o, "plot");
            put(o, "type", p.plot_type.name());
            put(o, "file", add(&format!("plot{i}.txt"), data));
            put(o, "r0", rel(p.r0_frac, "plot r0")?);
            put(o, "r1", rel(p.r1_frac, "plot r1")?);
            if let Some(c) = &p.color {
                put(o, "color", color_list(c)?);
            }
            if let Some(c) = &p.fill_color {
                put(o, "fill_color", color_list(c)?);
            }
            let thickness = match p.plot_type {
                PlotType::Heatmap | PlotType::Highlight | PlotType::Scatter => "stroke_thickness",
                _ => "thickness",
            };
            if p.plot_type == PlotType::Scatter && p.thickness.is_some_and(|t| t > 0.0) {
                put(o, "stroke_color", "black");
            }
            for (name, size) in [
                (thickness, p.thickness),
                ("glyph_size", p.glyph_size),
                ("label_size", p.label_size),
            ] {
                if let Some(s) = size {
                    put(o, name, px(s, name)?);
                }
            }
            close(o, "plot");
        }
        close(o, "plots");

        o.push_str("<<include etc/colors_fonts_patterns.conf>>\n");
        if !self.colors.is_empty() {
            open(o, "colors");
            for (name, [r, g, b]) in &self.colors {
                if !COLOR_NAME.is_match(name) {
                    return Err(invalid(format!("[{name}] is not a valid color name.")));
                }
                put(o, &format!("{name}*"), format!("{r},{g},{b}"));
            }
            close(o, "colors");
        }
        o.push_str("<<include etc/housekeeping.conf>>\n");
        // Labels may contain spaces.
        put(o, "file_delim*", "\\t");
        put(o, "file_delim_collapse*", "no");
        // Bands need not cover the chromosomes, for example.
        put(o, "paranoid*", "no");
        put(o, "max_ideograms*", self.chromosomes.len().max(200));
        put(o, "max_links*", max_links);
        put(o, "max_points_per_track*", max_points);

        files.push((CONF.into(), conf));
        Ok(files)
    }
}

impl Default for CircosPlot {
    /// Same as [`CircosPlot::new`].
    fn default() -> Self {
        Self::new()
    }
}

// ---- generation of the configuration -------------------------------------------------------

const DIR: &str = "circos_rs_api";
const CONF: &str = "circos_rs_api/circos.conf";

/// The configuration files and fonts of the distribution under every name by which they refer to
/// each other, so that files in the current directory do not take their place.
static ETC: LazyLock<Vec<(String, Arc<[u8]>)>> = LazyLock::new(|| {
    let mut v = Vec::new();
    for (path, data) in crate::assets::ASSETS {
        let rel = path.strip_prefix("etc/");
        if rel.is_some() || path.starts_with("fonts/") {
            let data: Arc<[u8]> = Arc::from(*data);
            v.extend(rel.map(|rel| (rel.to_string(), data.clone())));
            v.push((path.to_string(), data));
        }
    }
    v
});

// Constant patterns: the `unwrap`s cannot fail.
static COLOR_NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z0-9_-]+$").unwrap());
static COLOR_VALUE: LazyLock<Regex> = LazyLock::new(|| {
    let n = r"\s*\d{1,3}(\.\d+)?\s*";
    Regex::new(&format!("^{n},{n},{n}(,{n})?$")).unwrap()
});
/// Same as the check of data files.
static CHR_NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z0-9_.:&|-]+$").unwrap());

fn invalid(message: String) -> Error {
    Error {
        category: "api".into(),
        id: "invalid_value".into(),
        message,
    }
}

/// Append one line of a data file.
fn line(out: &mut String, f: impl FnOnce(&mut String) -> Result<(), Error>) -> Result<(), Error> {
    f(out)?;
    out.push('\n');
    Ok(())
}
fn put(out: &mut String, key: &str, value: impl std::fmt::Display) {
    let _ = writeln!(out, "{key} = {value}");
}
fn open(out: &mut String, block: &str) {
    let _ = writeln!(out, "<{block}>");
}
fn close(out: &mut String, block: &str) {
    let _ = writeln!(out, "</{block}>");
}

fn finite(x: f64, what: &str) -> Result<f64, Error> {
    if x.is_finite() {
        Ok(x)
    } else {
        Err(invalid(format!("The {what} [{x}] is not a finite number.")))
    }
}
fn positive(x: f64, what: &str) -> Result<f64, Error> {
    if x > 0.0 {
        finite(x, what)
    } else {
        Err(invalid(format!("The {what} [{x}] is not positive.")))
    }
}
fn px(x: f64, what: &str) -> Result<String, Error> {
    Ok(format!("{}p", finite(x, what)?))
}
fn rel(x: f64, what: &str) -> Result<String, Error> {
    Ok(format!("{}r", finite(x, what)?))
}
/// Name of a chromosome in the generated files. Names with a meaning in the configuration
/// (`-a`, `a:1-5`, `default`, `|`) are written as `&` and the name with `&` and `:` replaced,
/// which has none.
fn chr(s: &str) -> Result<Cow<'_, str>, Error> {
    if !CHR_NAME.is_match(s) {
        return Err(invalid(format!(
            "[{s}] is not a valid chromosome name. Use letters, digits and _.:&|-"
        )));
    }
    Ok(
        if s.starts_with(['-', '&']) || s.contains(':') || ["default", "|"].contains(&s) {
            format!("&{}", s.replace('&', "&a").replace(':', "&c")).into()
        } else {
            s.into()
        },
    )
}
/// Text for one field of a tab separated file.
fn label(s: &str) -> Result<&str, Error> {
    // In data files, "#" after white space starts a comment.
    let comment = s
        .char_indices()
        .any(|(i, c)| c == '#' && s[..i].chars().next_back().is_none_or(char::is_whitespace));
    if s.trim().is_empty() || s.trim() != s || s.chars().any(char::is_control) || comment {
        return Err(invalid(format!(
            "[{}] is not a valid label. Labels cannot be empty, start or end with white space, or contain control characters or a word that starts with #.",
            s.escape_debug()
        )));
    }
    Ok(s)
}
/// A color name or r,g,b[,a]. Names are lower case, like those in the palettes.
fn color(s: &str) -> Result<String, Error> {
    if COLOR_NAME.is_match(s) || COLOR_VALUE.is_match(s) {
        Ok(s.to_ascii_lowercase()
            .replace(|c: char| c.is_whitespace(), ""))
    } else {
        Err(invalid(format!(
            "[{}] is not a valid color. Use a name or r,g,b.",
            s.escape_debug()
        )))
    }
}
/// A color, or color names separated by commas.
fn color_list(s: &str) -> Result<String, Error> {
    if COLOR_VALUE.is_match(s) {
        return color(s);
    }
    let names: Result<Vec<_>, _> = s.split(',').map(|c| color(c.trim())).collect();
    Ok(names?.join(","))
}
/// A color inside the comma separated options of a data file.
fn option_color(s: &str) -> Result<String, Error> {
    let c = color(s)?;
    Ok(if c.contains(',') { format!("({c})") } else { c })
}
/// A color in a karyotype file.
fn karyotype_color(s: &str) -> Result<String, Error> {
    color(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A plot using every feature. Its files also run with upstream Circos, see
    /// `write_files_for_upstream`.
    fn example() -> CircosPlot {
        let mut p = CircosPlot::new();
        p.image_radius = 400.0;
        p.ideogram_thickness = 30.0;
        p.define_color("Mine", 10, 200, 30)
            .define_color("red", 255, 0, 0);
        p.add_chromosome("a1", "first one", 0, 5_000_000, "chr1")
            .add_chromosome(
                "a2",
                "x=y #2".replace(" #", "#").as_str(),
                0,
                3_000_000,
                "120,130,140",
            )
            .add_band("a1", "p1", 0, 1_000_000, "gpos50")
            .add_band("a1", "p2", 1_000_000, 2_000_000, "Mine");
        p.add_ticks(500_000.0, 8.0, true);
        p.add_highlight("a1", 0, 900_000)
            .color("10,20,30")
            .r0(0.9)
            .r1(0.98);
        p.add_highlight("a2", 0, 900_000);
        p.add_link("l", "a1", 0, 100_000, "a2", 5_000, 90_000)
            .color("0,0,255")
            .thickness(3.0);
        p.add_link("m", "a1", 500_000, 600_000, "a2", 5_000, 90_000);
        p.new_link_set()
            .link_ribbon(true)
            .link_color("mine")
            .link_radius(0.4);
        p.add_link("n", "a1", 1_500_000, 1_600_000, "a2", 500_000, 900_000);
        for t in [
            PlotType::Histogram,
            PlotType::Heatmap,
            PlotType::Scatter,
            PlotType::Line,
            PlotType::Tile,
            PlotType::Connector,
            PlotType::Highlight,
        ] {
            let r = 0.45 + 0.05 * f64::from(t as u8 % 8);
            p.add_plot(t)
                .r0(r)
                .r1(r + 0.04)
                .add_point("a1", 0, 500_000, 0.75)
                .add_point("a1", 500_000, 1_000_000, 0.25)
                .add_point("a2", 500_000, 1_000_000, 1e-7);
        }
        p.add_plot(PlotType::Text)
            .r0(0.25)
            .r1(0.44)
            .label_size(10.0)
            .color("Mine")
            .add_text("a1", 10_000, 20_000, "two words")
            .add_text("a2", 10_000, 20_000, "k=v");
        p
    }

    /// Writes the generated files to `$CIRCOS_API_DUMP` for a check with upstream Circos.
    #[test]
    fn write_files_for_upstream() {
        let files = example().files().unwrap();
        assert_eq!(files.last().unwrap().0, CONF);
        if let Some(dir) = std::env::var_os("CIRCOS_API_DUMP") {
            for (name, body) in files {
                let path = Path::new(&dir).join(name);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, body).unwrap();
            }
        }
    }

    #[test]
    fn strings_cannot_leave_their_field() {
        let bad = |f: &dyn Fn(&mut CircosPlot)| {
            let mut p = example();
            f(&mut p);
            assert_eq!(p.files().unwrap_err().id, "invalid_value");
        };
        for s in [
            "",
            "a b",
            "a\nkaryotype = /etc/passwd",
            "a;",
            "eval(1)",
            "a\t0",
        ] {
            bad(&|p| p.background = s.into());
            bad(&|p| {
                p.add_chromosome(s, "l", 0, 1, "red");
            });
            bad(&|p| {
                p.add_highlight("a1", 0, 1).color(s);
            });
            bad(&|p| {
                p.add_link("i", s, 0, 1, "a1", 0, 1);
            });
        }
        for s in ["", " a", "a\n", "a\tb", "#a", "a #b"] {
            bad(&|p| {
                p.add_chromosome("c", s, 0, 1, "red");
            });
            bad(&|p| {
                p.add_plot(PlotType::Text).add_text("a1", 0, 1, s);
            });
        }
        bad(&|p| {
            p.define_color("a = b", 0, 0, 0);
        });
        bad(&|p| {
            p.add_ticks(f64::NAN, 1.0, true);
        });
        bad(&|p| {
            p.add_ticks(0.0, 1.0, true);
        });
        bad(&|p| p.image_radius = f64::INFINITY);
        bad(&|p| {
            p.add_plot(PlotType::Line).add_point("a1", 0, 1, f64::NAN);
        });
        bad(&|p| *p = CircosPlot::new());
    }

    #[test]
    fn thickness_of_plots() {
        use PlotType::*;
        for (plot_type, changes) in [
            (Histogram, true),
            (Line, true),
            (Connector, true),
            (Highlight, true),
            (Heatmap, true),
            (Scatter, true),
            (Text, false),
        ] {
            let svg = |t: Option<f64>| {
                let mut p = CircosPlot::new();
                p.add_chromosome("a", "a", 0, 1000, "red");
                let mut b = p.add_plot(plot_type).add_point("a", 10, 90, 1.0);
                b = b.add_point("a", 200, 300, 3.0);
                if let Some(t) = t {
                    b.thickness(t);
                }
                p.render_svg().unwrap()
            };
            assert_eq!(svg(None) != svg(Some(7.0)), changes, "{plot_type:?}");
            assert_eq!(
                svg(Some(7.0)).contains("stroke-width:7.0"),
                changes,
                "{plot_type:?}"
            );
        }
    }

    #[test]
    fn errors_have_the_given_names() {
        let mut p = example();
        for _ in 0..2 {
            p.add_chromosome("x:1", "x", 0, 10, "red");
        }
        let e = p.render().unwrap_err().to_string();
        assert!(e.contains("[x:1]"), "{e}");
    }

    #[test]
    fn changed_svg_can_be_rendered() {
        let mut out = example().render().unwrap();
        // More than the example may have
        out.png_edits.push((
            out.svg.rfind("<g ").unwrap(),
            "<".into(),
            "<!-- -->\n<".into(),
        ));
        out.png_edits.sort_by_key(|e| e.0);
        out.render_png().unwrap();
        let svg = out.svg.clone();
        let at = svg.find("<g ").unwrap();
        for n in 0..50 {
            out.svg = format!("{}<!--{}-->{}", &svg[..at], "x".repeat(n), &svg[at..]);
            out.render_png().unwrap();
        }
    }

    #[test]
    fn renders() {
        let svg = example().render_svg().unwrap();
        for s in ["first one", "two words", "k=v", "rgb(10,200,30)"] {
            assert!(svg.contains(s), "{s}");
        }
        let png = example().render_png().unwrap();
        assert_eq!(&png[1..4], b"PNG");
    }

    #[test]
    fn any_number_and_names_of_chromosomes() {
        let mut p = CircosPlot::new();
        p.image_radius = 300.0;
        let names = [
            "-a", "a", "a:1-5", "HLA:A", ":", "&", "&&c", "&:", "default", "-", "|", "0", "a|b",
            "a&c",
        ];
        let numbered: Vec<String> = (0..300).map(|i| format!("n{i}")).collect();
        let all = names.into_iter().chain(numbered.iter().map(String::as_str));
        for (i, name) in all.clone().enumerate() {
            p.add_chromosome(name, &format!("label{i}."), 0, 1_000, "red");
        }
        let track = p.add_plot(PlotType::Scatter);
        all.clone()
            .fold(track, |t, name| t.add_point(name, 1, 900, 1.0));
        let svg = p.render_svg().unwrap();
        // The labels are in the order given.
        let mut rest = svg.as_str();
        for i in 0..all.clone().count() {
            let label = format!(">label{i}.<");
            rest = rest.split_once(&label).expect(&label).1;
        }
        assert_eq!(svg.matches("<circle").count(), all.count());
    }

    #[test]
    fn embedded_files_are_found_before_those_in_the_current_directory() {
        let cx = crate::circos::ctx::Ctx::new(ETC.iter().cloned().collect(), false);
        let conf = cx.read_text("etc/fonts.conf").unwrap();
        let fonts = conf
            .lines()
            .filter_map(|l| l.split_once('=')?.1.trim().split(['#', ' ', ',']).next());
        let fonts: Vec<&str> = fonts.filter(|f| f.starts_with("fonts/modern/")).collect();
        assert!(!fonts.is_empty());
        for f in fonts {
            assert!(cx.files.contains_key(f), "{f}");
        }
    }
}
