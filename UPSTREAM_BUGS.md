# Bugs of Circos 0.69-10 that are not reproduced

Upstream here is the Perl program. Where it gives a wrong result, or fails, for a configuration
that is meant to work, `circos-rs` does what the documentation or the surrounding code says. Images
that rely on one of these bugs look different.

Choices that are not corrections of bugs are in [DEVIATIONS.md](DEVIATIONS.md).

## Colors

- **Transparency was inverted in SVG.** `red_a1` is 1/6 transparent, but slices, lines and curved
  links were written with `opacity` 1/6. Ribbons were right for `red_a1` and wrong for
  `255,0,0,0.8`. The bitmap was right, except that thick transparent lines were almost opaque.
- The transparency of a color defined as `name = r,g,b,a` was ignored in SVG.
- With a background image that has a palette, new colors could not be allocated and shapes got the
  wrong color (e.g. `rgb(256,82,82)`).
- Color components above 255 could be written, e.g. for `hsv` with hue 360.
- An alias of a color list, or of a transparent color, could not be used.
- A color list as the color of a line or of the outline of a histogram gave a meaningless color that
  changed between runs. The first color of the list is now used.
- A color given as numbers, such as `255,0,0` or `hex(ff0000,0.5)`, was taken for a list by circles, tiles,
  heatmaps and stacked histograms. They were black, or the program stopped with a division by zero.
- `_aN` was removed from the middle of color names.
- `color_mapping = 1` and `pattern_mapping = 1` gave wrong indices if `min` is not 0. A plot range of zero divided by zero.

## Fill patterns

- Ribbon patterns were drawn on the bitmap but missing in the SVG.
- Patterns were black in the SVG and had the color of the element on the bitmap. They now have the
  color of the element. The SVG also had the solid fill below the pattern; the bitmap did not.
- Patterns were see-through in the SVG and had a background on the bitmap, which they now always have.
  It has the color of the image background, or white if that is transparent or an image. (On the
  bitmap colors other than white gave a solid or an inverted pattern.)
- A map of colors, such as `color = black:red,white:yellow` for a ribbon with `pattern`, had no effect in
  the SVG.
- `dot` and `dot-sparse` had no SVG definition. They are now drawn. Patterns of the user that only have
  a tile are drawn as a solid fill.
- Slices of zero width, e.g. ideograms with `thickness = 0p`, were filled in the SVG, so that the
  color covered the area between the ends of the arc.
- `checker-sparse` was defined with the identifier of `checker`.

## Layout

- `chromosomes_order`: orders that need the last free position for a group, e.g. `^,d,c,|,b,a`,
  stopped the program. A chromosome name did not stand for an ideogram with a tag, as in
  `chromosomes = a:0-60;b[x];c[y]` with order `c,b,a`. `chromosomes_order_file` failed.
- If several neighboring chromosomes are both broken and reversed, they changed places.
- Several regions of a chromosome with tags, as in `chromosomes = a:0-60,80-);b;c[x]:0-10;c[y]:30-45`, were
  drawn out of order and with gaps missing if there was no `chromosomes_order`.
- The same happened if `chromosomes_breaks` has a chromosome that is not in `chromosomes`, with
  `chromosomes_display_default = no`.
- `chromosomes_reverse = -tag` and the singular `chromosome_reverse` had no effect.
- With `relative_scale_spacing = mode`, scales were compared as text, so `0.5` and `0.50` were
  different.
- Angles below -360 degrees, e.g. with `angle_offset = -500`, were truncated to whole degrees.
- Counterclockwise images had wrong axis breaks. Axis break style 1 stopped the program if the
  ideograms have different radii.
- `parse_spacing` ignored `min`; `make_divisions` overwrote the spacing of its block.

## Links

- `within()` used the size of the first end for the second end, so rules matched the wrong links
  (tutorial 5/5). In rules of plots it stopped the program.
- `perturb_bezier_radius_purity` was ignored for ribbons.
- Curves with `bezier_radius_purity = 1` could stop the program with a division by zero.
- Links to a chromosome that is not in the karyotype stopped the program in some formats and were
  skipped in others.
