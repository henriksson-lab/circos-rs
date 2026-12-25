# circos-rs

A pure Rust implementation of [Circos](http://circos.ca/), the circular data visualization tool originally written in Perl. Produces publication-quality circular plots of genomic data and annotations.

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

## Features

- **Config-compatible**: Reads the same Config::General format configuration files as the original Perl Circos
- **Karyotype support**: Parses standard karyotype files with chromosome and cytogenetic band definitions
- **SVG output**: High-quality scalable vector graphics output
- **PNG output**: Rasterized output via resvg/tiny-skia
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

```bash
# Generate SVG (default)
circos-rs --conf circos.conf --outputdir /tmp --outputfile myplot

# Generate SVG + PNG
circos-rs --conf circos.conf --outputdir /tmp --outputfile myplot --png

# With chromosome filtering
circos-rs --conf circos.conf --chromosomes "hs1;hs2;hs3"
```

### As a Library (from config file)

```rust
use std::path::Path;

let svg = circos_rs::run(
    Path::new("circos/tutorials/2/2/circos.conf"),
).unwrap();
std::fs::write("output.svg", svg).unwrap();
```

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
let svg: String = plot.render_svg();
let png_bytes: Vec<u8> = plot.render_png().unwrap();
```

### Library-only (no CLI dependency)

```toml
[dependencies]
circos-rs = { version = "0.1", default-features = false }
```

## Benchmarks

Speed comparison against the original Perl Circos baseline (PNG output, release build, median of 5 runs, rerun 2026-07-14):

Original benchmark baseline: vendored original Circos v0.52, as reported by `circos/README`, run with `/usr/bin/perl` and the local `GD::Polyline` module path.

| Tutorial | Perl | Rust 1T | Rust MT | ST speedup | MT speedup |
|----------|-----:|--------:|--------:|-----------:|-----------:|
| 2/2 (24 chr, bands, ticks) | 1.09s | 0.29s | 0.29s | 3.8x | 3.8x |
| 5/5 (3 chr, 1989 links) | 12.32s | 1.35s | 0.95s | 9.1x | 13.0x |
| 6/6 (1 chr, text labels) | 0.71s | 0.10s | 0.09s | 7.1x | 7.9x |

RSS comparison for the same cases (`/usr/bin/time -v`, maximum resident set size). The RSS ratio is Perl RSS divided by Rust RSS, so larger values mean Rust used less memory.

| Tutorial | Perl RSS | Rust 1T RSS | Rust MT RSS | 1T RSS ratio | MT RSS ratio |
|----------|---------:|------------:|------------:|-------------:|-------------:|
| 2/2 (24 chr, bands, ticks) | 100,480 KB | 81,152 KB | 81,468 KB | 1.24x | 1.23x |
| 5/5 (3 chr, 1989 links) | 148,128 KB | 115,016 KB | 118,212 KB | 1.29x | 1.25x |
| 6/6 (1 chr, text labels) | 60,800 KB | 78,400 KB | 78,720 KB | 0.78x | 0.77x |

Multithreading (via rayon) parallelizes link SVG generation. The benefit is largest for link-heavy plots. PNG rasterization (resvg/tiny-skia) is single-threaded and dominates for simpler plots.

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

Rules support variable substitution and evaluation:
```
condition = _INTERCHR_ && _CHR1_ eq "hs2" && _SIZE1_ > 40Mb
```

Supported variables: `_CHR_`, `_START_`, `_END_`, `_SIZE_`, `_INTERCHR_`, `_INTRACHR_` (with numeric suffixes for multi-point data).

Supported functions: `max()`, `min()`, `abs()`

Unit suffixes: `kb`, `Mb`, `Gb`


## Cite

If you use circos-rs in published work, please cite the original Circos paper:

> Krzywinski, M., Schein, J., Birol, I., Connors, J., Gascoyne, R., Horsman, D., Jones, S.J., and Marra, M.A. (2009). Circos: an information aesthetic for comparative genomics. *Genome Research* 19(9), 1639–1645. https://doi.org/10.1101/gr.092759.109

If you use our translation, we recommend that you also cite the precise version you use. If you link to [crates.io](http://crates.io), you can cite the version number;
but if you link to our Git repository, for reproducibility, it is better that you provide the URL to the repository and the git hash (Github lists it high up on the page as 7 letters, under the Code button, e.g. '21751cd')

In addition, we appreciate if you cite the paper below describing the translation approach. If for some reason you struggle with journal citation limits, please prioritizing citing the original software over our translation paper.

> Johan Henriksson. Static analysis-guided agentic AI translation enables Rust as a full stack bioinformatics language. arXiv:2608.13029, 2026. https://doi.org/10.48550/arXiv.2608.13029
