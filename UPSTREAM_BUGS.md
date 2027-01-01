# Bugs found in upstream Circos

- Format: 1
- Upstream: Circos 0.69-10 (4 September 2025), commit unknown
- Audited: 2026-12-29, unknown rounds
- Not covered: unknown

Upstream here is the Perl program. Where it gives a wrong result, or fails, for a configuration
that is meant to work, `circos-rs` does what the documentation or the surrounding code says. Images
that rely on one of these bugs look different. The bugs are not reproduced unless `Port` says so.

Choices that are not corrections of bugs are in [DEVIATIONS.md](DEVIATIONS.md). Evidence is `read` unless the text mentions
a tutorial whose image showed the bug.

## Colors

### CIRCOS-B001: Transparency is inverted in SVG
- Type: logic
- Effect: wrong-result
- Trigger: option
- Input: option
- Severity: medium
- Security: no
- Evidence: read
- Location: lib/Circos/Colors.pm:303-321, rgb_color_opacity; lib/Circos/SVG.pm:472-486; lib/Circos.pm:1382-1410,6531-6555
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

`red_a1` is 1/6 transparent, but slices, lines and curved
links were written with `opacity` 1/6. Ribbons were right for `red_a1` and wrong for
`255,0,0,0.8`. The bitmap was right, except that thick transparent lines were almost opaque.

### CIRCOS-B002: The transparency of a color defined as `name = r,g,b,a` is ignored in SVG
- Type: logic
- Effect: wrong-result
- Trigger: option
- Input: option
- Severity: medium
- Security: no
- Evidence: read
- Location: lib/Circos/Colors.pm:303-321, rgb_color_opacity
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

Only the name of the color is parsed.

### CIRCOS-B003: New colors cannot be allocated with a background image that has a palette
- Type: logic
- Effect: wrong-result
- Trigger: option
- Input: option
- Severity: medium
- Security: no
- Evidence: read
- Location: lib/Circos/Colors.pm:331-351, allocate_color
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

Shapes got the
wrong color (e.g. `rgb(256,82,82)`).

### CIRCOS-B004: Color components above 255 can be written
- Type: logic
- Effect: wrong-result
- Trigger: option
- Input: option
- Severity: medium
- Security: no
- Evidence: read
- Location: unknown
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

For example for `hsv` with hue 360.

### CIRCOS-B005: An alias of a color list, or of a transparent color, cannot be used
- Type: logic
- Effect: rejects-valid
- Trigger: option
- Input: option
- Severity: medium
- Security: no
- Evidence: read
- Location: lib/Circos/Colors.pm:140-163, allocate_colors
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

### CIRCOS-B006: A color list as the color of a line gives a meaningless color
- Type: logic
- Effect: wrong-result
- Trigger: option
- Input: option
- Severity: medium
- Security: no
- Evidence: read
- Location: lib/Circos/Colors.pm:281-284,470-478, fetch_color
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

The same goes for the outline of a histogram. The color
changed between runs. The first color of the list is now used.

### CIRCOS-B007: A color given as numbers is taken for a list
- Type: logic
- Effect: wrong-result
- Trigger: option
- Input: option
- Severity: medium
- Security: no
- Evidence: read
- Location: lib/Circos/Colors.pm:527-540, color_to_list
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

This concerns colors such as `255,0,0` or `hex(ff0000,0.5)` for circles, tiles,
heatmaps and stacked histograms. They were black, or the program stopped with a division by zero.

### CIRCOS-B008: `_aN` is removed from the middle of color names
- Type: logic
- Effect: wrong-result
- Trigger: option
- Input: option
- Severity: medium
- Security: no
- Evidence: read
- Location: lib/Circos/Colors.pm:418, rgb_color
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

### CIRCOS-B009: `color_mapping = 1` and `pattern_mapping = 1` give wrong indices if `min` is not 0
- Type: logic
- Effect: wrong-result
- Trigger: option
- Input: option
- Severity: medium
- Security: no
- Evidence: read
- Location: lib/Circos/Heatmap.pm:276-277, encode_mapping_region
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

### CIRCOS-B010: A plot range of zero divides by zero
- Type: numeric (CWE-369)
- Effect: crash
- Trigger: option
- Input: option
- Severity: medium
- Security: no
- Evidence: read
- Location: lib/Circos/Heatmap.pm:225,267-289, rescale_mapping and encode_mapping_region
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

