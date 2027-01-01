# Deviations from upstream Circos

- Format: 1
- Upstream: Circos 0.69-10 (4 September 2025), commit unknown
- Audited: 2026-12-29, unknown rounds
- Not covered: unknown

`circos-rs` follows Circos 0.69-10 (4 September 2025). For the 94 tutorials of the 0.67 collection
that upstream can draw, the SVG is the same as upstream's apart from the points below and in
[UPSTREAM_BUGS.md](UPSTREAM_BUGS.md).

## Determinism

### CIRCOS-D001: Hashes are sorted by key
- Reason: determinism
- Output: order
- Upstream: iterates over hashes in random order
- Here: sorted by key

This affects the
order of attributes and pattern definitions, and of ideograms or plots that are otherwise equal.

### CIRCOS-D002: `rand()` gives the same sequence in every run
- Reason: determinism
- Output: content
- Upstream: differs from run to run
- Here: the sequence of Perl's `rand` after `srand(0)`, so an image is always the same

`sort { rand() <=> rand() }` depends on the sort algorithm and
gives another order than Perl with the same seed (tutorial 8/22).

## PNG

### CIRCOS-D003: The bitmap is rendered from the SVG document
- Reason: portability
- Output: formatting
- Upstream: draws it separately with GD
- Here: rendered with `resvg`

Anti-aliasing and the density of fill patterns differ, and text is about 2.5 % smaller.

As with GD, lines on the bitmap are at least one pixel wide, and filled shapes without outline are
about half a pixel larger on each side than in the SVG. As on the bitmap of upstream, `_` and `^` in labels are drawn as they are; only the SVG has
sub- and superscripts. Positions of text use the same font metrics as GD (FreeType bounds with its rounding).

### CIRCOS-D004: Some parameters for lines and smoothing have no effect on the bitmap
- Reason: unsupported
- Output: formatting
- Upstream: `anti_aliasing`, `round_brush_use` and `round_brush_min_thickness` change lines and text
- Here: lines of any width are drawn exactly, and text is always smooth

Thick curved links end at their radius, without
the round ends of the brush.

### CIRCOS-D005: The size of images is limited
- Reason: safety
- Output: none
- Upstream: no such limit
- Here: 65,536 pixels a side and 2^28 pixels

An element that reaches more than
10^8 pixels from the origin is an error, also if most of it is outside of the image.

### CIRCOS-D006: Parameters for the SVG also apply to the bitmap
- Reason: feature
- Output: formatting
- Upstream: only in the SVG
- Here: `svg_font_scale` and parameters that start with `svg` apply to both

Ideograms, bands and
track backgrounds with `stroke_thickness` but no `stroke_color` have the black outline that upstream
only has in the SVG.

### CIRCOS-D007: `rotation` of text has no effect
- Reason: unsupported
- Output: content
- Upstream: affects the bitmap only
- Here: no effect

## Colors

### CIRCOS-D008: Some colors with a capital letter are accepted without a warning
- Reason: feature
- Output: none
- Upstream: a warning about lowercase names, at which it stops if `paranoid` is set
- Here: accepted

These are colors that come from a rule or are transparent, such as `hsX` or `chrY_a4`.

### CIRCOS-D009: A `hex(...)` in `<colors>` that does not have six digits is an error
- Reason: safety
- Output: none
- Upstream: black
- Here: an error

## Expressions

### CIRCOS-D010: Perl code is run by a built-in interpreter
- Reason: safety
- Output: none
- Upstream: runs code in rules and in `eval(...)` with Perl
- Here: a built-in interpreter without access to files, processes, modules or the variables of Circos such as `$CONF`

It knows the operators,
regular expressions, nested arrays and hashes, `my` variables, `if` and `for`/`foreach` over lists
(as blocks or modifiers), `sprintf`, `sort`, `map`, `grep`, `splice`, `tr` and the functions of
Circos.

- Not supported: `while`, `for (;;)`, `last`, `next`, `return`, `do {}`, `sub`, nested `eval`,
  `delete`, `each`, `chomp`, `chop`, `pos`, `substr` with 4 arguments, references to scalars,
  assignment to array slices or to `? :`, the range operator as flip-flop, `%h{..}`, names with `Package::`, and in patterns `(?|..)`, `(?1)`,
  `(?R)`, `\X` and `$+{name}`. These are errors, and so are ``$` ``, `$'`, `$+` and `$-[0]` in double
  quotes.
- `\w`, `\d` and `\s` match Unicode characters.
- Integers are exact up to 2^53, results of bit operators up to 64 bits. Whole numbers from 1e15 to
  9.2e18 are written in full, where Perl often writes `1e+15`.
- An expression is limited to 1 MiB of code, 1,000 variables and a fixed amount of work. A pattern
  that needs more than 50,000 backtracking steps is an error.
- Changes to `$_` or the variable of a loop reach the original elements at the end of each iteration.
  They do not if the list of `for` is the result of `sort` or `map`, or if that of `map` or `grep` is
  not a single array.

