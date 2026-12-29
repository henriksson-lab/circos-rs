# Differences from Circos 0.69-10

`circos-rs` follows Circos 0.69-10 (4 September 2025). For the 94 tutorials of the 0.67 collection
that upstream can draw, the SVG is the same as upstream's apart from the points below and in
[UPSTREAM_BUGS.md](UPSTREAM_BUGS.md), which lists bugs that are not reproduced.

## Determinism

- Upstream iterates over hashes in random order. Here the order is sorted by key. This affects the
  order of attributes and pattern definitions, and of ideograms or plots that are otherwise equal.
- `rand()` gives the sequence of Perl's `rand` after `srand(0)`, so an image is always the same.
  Upstream differs from run to run. `sort { rand() <=> rand() }` depends on the sort algorithm and
  gives another order than Perl with the same seed (tutorial 8/22).

## PNG

- The bitmap is rendered from the SVG document with `resvg`; upstream draws it separately with GD.
  Anti-aliasing and the density of fill patterns differ, and text is about 2.5 % smaller.
- With `anti_aliasing = no` text is still smooth. `round_brush_use` and `round_brush_min_thickness` have
  no effect, as lines of any width are drawn exactly. Thick curved links end at their radius, without
  the round ends of the brush.
- As with GD, lines on the bitmap are at least one pixel wide, and filled shapes without outline are
  about half a pixel larger on each side than in the SVG.
- The size is limited to 65,536 pixels a side and 2^28 pixels. An element that reaches more than
  10^8 pixels from the origin is an error, also if most of it is outside of the image.
- As on the bitmap of upstream, `_` and `^` in labels are drawn as they are; only the SVG has
  sub- and superscripts.
- `svg_font_scale` and parameters that start with `svg` also apply to the bitmap. Ideograms, bands and
  track backgrounds with `stroke_thickness` but no `stroke_color` have the black outline that upstream
  only has in the SVG.
- Positions of text use the same font metrics as GD (FreeType bounds with its rounding).

## Colors

- Colors with a capital letter that come from a rule or are transparent, such as `hsX` or `chrY_a4`, are
  accepted without the warning about lowercase names, at which upstream stops if `paranoid` is set.
- A `hex(...)` in `<colors>` that does not have six digits is an error instead of black.

## Expressions

Perl code in rules and in `eval(...)` is run by a built-in interpreter. It knows the operators,
regular expressions, nested arrays and hashes, `my` variables, `if` and `for`/`foreach` over lists
(as blocks or modifiers), `sprintf`, `sort`, `map`, `grep`, `splice`, `tr` and the functions of
Circos. It has no access to files, processes, modules or the variables of Circos such as `$CONF`.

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

- `<<include "command |">>` and configuration through a process are not supported.
- Text files that are not UTF-8 are read as Latin-1.
- Included files, nesting and the size of interpolated text are limited, so that a file which
  includes itself is an error.
- A plain value where a block is needed (`image`, `ideogram`, `colors`, `fonts`) is an error.
- Font collections (`.ttc`) can be used; the first font is taken. Type 1 fonts are an error if they are
  used.
- The files in `etc/`, the fonts used by them, the karyotypes and the tiles are built in. A file on
  disk with the same name is preferred, except by `api::CircosPlot`.

## Errors and limits

Every fatal error is returned as `Error`; the library neither exits nor panics. Input for which
upstream ends in a Perl error, or does not end, is also an error:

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

A position or size that is not a valid expression, such as `1r--5p`, is 0 with a warning. Upstream uses
0 for some parameters and stops for others, such as the `radius` of links.
`beziersamples` outside of 2 to 100,000 is set to the nearest limit. An unknown value of `sort` in a plot is an error. SVG attributes with an invalid name, or given
twice, are left out.

## Command line

- `-man` prints the same as `-help`.
- The debug groups `link`, `brush`, `png` and `cache` print nothing, some others print less than
  upstream, and `debug_output_tidy` has no effect.
- Timers (`-debug_group timer`) are not reported. No color cache files are written; the
  `color_cache_*` parameters have no effect.
- `inittracks` and `gettack` are not provided.

## Behavior kept although questionable

These do not affect correctness of an image without being visible in the configuration, and changing
them would alter existing images:

- `color_mapping_boundaries` has no effect, and `pattern` of a tile is not drawn.
- `scale_log_base` works opposite to its description in the tutorials: the color index is
  `n = N * f**scale_log_base`, not `N * f**(1/scale_log_base)`, so values above 1 give fewer colors to
  values close to `min`.
- `skip_first_label` and similar ignore lists of positions.
- `record_limit` counts lines, not links, for two-line links. A link whose second line is at the
  limit is dropped.
- A rejected range such as `-hs2:10-20` in `chromosomes` hides the whole chromosome. Use
  `chromosomes_breaks` to hide a part.
- `chromosomes_order` with several groups separated by `|` can be rejected although an arrangement
  exists, because groups without `^` or `$` keep their default position.
- `on(hs1)` also matches `hs10`. Use `on(^hs1$)`.
- Unquoted `12-45` in an expression is a subtraction.
- `rotation` of text affects the bitmap only in upstream; here it has no effect.