This happens when colors or patterns are mapped to values.

## Fill patterns

### CIRCOS-B011: Ribbon patterns are missing in the SVG
- Type: logic
- Effect: wrong-result
- Trigger: option
- Input: option
- Severity: medium
- Security: no
- Evidence: read
- Location: lib/Circos.pm:6396-6565, ribbon
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

They were drawn on the bitmap.

### CIRCOS-B012: Patterns are black in the SVG
- Type: logic
- Effect: wrong-result
- Trigger: option
- Input: option
- Severity: medium
- Security: no
- Evidence: read
- Location: lib/Circos/SVG.pm:366-386,405-426, draw_slice
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

They had the color of the element on the bitmap. They now have the
color of the element. The SVG also had the solid fill below the pattern; the bitmap did not.

### CIRCOS-B013: Patterns are see-through in the SVG and have a background on the bitmap
- Type: logic
- Effect: wrong-result
- Trigger: option
- Input: option
- Severity: medium
- Security: no
- Evidence: read
- Location: lib/Circos/SVG.pm:366-386,405-426, draw_slice; lib/Circos.pm:6673-6710, fetch_colored_fill_pattern
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

They now always have a background.
It has the color of the image background, or white if that is transparent or an image. (On the
bitmap colors other than white gave a solid or an inverted pattern.)

### CIRCOS-B014: A map of colors for a pattern has no effect in the SVG
- Type: logic
- Effect: wrong-result
- Trigger: option
- Input: option
- Severity: medium
- Security: no
- Evidence: read
- Location: lib/Circos.pm:6539-6550, ribbon
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

For example `color = black:red,white:yellow` for a ribbon with `pattern`.

### CIRCOS-B015: `dot` and `dot-sparse` have no SVG definition
- Type: logic
- Effect: wrong-result
- Trigger: option
- Input: option
- Severity: medium
- Security: no
- Evidence: read
- Location: etc/patterns.svg.conf; etc/patterns.conf:13-14
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

They are now drawn. Patterns of the user that only have
a tile are drawn as a solid fill.

### CIRCOS-B016: Slices of zero width are filled in the SVG
- Type: logic
- Effect: wrong-result
- Trigger: option
- Input: option
- Severity: medium
- Security: no
- Evidence: read
- Location: lib/Circos/SVG.pm:307-328, draw_slice
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

For example ideograms with `thickness = 0p`. The
color covered the area between the ends of the arc.

### CIRCOS-B017: `checker-sparse` is defined with the identifier of `checker`
- Type: logic
- Effect: wrong-result
- Trigger: option
- Input: option
- Severity: medium
- Security: no
- Evidence: read
- Location: etc/patterns.svg.conf:12
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

## Layout

### CIRCOS-B018: Orders that need the last free position for a group stop the program
- Type: logic
- Effect: rejects-valid
- Trigger: option
- Input: option
- Severity: medium
- Security: no
- Evidence: read
- Location: lib/Circos.pm:4110-4230, recompute_chrorder_groups and reform_chrorder_groups
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

This is about `chromosomes_order`, e.g. `^,d,c,|,b,a`.

### CIRCOS-B019: A chromosome name in `chromosomes_order` does not stand for an ideogram with a tag
- Type: logic
- Effect: rejects-valid
- Trigger: option
- Input: option
- Severity: medium
- Security: no
- Evidence: read
- Location: lib/Circos.pm:5747-5762, read_chromosomes_order
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

For example
`chromosomes = a:0-60;b[x];c[y]` with order `c,b,a`.

### CIRCOS-B020: `chromosomes_order_file` fails
- Type: logic
- Effect: rejects-valid
- Trigger: option
- Input: option
- Severity: medium
- Security: no
- Evidence: read
- Location: lib/Circos.pm:5730-5739, read_chromosomes_order
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

### CIRCOS-B021: Neighboring chromosomes that are both broken and reversed change places
- Type: logic
- Effect: wrong-result
- Trigger: option
- Input: option
- Severity: medium
- Security: no
- Evidence: read
- Location: lib/Circos.pm:4045-4100, set_display_index
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

This needs several such chromosomes.

### CIRCOS-B022: Regions of a chromosome with tags are drawn out of order if there is no `chromosomes_order`
- Type: logic
- Effect: wrong-result
- Trigger: option
- Input: option
- Severity: medium
- Security: no
- Evidence: read
- Location: lib/Circos/Ideogram.pm:142-316
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

