# circos-rs

A pure Rust implementation of [Circos](http://circos.ca/), the circular data visualization tool originally written in Perl. Produces publication-quality circular plots of genomic data and annotations.

* 2026-12-29: Version 0.2.0. Translated again from Circos 0.69-10 (was 0.52), with a new API. The license is now GPL, as upstream
* 2026-08-01: CI added, benchmarks updated
* 2026-05-16: New audit round. More testing needed but possibly complete. Be vigilant for translation bugs

## This is an LLM-mediated faithful translation, not the original code

* You can [see how we approach translations here](https://github.com/henriksson-lab/rustification)
* In short, we mostly agree with [this manifesto](https://rewrites.bio/)
* **Check the original GitHub pages for information about the package**. This README is kept sparse on purpose. It is not meant to be the primary source of information.
* Translations are not endorsed by the original authors unless otherwise noted. **Do not send bug
  reports to the original developers**. Use the Rust translation GitHub issues page instead.
* If this is scientific code and you use it for your research:
  * Please cite the original authors
  * Behavior is not guaranteed to be the same as the original version. Be sure to specify the git commit hash of the Rust translation
  * If you like our translations, feel free to also cite [our preprint](https://doi.org/10.48550/arXiv.2608.13029)

## Relation to the original

This version follows Circos 0.69-10. Of the 94 images of the 0.67 tutorial collection that the original
can draw, 87 have the same SVG elements, coordinates and colors, after correction of listed bugs of the
original such as inverted transparency. The other seven differ for known reasons: more corrected bugs, or
random numbers. PNG images are drawn from the SVG and not by GD, so they are similar but not identical.

* [UPSTREAM_BUGS.md](UPSTREAM_BUGS.md): bugs of the original that are not reproduced
* [DEVIATIONS.md](DEVIATIONS.md): other differences, and limits

## Features

- **Config-compatible**: Reads the same Config::General format configuration files as the original Perl Circos
- **Karyotype support**: Parses standard karyotype files with chromosome and cytogenetic band definitions
- **SVG output**: High-quality scalable vector graphics output
- **PNG output**: Rasterized output via resvg/tiny-skia
- **Image maps**: HTML maps with links for the elements of the image
- **Ideograms**: Circular chromosome display with cytogenetic bands, labels, and tick marks
- **Links**: Bezier curve connections between genomic positions with rule-based styling
- **Ribbons**: Filled bezier ribbon connections
- **Plots**: Histogram, heatmap, scatter, line, text, tile, and connector plot types
- **Rules**: Expression-based conditional styling with variable substitution
- **Highlights**: Colored background regions

## Installation

```bash
cargo install circos-rs
```

Or build from source:

```bash
git clone <repo>
cd circos-rs
cargo build --release
```

## Usage

### Command Line

The options are those of the original `circos` program (0.69-10). `circos-rs -help` lists them.

```bash
# Files are named and placed as set in the <image> block of the configuration
circos-rs -conf circos.conf

# Choose the output; SVG only
circos-rs -conf circos.conf -outputdir /tmp -outputfile myplot -nopng

# Override configuration parameters
circos-rs -conf circos.conf -param image/radius=500p -param "chromosomes=hs1;hs2;hs3"

# Without -conf, circos.conf is searched for in and around the current directory
circos-rs
```

`etc/`, the fonts and the karyotypes of the Circos distribution are built in. Files with the same
name on disk take precedence.

### As a Library (from config file)

```rust
use std::path::Path;

let svg: String = circos_rs::run(Path::new("circos.conf"))?;
std::fs::write("output.svg", svg)?;
```

With options, in-memory files, PNG output and image map:

```rust
use circos_rs::{RunOptions, run_with_options};

let mut options = RunOptions {
    params: vec![("image/radius".into(), "500p".into())],
    silent: true,
    ..Default::default()
};
// Used where the configuration says "file = data/genes.txt"
options.files.insert("data/genes.txt".into(), b"hs1 1000 2000 0.5\n".to_vec());

let output = run_with_options(Some("circos.conf".as_ref()), &options)?;
std::fs::write("output.svg", &output.svg)?;
std::fs::write("output.png", output.render_png()?)?;
```

The library writes no files and has no global state, so plots can be drawn in several threads.

### As a Library (programmatic API, no files needed)

```rust
use circos_rs::api::{CircosPlot, PlotType};

let mut plot = CircosPlot::new();
plot.image_radius = 1500.0;

// Define chromosomes
plot.add_chromosome("chr1", "1", 0, 247_249_719, "chr1");
plot.add_chromosome("chr2", "2", 0, 242_951_149, "chr2");

// Add cytogenetic bands
plot.add_band("chr1", "p36.33", 0, 2_300_000, "gneg");
plot.add_band("chr1", "p36.32", 2_300_000, 5_300_000, "gpos25");

// Add links between regions
plot.add_link("link1", "chr1", 1_000_000, 5_000_000, "chr2", 80_000_000, 90_000_000);

// Add a histogram track
plot.add_plot(PlotType::Histogram)
    .r0(0.5)
    .r1(0.8)
    .fill_color("blue")
    .add_point("chr1", 0, 10_000_000, 0.75)
    .add_point("chr1", 10_000_000, 20_000_000, -0.3);

// Add highlights
plot.add_highlight("chr1", 50_000_000, 80_000_000)
    .color("red")
    .r0(0.85)
    .r1(0.90);

// Add tick marks
plot.add_ticks(10_000_000.0, 8.0, true);

// Render
let svg: String = plot.render_svg()?;
let png_bytes: Vec<u8> = plot.render_png()?;
```

### Library-only (without the command line program)

```toml
[dependencies]
circos-rs = { version = "0.2", default-features = false }
```

## Benchmarks

CPU time (user + system) and peak memory for drawing SVG and PNG of four tutorials, compared with
Circos 0.69-10 in Perl. Medians of 5 runs (Rust, release build) and 3 runs (Perl) on a Xeon Gold 6138 that
was also busy with other work, 2026-12-29.

| Tutorial | Perl | Rust | Speedup | Perl memory | Rust memory |
|----------|-----:|-----:|--------:|------------:|------------:|
| 2/2 | 8.6 s | 1.05 s | 8.2x | 130 MB | 57 MB |
| 5/5 (links) | 21.9 s | 4.2 s | 5.2x | 147 MB | 69 MB |
| 6/6 (text) | 9.4 s | 0.84 s | 11x | 146 MB | 59 MB |
| 8/6 | 14.6 s | 1.6 s | 9.0x | 138 MB | 61 MB |

Both programs use a single thread.

## Supported Configuration

The configuration format is compatible with the original Perl Circos. Key blocks supported:

- `<image>` - Output dimensions, background color, angle offset
- `<ideogram>` - Chromosome appearance (thickness, colors, labels, bands)
- `<ticks>` - Scale marks and labels with multiple tick definitions
- `<links>` - Bezier curve connections with `<rules>` for conditional styling
- `<plots>` - Data tracks (histogram, heatmap, scatter, line, text, tile, connector)
- `<highlights>` - Background highlight regions
- `<colors>` / `<fonts>` - Style definitions

## Data File Formats

### Karyotype
```
chr - hs1 1 0 247249719 green
band hs1 p36.33 p36.33 0 2300000 gneg
```

### Links
```
linkid chr1 start1 end1
linkid chr2 start2 end2
```

### Plots (histogram, scatter, etc.)
```
chr start end value [options]
```

### Highlights
```
chr start end [options]
```

### Text
```
chr start end label [options]
```

Options are comma-separated key=value pairs: `color=red,thickness=2`

## Rule Expressions

Expressions use the syntax of current Circos versions:
```
condition = var(interchr) && var(chr1) eq "hs2" && var(size1) > 40Mb
```

They are evaluated by a built-in interpreter for a subset of Perl that has no access to files or
other programs.

Unit suffixes: `kb`, `Mb`, `Gb`

## Cite

If you use circos-rs in published work, please cite the original Circos paper:

> Krzywinski, M., Schein, J., Birol, I., Connors, J., Gascoyne, R., Horsman, D., Jones, S.J., and Marra, M.A. (2009). Circos: an information aesthetic for comparative genomics. *Genome Research* 19(9), 1639–1645. https://doi.org/10.1101/gr.092759.109

If you use our translation, we recommend that you also cite the precise version you use. If you link to [crates.io](http://crates.io), you can cite the version number;
but if you link to our Git repository, for reproducibility, it is better that you provide the URL to the repository and the git hash (Github lists it high up on the page as 7 letters, under the Code button, e.g. '21751cd')

In addition, we appreciate if you cite the paper below describing the translation approach. If for some reason you struggle with journal citation limits, please prioritizing citing the original software over our translation paper.

> Johan Henriksson. Static analysis-guided agentic AI translation enables Rust as a full stack bioinformatics language. arXiv:2608.13029, 2026. https://doi.org/10.48550/arXiv.2608.13029

## License

GPL version 2 or later, like the original. The files in `assets/` are from the Circos distribution.