- Files that mix one-line and two-line links, or have lines with 3 fields, gave links joined from
  unrelated lines.

## Plots

- Lines whose fill color changes were filled wrongly on reversed ideograms.
- Highlight plots with the parameter `ideogram` stopped the program.
- Axis lines with a relative `spacing` were omitted if `y0` and `y1` are relative too, and
  `position = min,max` drew an additional line at 0.
- `fill_color` of a scatter track was ignored for circles, which had the `color` of the track. (Images
  made by earlier versions, such as those of the tutorials 6/12 and 10/4, have the fill color.) A
  `fill_color` for all tracks in `<plots>` does not replace the `color` of a track with circles.
- Scatter glyphs other than circles got a meaningless color if `color` is a list. They are now
  colored by value, like circles.
- Heatmaps used `min_size` of the wrong ideogram if ideograms are reordered.

## Ticks

- Ticks given by `rposition`, or by `position` with the value 0, were not drawn (tutorial 4/8). Neither was
  `rposition = 1`, which is now the last base.
- `rspacing` without `rdivisor = ideogram` on a cropped ideogram: the spacing was relative to the
  ideogram, but the labels to the chromosome.
- Of several tick blocks with the same spacing (or position) and radius, all had the size and thickness
  of the first.
- `min_label_distance_to_edge` stopped the program if the ticks have several radii.
- `thickness` in units of `r`, `thousands_sep = no` and `mod` without `format` did not work.
- Filters such as `hs1:0` applied to the whole chromosome.

## Data and units

- Conversion of units in the reverse direction divided by zero.
- `1+5kb` was read as `1+5` followed by a unit.
- `bin_values_num` did not work together with `sort_bin_values`.

## Expressions

- Values were pasted into Perl code, so text with quotes, parentheses, operators or a leading zero
  changed the meaning of the expression, and `1-var(x)` failed for negative `x`. A variable now
  stands for exactly its value. (Within a longer string in double quotes text still appears with
  quotes, as upstream: `"x var(chr)"` gives `x 'hs1'`.)
- `var(x).'text'` failed for numbers, and `var(a).var(b)` made a decimal number of the two.
- `between(hs1, hs2)`, `fromto` and `tofrom` never matched with a space after the comma. Such rules
  now apply.
- Parameters of a rule were computed and assigned one by one in random order, so that `end` could
  depend on the new value of `start`. All are now computed first.
- Units were applied within text: the gene names `A2BP1` and `L3MBTL4` became `A21` and
  `L3000000TL4` in rules, which also moved other labels.
- Parameters that refer to each other did not terminate. They are errors now.

## Configuration

- `post_increment_counter = 0` was ignored (`plot:0` worked).
- `-param a=b=c` and `-cdump` lost the text after the second `=`.
- Quoted include names, `<x />` and a continuation on the last line of a file were not read.

## Image maps

- The radius of circles was their diameter. `image_map_yshift` was ignored; the x shift was used.
- Two tick blocks with `url` and the same spacing and radius: the first area of the second block
  covered the whole ideogram.
- Areas of glyphs, text and ribbons were left out if no PNG was made.
- Apostrophes in links ended the attribute.
- Map files were named `map.html.html`. Text was used as format, so `%` in links failed.
- `image_map_missing_parameter = removeparam` stopped the program for some links.

## Text

- With `debug_validate = no` the label `0` was measured as `M`.
- Labels such as `-` or `.` stopped the program at small sizes, because their height is 0.
- `<` in labels gave an invalid SVG file.
- HTML entities such as `&beta;` were drawn as characters on the bitmap, and measured as such, but written
  literally in the SVG.

## Command line and output

- `-nopng` and `-nosvg` were ignored if the name of the output file has an extension.
- The background image was missing in the SVG. The document claimed the configured size, while the
  bitmap had the size of the image.
- The color `transparent` was `rgb(0,0,1)`, almost black, for all elements in the SVG. On the bitmap it
  made a hole in what was drawn before. Elements with this color are now not visible.
- `background = transparent` was `rgb(0,0,1)`, almost black, in the SVG.