For example `chromosomes = a:0-60,80-);b;c[x]:0-10;c[y]:30-45`. Gaps were missing too.

### CIRCOS-B023: Regions are drawn out of order if `chromosomes_breaks` has a chromosome that is not in `chromosomes`
- Type: logic
- Effect: wrong-result
- Trigger: option
- Input: option
- Severity: medium
- Security: no
- Evidence: read
- Location: lib/Circos/Ideogram.pm:142-316
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

The effect is the same as for CIRCOS-B022. It happens with `chromosomes_display_default = no`.

### CIRCOS-B024: `chromosomes_reverse = -tag` and the singular `chromosome_reverse` have no effect
- Type: logic
- Effect: wrong-result
- Trigger: option
- Input: option
- Severity: medium
- Security: no
- Evidence: read
- Location: lib/Circos.pm:276,5815-5823, register_chromosomes_direction
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

### CIRCOS-B025: Scales are compared as text with `relative_scale_spacing = mode`
- Type: logic
- Effect: wrong-result
- Trigger: option
- Input: option
- Severity: medium
- Security: no
- Evidence: read
- Location: lib/Circos.pm:5697-5702, ideogram_spacing
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

`0.5` and `0.50` were different.

### CIRCOS-B026: Angles below -360 degrees are truncated to whole degrees
- Type: numeric
- Effect: wrong-result
- Trigger: option
- Input: option
- Severity: medium
- Security: no
- Evidence: read
- Location: lib/Circos.pm:6955, getanglepos
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

For example with `angle_offset = -500`.

### CIRCOS-B027: Counterclockwise images have wrong axis breaks
- Type: logic
- Effect: wrong-result
- Trigger: option
- Input: option
- Severity: medium
- Security: no
- Evidence: read
- Location: lib/Circos.pm:4476-4670, draw_axis_break
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

### CIRCOS-B028: Axis break style 1 stops the program if the ideograms have different radii
- Type: logic
- Effect: crash
- Trigger: option
- Input: option
- Severity: medium
- Security: no
- Evidence: read
- Location: lib/Circos.pm:4530-4548, draw_axis_break
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

### CIRCOS-B029: `parse_spacing` ignores `min`
- Type: logic
- Effect: wrong-result
- Trigger: option
- Input: option
- Severity: medium
- Security: no
- Evidence: read
- Location: lib/Circos/Division.pm:168-196, parse_spacing
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

Because of this, axis lines with a relative `spacing` were omitted if `y0` and `y1` are relative too.

### CIRCOS-B030: `make_divisions` overwrites the spacing of its block
- Type: logic
- Effect: wrong-result
- Trigger: option
- Input: option
- Severity: medium
- Security: no
- Evidence: read
- Location: lib/Circos/Division.pm:128, make_divisions
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

## Links

### CIRCOS-B031: `within()` uses the size of the first end for the second end
- Type: logic
- Effect: wrong-result
- Trigger: option
- Input: option
- Severity: medium
- Security: no
- Evidence: reproduced
- Location: lib/Circos/Expression.pm:226-242, parse_expression
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

Rules matched the wrong links
(tutorial 5/5). In rules of plots it stopped the program.

### CIRCOS-B032: `perturb_bezier_radius_purity` is ignored for ribbons
- Type: logic
- Effect: wrong-result
- Trigger: option
- Input: option
- Severity: medium
- Security: no
- Evidence: read
- Location: lib/Circos.pm:1330
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

### CIRCOS-B033: Curves with `bezier_radius_purity = 1` can stop the program with a division by zero
- Type: numeric (CWE-369)
- Effect: crash
- Trigger: option
- Input: option
- Severity: medium
- Security: no
- Evidence: read
- Location: lib/Circos.pm:6295-6393, bezier_control_points
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

### CIRCOS-B034: Links to a chromosome that is not in the karyotype stop the program in some formats only
- Type: logic
- Effect: rejects-valid
- Trigger: rare-valid-input
- Input: user
- Severity: medium
- Security: no
- Evidence: read
- Location: lib/Circos/IO.pm:222-235
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

They were skipped in the other formats.

### CIRCOS-B035: Files that mix one-line and two-line links give links joined from unrelated lines
- Type: validation
- Effect: wrong-result
- Trigger: malformed-file
- Input: user
- Severity: medium
- Security: no
- Evidence: read
- Location: lib/Circos/IO.pm:171-179,429-440
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