## Configuration files

### CIRCOS-D011: Configuration through a process is not supported
- Reason: safety
- Output: none
- Upstream: `<<include "command |">>` runs the command
- Here: an error

### CIRCOS-D012: Text files that are not UTF-8 are read as Latin-1
- Reason: portability
- Output: formatting
- Upstream: unknown
- Here: read as Latin-1

### CIRCOS-D013: Included files, nesting and the size of interpolated text are limited
- Reason: safety
- Output: none
- Upstream: no limit
- Here: limited, so that a file which includes itself is an error

### CIRCOS-D014: A plain value where a block is needed is an error
- Reason: safety
- Output: none
- Upstream: unknown
- Here: an error for `image`, `ideogram`, `colors` and `fonts`

### CIRCOS-D015: Font collections can be used, Type 1 fonts cannot
- Reason: unsupported
- Output: content
- Upstream: unknown
- Here: the first font of a collection (`.ttc`) is taken; Type 1 fonts are an error if they are used

### CIRCOS-D016: The files that come with Circos are built in
- Reason: feature
- Output: none
- Upstream: reads them from disk
- Here: the files in `etc/`, the fonts used by them, the karyotypes and the tiles are built in

A file on
disk with the same name is preferred, except by `api::CircosPlot`.

## Errors and limits

### CIRCOS-D017: Every fatal error is returned as `Error`
- Reason: api
- Output: none
- Upstream: exits
- Here: the library neither exits nor panics

### CIRCOS-D018: Input that ends in a Perl error, or does not end, is an error
- Reason: safety
- Output: none
- Upstream: ends in a Perl error, or does not end
- Here: an error

| Input | Limit |
|---|---|
| tick positions in an image | 1,000,000 |
| tick spacing | positive |
| size of the SVG document | 1 GB |
| image map | 1 GB, 2·10^8 sampled positions |
| placement of the labels of a text track | 4·10^10 steps |
| label on the bitmap | 30,000 characters |
| nesting of an expression | 60 levels; 200 operators in a row, except for `&&`, `\|\|`, `//`, `.` and `?:` |
| variables in an expression that come from the values of other variables | 1,000 |
| `auto_alpha_steps` | 1,000 |
| `smooth_steps`, sum over all zooms | 10,000 |
| `relative_scale_iterations` | 1,000 |
| layers of tiles or text, steps of a connector | 1,000,000 |
| sides of a glyph | 10,000 |
| points of an area in the image map | 100,000 |
| background image | 64 MB and, for PNG output, 2^26 pixels; PNG, JPEG or GIF |
| data from a pipe or device | 1 GB |
| coordinates and line widths | finite; upstream writes `inf` or `nan` |

### CIRCOS-D019: Invalid positions and sizes are 0 with a warning
- Reason: safety
- Output: none
- Upstream: uses 0 for some parameters and stops for others, such as the `radius` of links
- Here: 0 with a warning

For example `1r--5p`.

### CIRCOS-D020: `beziersamples` is limited to 2 to 100,000
- Reason: safety
- Output: none
- Upstream: unknown
- Here: set to the nearest limit

### CIRCOS-D021: An unknown value of `sort` in a plot is an error
- Reason: safety
- Output: none
- Upstream: unknown
- Here: an error

### CIRCOS-D022: SVG attributes with an invalid name, or given twice, are left out
- Reason: safety
- Output: none
- Upstream: writes them
- Here: left out

## Command line

### CIRCOS-D023: `-man` prints the same as `-help`
- Reason: unsupported
- Output: none
- Upstream: prints the manual
- Here: prints the help

### CIRCOS-D024: Less debug output
- Reason: unsupported
- Output: none
- Upstream: has more of it
- Here: the debug groups `link`, `brush`, `png` and `cache` print nothing, some others print less than upstream, and `debug_output_tidy` has no effect

### CIRCOS-D025: Timers are not reported
- Reason: unsupported
- Output: none
- Upstream: `-debug_group timer` reports them
- Here: not reported

### CIRCOS-D026: No color cache files are written
- Reason: performance
- Output: none
- Upstream: writes them
- Here: not written; the `color_cache_*` parameters have no effect

### CIRCOS-D027: `inittracks` and `gettack` are not provided
- Reason: unsupported
- Output: none
- Upstream: has them
- Here: not provided

## Same as upstream

These are questionable, but changing them would alter existing images. Those that are bugs are at the end of
[UPSTREAM_BUGS.md](UPSTREAM_BUGS.md).

- `skip_first_label` and similar ignore lists of positions.
- A rejected range such as `-hs2:10-20` in `chromosomes` hides the whole chromosome. Use
  `chromosomes_breaks` to hide a part.
- `chromosomes_order` with several groups separated by `|` can be rejected although an arrangement
  exists, because groups without `^` or `$` keep their default position.
- `on(hs1)` also matches `hs10`. Use `on(^hs1$)`.
- Unquoted `12-45` in an expression is a subtraction.