Files with lines with 3 fields do too.

## Plots

### CIRCOS-B036: Lines whose fill color changes are filled wrongly on reversed ideograms
- Type: logic
- Effect: wrong-result
- Trigger: option
- Input: option
- Severity: medium
- Security: no
- Evidence: read
- Location: lib/Circos.pm:3031-3058
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

Version 0.69-10 corrected the same for lines with one fill color (lines 3068-3070).

### CIRCOS-B037: Highlight plots with the parameter `ideogram` stop the program
- Type: logic
- Effect: rejects-valid
- Trigger: option
- Input: option
- Severity: medium
- Security: no
- Evidence: read
- Location: lib/Circos/Track/Highlight.pm:111-113
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

### CIRCOS-B038: `position = min,max` of axis lines draws an additional line at 0
- Type: logic
- Effect: wrong-result
- Trigger: option
- Input: option
- Severity: medium
- Security: no
- Evidence: read
- Location: lib/Circos/Division.pm:157-166,211-227, parse_position and parse_value
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

### CIRCOS-B039: `fill_color` of a scatter track is ignored for circles
- Type: logic
- Effect: wrong-result
- Trigger: option
- Input: option
- Severity: medium
- Security: no
- Evidence: reproduced
- Location: lib/Circos.pm:2837-2859
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

They had the `color` of the track. (Images
made by earlier versions, such as those of the tutorials 6/12 and 10/4, have the fill color.) A
`fill_color` for all tracks in `<plots>` does not replace the `color` of a track with circles.

### CIRCOS-B040: Scatter glyphs other than circles get a meaningless color if `color` is a list
- Type: logic
- Effect: wrong-result
- Trigger: option
- Input: option
- Severity: medium
- Security: no
- Evidence: read
- Location: lib/Circos.pm:2943-2946
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

They are now
colored by value, like circles.

### CIRCOS-B041: Heatmaps use `min_size` of the wrong ideogram if ideograms are reordered
- Type: logic
- Effect: wrong-result
- Trigger: option
- Input: option
- Severity: medium
- Security: no
- Evidence: read
- Location: lib/Circos.pm:3662
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

## Ticks

### CIRCOS-B042: Ticks given by `rposition`, or by `position` with the value 0, are not drawn
- Type: logic
- Effect: wrong-result
- Trigger: option
- Input: option
- Severity: medium
- Security: no
- Evidence: reproduced
- Location: lib/Circos.pm:4807, draw_ticks
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

Seen in tutorial 4/8.

### CIRCOS-B043: `rposition = 1` is beyond the end of the ideogram
- Type: logic
- Effect: wrong-result
- Trigger: option
- Input: option
- Severity: medium
- Security: no
- Evidence: read
- Location: lib/Circos.pm:5434-5439, process_tick_structure
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

The tick was not drawn. It is now at the last base.

### CIRCOS-B044: `rspacing` is always relative to the ideogram
- Type: logic
- Effect: wrong-result
- Trigger: option
- Input: option
- Severity: medium
- Security: no
- Evidence: read
- Location: lib/Circos.pm:5416, process_tick_structure
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

Without `rdivisor = ideogram` on a cropped ideogram the spacing was relative to the
ideogram, but the labels to the chromosome. A parenthesis is in the wrong place.

### CIRCOS-B045: Tick blocks with the same spacing and radius all have the size and thickness of the first
- Type: logic
- Effect: wrong-result
- Trigger: option
- Input: option
- Severity: medium
- Security: no
- Evidence: read
- Location: lib/Circos.pm:5498-5505, process_tick_structure
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

This also concerns blocks with the same position.

### CIRCOS-B046: `min_label_distance_to_edge` stops the program if the ticks have several radii
- Type: logic
- Effect: rejects-valid
- Trigger: option
- Input: option
- Severity: medium
- Security: no
- Evidence: read
- Location: lib/Circos.pm:5498-5546, process_tick_structure
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

### CIRCOS-B047: `thickness` of ticks in units of `r` does not work
- Type: logic
- Effect: rejects-valid
- Trigger: option
- Input: option
- Severity: medium
- Security: no
- Evidence: read
- Location: lib/Circos.pm:5523, process_tick_structure
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

The size of the tick is looked up under a key without the radius.

### CIRCOS-B048: `thousands_sep = no` does not work
- Type: logic
- Effect: wrong-result
- Trigger: option
- Input: option
- Severity: medium
- Security: no
- Evidence: read
- Location: lib/Circos.pm:5045, draw_ticks
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

Only whether the parameter is defined is checked.

### CIRCOS-B049: `mod` without `format` does not work
- Type: logic
- Effect: wrong-result
- Trigger: option
- Input: option
- Severity: medium
- Security: no
- Evidence: read
- Location: lib/Circos.pm:5028-5034, draw_ticks
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

There is no default format, unlike for labels without `mod`.

### CIRCOS-B050: Tick filters such as `hs1:0` apply to the whole chromosome
- Type: logic
- Effect: wrong-result
- Trigger: option
- Input: option
- Severity: medium
- Security: no
- Evidence: read
- Location: lib/Circos.pm:6175, parse_ideogram_filter
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

## Data and units

### CIRCOS-B051: Conversion of units in the reverse direction divides by zero
- Type: numeric (CWE-369)
- Effect: crash
- Trigger: option
- Input: option
- Severity: medium
- Security: no
- Evidence: read
- Location: lib/Circos/Unit.pm:228-229, unit_convert
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

### CIRCOS-B052: `1+5kb` is read as `1+5` followed by a unit
- Type: logic
- Effect: wrong-result
- Trigger: option
- Input: option
- Severity: medium
- Security: no
- Evidence: read
- Location: lib/Circos/Unit.pm:349, parse_suffixed_number
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

### CIRCOS-B053: `bin_values_num` does not work together with `sort_bin_values`
- Type: logic
- Effect: wrong-result
- Trigger: option
- Input: option
- Severity: medium
- Security: no
- Evidence: read
- Location: lib/Circos/IO.pm:377-382
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

The unsorted values are used.

## Expressions

### CIRCOS-B054: Values are pasted into Perl code
- Type: injection (CWE-95)
- Effect: wrong-result
- Trigger: option
- Input: user
- Severity: medium
- Security: possible
- Evidence: read
- Location: lib/Circos/Expression.pm:104,368-380, replace_string and eval_expression
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

Text with quotes, parentheses, operators or a leading zero
changed the meaning of the expression, and `1-var(x)` failed for negative `x`. For the same reason
`var(x).'text'` failed for numbers, and `var(a).var(b)` made a decimal number of the two.

The code is run by `eval`, and the values can come from the data files that the image is made from, so this is also a
possible code injection where rules use text from files of others. This was read in the code and not tested.

A variable now
stands for exactly its value, and there is no Perl `eval`. (Within a longer string in double quotes text still appears with
quotes, as upstream: `"x var(chr)"` gives `x 'hs1'`.)

### CIRCOS-B055: `between(hs1, hs2)`, `fromto` and `tofrom` never match with a space after the comma
- Type: logic
- Effect: wrong-result
- Trigger: option
- Input: option
- Severity: medium
- Security: no
- Evidence: read
- Location: lib/Circos/Expression.pm:244-263, parse_expression
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

Such rules now apply.

### CIRCOS-B056: Parameters of a rule are computed and assigned one by one in random order
- Type: nondeterminism
- Effect: wrong-result
- Trigger: option
- Input: option
- Severity: medium
- Security: no
- Evidence: read
- Location: lib/Circos/Rule.pm:205-215, apply_rule_to_point
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

For example `end` could
depend on the new value of `start`. All are now computed first.

### CIRCOS-B057: Units are applied within text
- Type: logic
- Effect: wrong-result
- Trigger: option
- Input: user
- Severity: medium
- Security: no
- Evidence: read
- Location: lib/Circos/Expression.pm:66-77, format_condition
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

The gene names `A2BP1` and `L3MBTL4` became `A21` and
`L3000000TL4` in rules, which also moved other labels.

### CIRCOS-B058: Parameters that refer to each other do not terminate
- Type: validation (CWE-835)
- Effect: hang
- Trigger: invalid-option
- Input: option
- Severity: low
- Security: no
- Evidence: read
- Location: lib/Circos/Expression.pm:83-127, eval_expression
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

They are errors now.

## Configuration

### CIRCOS-B059: `post_increment_counter = 0` is ignored
- Type: logic
- Effect: wrong-result
- Trigger: option
- Input: option
- Severity: medium
- Security: no
- Evidence: read
- Location: lib/Circos/Configuration.pm:504-535,621-639
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

`plot:0` worked.

### CIRCOS-B060: `-param a=b=c` loses the text after the second `=`
- Type: logic
- Effect: wrong-result
- Trigger: option
- Input: option
- Severity: medium
- Security: no
- Evidence: read
- Location: lib/Circos/Configuration.pm:237, populateconfiguration
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

### CIRCOS-B061: `-cdump` loses text after the second separator
- Type: logic
- Effect: wrong-result
- Trigger: option
- Input: option
- Severity: medium
- Security: no
- Evidence: read
- Location: lib/Circos/Configuration.pm:121, dump_config
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

The old list says "`-param a=b=c` and `-cdump` lost the text after the second `=`". In the code `-cdump` splits at `:`.

### CIRCOS-B062: Some forms of the Apache-like syntax are not read
- Type: logic
- Effect: rejects-valid
- Trigger: option
- Input: option
- Severity: medium
- Security: no
- Evidence: read
- Location: lib/Circos/Configuration.pm:811-822, which uses the module Config::General
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

Quoted include names, `<x />` and a continuation on the last line of a file were not read.

## Image maps

### CIRCOS-B063: The radius of circles in image maps is their diameter
- Type: logic
- Effect: wrong-result
- Trigger: option
- Input: option
- Severity: medium
- Security: no
- Evidence: read
- Location: lib/Circos.pm:2882-2887
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

### CIRCOS-B064: `image_map_yshift` is ignored
- Type: logic
- Effect: wrong-result
- Trigger: option
- Input: option
- Severity: medium
- Security: no
- Evidence: read
- Location: lib/Circos.pm:2884,2936,6636,6868
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

The x shift was used.

### CIRCOS-B065: Areas of a second tick block with `url` cover the whole ideogram
- Type: logic
- Effect: wrong-result
- Trigger: option
- Input: option
- Severity: medium
- Security: no
- Evidence: read
- Location: lib/Circos.pm:5251-5292, draw_ticks
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

With two tick blocks with `url` and the same spacing and radius, the first area of the second block
covered the whole ideogram.

### CIRCOS-B066: Areas of glyphs, text and ribbons are left out if no PNG is made
- Type: logic
- Effect: wrong-result
- Trigger: option
- Input: option
- Severity: medium
- Security: no
- Evidence: read
- Location: lib/Circos.pm:2872-2890,6567-6644; lib/Circos/Text.pm, draw_text
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

This is about image maps.

### CIRCOS-B067: Apostrophes in links end the attribute in image maps
- Type: injection (CWE-116)
- Effect: wrong-result
- Trigger: option
- Input: user
- Severity: medium
- Security: possible
- Evidence: read
- Location: lib/Circos.pm:6890-6895, report_image_map
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

The links can contain text from data files, so this can add attributes to the HTML.

### CIRCOS-B068: Map files are named `map.html.html`
- Type: logic
- Effect: wrong-result
- Trigger: option
- Input: option
- Severity: medium
- Security: no
- Evidence: read
- Location: lib/Circos.pm:191
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

The extension of another name is checked.

### CIRCOS-B069: Text is used as a format when the image map is written
- Type: injection (CWE-134)
- Effect: wrong-result
- Trigger: option
- Input: user
- Severity: medium
- Security: possible
- Evidence: read
- Location: lib/Circos.pm:3699
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

`%` in links failed.

### CIRCOS-B070: `image_map_missing_parameter = removeparam` stops the program for some links
- Type: logic
- Effect: crash
- Trigger: option
- Input: option
- Severity: medium
- Security: no
- Evidence: read
- Location: lib/Circos/URL.pm:94-99, format_url
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

## Text

### CIRCOS-B071: The label `0` is measured as `M` with `debug_validate = no`
- Type: logic
- Effect: wrong-result
- Trigger: option
- Input: option
- Severity: medium
- Security: no
- Evidence: read
- Location: lib/Circos/Font.pm:186, get_label_size
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

### CIRCOS-B072: Labels such as `-` or `.` stop the program at small sizes
- Type: logic
- Effect: crash
- Trigger: rare-valid-input
- Input: user
- Severity: medium
- Security: no
- Evidence: read
- Location: unknown
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

Their height is 0.

### CIRCOS-B073: `<` in labels gives an invalid SVG file
- Type: injection (CWE-91)
- Effect: wrong-result
- Trigger: rare-valid-input
- Input: user
- Severity: medium
- Security: possible
- Evidence: read
- Location: lib/Circos/SVG.pm:231-232, draw_text
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

Only `&` is escaped.

### CIRCOS-B074: HTML entities are written literally in the SVG
- Type: logic
- Effect: wrong-result
- Trigger: rare-valid-input
- Input: user
- Severity: medium
- Security: no
- Evidence: read
- Location: lib/Circos/SVG.pm:232, draw_text
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

Entities such as `&beta;` were drawn as characters on the bitmap, and measured as such.

## Command line and output

### CIRCOS-B075: `-nopng` and `-nosvg` are ignored if the name of the output file has an extension
- Type: logic
- Effect: wrong-result
- Trigger: option
- Input: option
- Severity: medium
- Security: no
- Evidence: read
- Location: lib/Circos.pm:163-164
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

### CIRCOS-B076: The background image is missing in the SVG
- Type: logic
- Effect: wrong-result
- Trigger: option
- Input: option
- Severity: medium
- Security: no
- Evidence: read
- Location: lib/Circos.pm:711-717
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

### CIRCOS-B077: The SVG has the wrong size with a background image
- Type: logic
- Effect: wrong-result
- Trigger: option
- Input: option
- Severity: medium
- Security: no
- Evidence: read
- Location: lib/Circos.pm:675-677,715
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

The document claimed the configured size, while the
bitmap had the size of the image.

### CIRCOS-B078: The color `transparent` is almost black in the SVG
- Type: logic
- Effect: wrong-result
- Trigger: option
- Input: option
- Severity: medium
- Security: no
- Evidence: read
- Location: lib/Circos/Colors.pm:513-523, find_transparent; lib/Circos.pm:699-702,712
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

It was `rgb(0,0,1)` for all elements. On the bitmap it
made a hole in what was drawn before. Elements with this color are now not visible.

For the same reason `background = transparent` was `rgb(0,0,1)` in the SVG.

## Reproduced on purpose

These do not affect correctness of an image without being visible in the configuration, and changing
them would alter existing images.

### CIRCOS-B079: `color_mapping_boundaries` has no effect
- Type: logic
- Effect: wrong-result
- Trigger: option
- Input: option
- Severity: medium
- Security: no
- Evidence: read
- Location: lib/Circos.pm:1613-1617; lib/Circos/Heatmap.pm:177-242, rescale_mapping
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

The rescaled limits are computed, but not used. The port uses them for the colors of heatmaps, scatter
plots and tiles. Patterns are not affected: upstream does not give the boundaries to them. With
`color_mapping = 2` the first and the last color are only for values outside of the range, so
boundaries for these have no effect.

### CIRCOS-B080: `pattern` of a tile is not drawn
- Type: logic
- Effect: wrong-result
- Trigger: option
- Input: option
- Severity: medium
- Security: no
- Evidence: read
- Location: lib/Circos.pm:3483-3632
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

The pattern is looked up like that of a heatmap, but not given to `slice`. The port draws it.

### CIRCOS-B081: `scale_log_base` works opposite to its description in the tutorials
- Type: docs
- Effect: cosmetic
- Trigger: option
- Input: option
- Severity: low
- Security: no
- Evidence: read
- Location: lib/Circos/Heatmap.pm:288-289, encode_mapping_region
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

The color index is
`n = N * f**scale_log_base`, not `N * f**(1/scale_log_base)`, so values above 1 give fewer colors to
values close to `min`.

The code is right, and only the text of the tutorials is wrong: the slides of the author's
courses (Session 2, Data Tracks, EMBO course in Izmir, 2016) say that values below 1 give a
"greater dynamic range of color for smaller values", and values above 1 for larger values, as the
code does. The images of the tutorials could not be checked. The port computes the same as
upstream, and describes it correctly (`encode_mapping` in `src/circos/heatmap.rs`).

### CIRCOS-B082: A two-line link whose second line is at `record_limit` is dropped
- Type: logic
- Effect: wrong-result
- Trigger: option
- Input: option
- Severity: medium
- Security: no
- Evidence: read
- Location: lib/Circos/IO.pm:416-421
- Upstream: found in 0.69-10; latest checked: 0.69-10 (2026-12-29); reported: unknown
- Port: fixed

`record_limit` counts lines, not links, for such links.

This is meant for a link of which only the first line was read. The port drops only such a link.
The limit still counts lines, as upstream.
