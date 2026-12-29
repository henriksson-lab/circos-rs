//! `%GROUPERROR` and `%ERROR` of Circos::Error (generated from the upstream module).

pub(crate) static GROUPERROR: &[(&str, &str)] = &[
    ("color", r#"color handling error"#),
    ("configuration", r#"configuration file error"#),
];

/// (category, id, sprintf format)
pub(crate) static ERROR: &[(&str, &str, &str)] = &[
    (
        "argument",
        "list_size",
        r#"Function [%s] in package [%s] expected a list of size [%d] but only saw [%d] elements."#,
    ),
    (
        "color",
        "bad_alpha",
        r#"Color string [%s] alpha value [%s] must be in range [0,1], where 0 is opaque and 1 is transparent."#,
    ),
    (
        "color",
        "bad_color_component",
        r#"Color space [%s] color definition [%s] is malformed. The component [%s] must be in range [%s-%s]."#,
    ),
    (
        "color",
        "bad_name_in_list",
        r#"The color list [%s] included a color definition [%s] that does not match any previously defined color."#,
    ),
    (
        "color",
        "bad_rgb_lookup",
        r#"Could not find a color with RGB value %d,%d,%d."#,
    ),
    (
        "color",
        "cannot_allocate",
        r#"Could not allocate color [%s] with definition [%s] (error: %s)."#,
    ),
    (
        "color",
        "circular_defn",
        r#"You have a circular color definition in your <color> block. Color [%s] and [%s] refer to each other.
You can define one color in terms of another, such as
 red=255,0,0
 favourite=red
but you must avoid loops, such as
 red=favourite
 favourite=red"#,
    ),
    (
        "color",
        "clear_redefined",
        r#"You defined a color named 'clear' but this name is reserved as synonym for 'transparent'. Plese remove this definition and call your color something else."#,
    ),
    (
        "color",
        "malformed_hex",
        r#"HEX definition [%s] is not in the correct format. You must use one of
 HEX
 hex(HEX)
where HEX is a 6 character case-insensitive hexadecimal string (e.g. ff0099). No leading # is required."#,
    ),
    (
        "color",
        "malformed_hsv",
        r#"HSV definition [%s] is not in the correct format. You must use
 h,s,v = 60,1,0.5
or
 h,s,v,a = 0,1,0.5,100
where a is the alpha channel (0-127), h is the hue (0-360), s is saturation (0-1) and v is the value (0-1)."#,
    ),
    (
        "color",
        "malformed_lch",
        r#"LCH definition [%s] is not in the correct format. You must use
 l,c,h = 60,50,180
or
 l,c,h,a = 60,50,180,100
where a is the alpha channel (0-127), and l,c is in the range 0 about 100 and h in the range 0 to 360."#,
    ),
    (
        "color",
        "malformed_rgb",
        r#"RGB definition [%s] is not in the correct format. You must use one of
 r,g,b
 r,g,b,a
 rgb(r,g,b)
 rgba(r,g,b,a)

where a is the alpha channel (0-1), and r,g,b components are in the range 0-255."#,
    ),
    (
        "color",
        "malformed_structure",
        r#"The color [%s] is not defined correctly. Saw a data structure of type [%s] instead of a simple color assignment."#,
    ),
    (
        "color",
        "multiple_defn",
        r#"The color [%s] has multiple distinct definitions - please use only one of these.
%s"#,
    ),
    (
        "color",
        "reserved_name_a",
        r#"You are trying to allocate color [%s] with definition [%s], but names ending in _aN are reserved for colors with transparency."#,
    ),
    (
        "color",
        "undef_value",
        r#"Tried to apply color function [%s] to an undefined value"#,
    ),
    (
        "color",
        "undefined",
        r#"You've asked for color named [%s] but this color has not been defined.
Please verify that you've included all the color files you wanted in the <color> block.
If you've asked for a transparent color (e.g. blue_a3), make sure that in the <image> block you have auto_alpha_colors=yes and an appropriate value for auto_alpha_steps."#,
    ),
    (
        "configuration",
        "bad_command_line_options",
        r#"Some of the command-line options you provided [%s] are either unknown or ambiguous."#,
    ),
    (
        "configuration",
        "bad_parameter_type",
        r#"You attempted to reference a configuration parameter group with name [%s], but it is not defined"#,
    ),
    (
        "configuration",
        "bad_pointer",
        r#"Problem with variable lookup in configuration file. You referenced variable [%s] (seen as %s) in another parameter, but this variable is not defined."#,
    ),
    (
        "configuration",
        "bad_var_value",
        r#"Could not parse variable/value pair [%s] using the delimiter regular expression [%s]."#,
    ),
    (
        "configuration",
        "cannot_find_include",
        r#"Error parsing the configuration file. You used an <<include FILE>> directive, but the FILE could not be found. This FILE is interpreted relative to the configuration file in which the <<include>> directive is used. Circos lookd for the file in these directories

%s

The Config::General module reported the error

%s"#,
    ),
    (
        "configuration",
        "cannot_parse_file",
        r#"Error parsing the configuration file. The Config::General module reported the error

%s"#,
    ),
    (
        "configuration",
        "defined_twice",
        r#"Parameter [%s] of type [%s] is defined twice. Some parameters can have multiple values, but not this one."#,
    ),
    (
        "configuration",
        "deprecated",
        r#"The configuration syntax [%s] is deprecated and no longer supported. Instead, use [%s]."#,
    ),
    (
        "configuration",
        "missing",
        r#"file(error/configuration.missing.txt)"#,
    ),
    (
        "configuration",
        "multi_word_key",
        r#"Your parameter [%s] contains a white space. This is not allowed. You either forgot a '=' in assignment (e.g. 'red 255,0,0' vs 'red = 255,0,0') or used a multi-word parameter name
 (e.g. 'my red = 255,0,0' vs 'my_red = 255,0,0'"#,
    ),
    (
        "configuration",
        "multiple_defn_in_list",
        r#"Configuration value [%s] defines parameter [%s] more than once. This is not allowed. If you want to override a parameter included from a file, use * suffix (e.g. file* = myfile.png)"#,
    ),
    (
        "configuration",
        "multivalue",
        r#"Configuration parameter [%s] in parent block [%s] has been defined more than once in the block shown above, and has been interpreted as a list. This is not allowed. Did you forget to comment out an old value of the parameter?"#,
    ),
    (
        "configuration",
        "no_block",
        r#"You did not define an <%s> block in the configuration file."#,
    ),
    ("configuration", "no_counter", r#"No such counter [%s]"#),
    (
        "configuration",
        "no_debug_group",
        r#"You asked for debug group [%s] using -debug_group. This group is not defined. Please use one of

[%s]

To request all groups, use -debug_group _all."#,
    ),
    (
        "configuration",
        "no_housekeeping",
        r#"You did not include the etc/housekeeping.conf file in your configuration file. This file contains many important system parameters and must be included in each Circos configuration.

To do so, use

  <<include etc/housekeeping.conf>>

in your main configuration file. For an example, see

  http://www.circos.ca/documentation/tutorials/quick_guide/hello_world/configuration

If you have made other provisions to include these parameters, make sure you have

  housekeeping = yes

defined to skip this check."#,
    ),
    (
        "configuration",
        "no_karyotype",
        r#"You did not define a karyotype file. Are you sure your configuration file is well formed?"#,
    ),
    (
        "configuration",
        "no_such_conf_item",
        r#"You attempted to reference a configuration parameter using %s, but no parameter was found at the configuration file position %s.

To reference a parameter in another block, provide the full block path, such as conf(ideogram,spacing,default). In general, conf(block1,block2,...,blockn,parameter).

To reference the first defined parameter above the block in which conf() is called, use conf(.,parameter)."#,
    ),
    (
        "configuration",
        "parampath_missing",
        r#"You tried to set the parameter [%s] to value [%s] using -param, but the block [%s] does not exist in the configuration file."#,
    ),
    (
        "configuration",
        "parampath_nothash",
        r#"You tried to set the parameter [%s] to value [%s] using -param, but the block [%s] is not unique."#,
    ),
    (
        "configuration",
        "undefined_parameter",
        r#"The required parameter [%s] for [%s] block was not defined"#,
    ),
    (
        "configuration",
        "undefined_string",
        r#"Could not parse value for configuration parameter [%s] in block [%s]. The location in the configuration is shown above."#,
    ),
    (
        "configuration",
        "unsupported_parameter",
        r#"Parameter [%s] of type [%s] is not supported."#,
    ),
    (
        "data",
        "bad_karyotype_format",
        r#"Could not parse line from karyotype file. The line

  %s

is missing fields. The correct format is

  chr - chr_name chr_label start end color options

for chromosomes and

  band chr_name band_name band_label start end color options

for cytogenetic bands. Please see data/karyotype in the distribution for examples."#,
    ),
    (
        "data",
        "band_on_missing_chr",
        r#"Bands for chromosome [%s] are defined but the chromosome itself has no definition.
Is there a 'chr' line for this chromosome in the karyotype file?"#,
    ),
    (
        "data",
        "band_overlaps",
        r#"Band [%s] on chromosome [%s] overlaps with another band by more than [%s]."#,
    ),
    (
        "data",
        "band_sticks_out",
        r#"Band [%s] on chromosome [%s] has coordinates that extend outside chromosome."#,
    ),
    (
        "data",
        "data_range_exceeded",
        r#"Data point of type [%s] [%s] extended past end of ideogram [%s %s]. You've set data_out_of_range=fatal, so Circos is quitting. See etc/housekeeping.conf for other options of this parameter."#,
    ),
    (
        "data",
        "inconsistent_karyotype_coordinates",
        r#"Start [%s] must be smaller than end [%s] coordinate in karyotype file."#,
    ),
    (
        "data",
        "malformed_karyotype_coordinates",
        r#"Start [%s] and/or end [%s] coordinate in karyotype file don't appear to be numbers. Thousands separators , and _ are allowed, but not any other characters."#,
    ),
    (
        "data",
        "malformed_span",
        r#"There was a problem initializing a span. Saw start [%s] and end [%s]. The start must not be greater than the end, and the coordinates not too large."#,
    ),
    (
        "data",
        "repeated_chr_in_karyotype",
        r#"Chromosome [%s] defined more than once in karyotype file."#,
    ),
    (
        "data",
        "unknown_karyotype_line",
        r#"You have a line starting with field [%s] in the karyotype file but currently only 'chr' or 'band' lines are supported.

%s"#,
    ),
    (
        "font",
        "init_error",
        r#"Could not initalize font from file [%s] to find out its name for SVG"#,
    ),
    (
        "font",
        "no_def",
        r#"Non-existent font definition for font [%s] requested for [%s]."#,
    ),
    (
        "font",
        "no_file",
        r#"Could not find file for font [%s] which has definition [%s] requested for [%s]"#,
    ),
    (
        "font",
        "no_name",
        r#"Non-existent font definition for font [%s] requested for [%s]."#,
    ),
    (
        "font",
        "no_name_in_font",
        r#"Could not determine font name from font file [%s]"#,
    ),
    (
        "font",
        "no_ttf",
        r#"There was a problem with True Type font support. Circos could not render text from the font file
  %s
Please check that gd (system graphics library) and GD (Perl's interface to gd) are compiled with True Type support.
On UNIX systems, try
  gdlib-config --all
and look for GD_FREETYPE in the 'features' line and -lfreetype in the 'libs' line. If these are there, it's likely that your Perl GD module needs recompiling.
For help in installing libgd and/or GD, see
  http://www.perlmonks.org/?node_id=621579"#,
    ),
    (
        "function",
        "pairwise",
        r#"You have tried to use the %s(a,b,x,y) function but one of the arguments a=[%s] b=[%s] c=[%s] d=[%s] is undefined."#,
    ),
    (
        "function",
        "remap_min_max",
        r#"You must pass five parameters to remap(). The syntax is
 remap(value,min,max,remap_min,remap_max)
You have set min [%s] = max [%s], but this only makes sense if remap_min [%s] = remap_max [%s]."#,
    ),
    (
        "function",
        "remap_wrong_num_args",
        r#"You must pass five parameters to remap(). The syntax is
 remap(value,min,max,remap_min,remap_max)"#,
    ),
    (
        "function",
        "sample_list_bad_arg",
        r#"Argument to sample_list must be a list but saw [%s] of type [%s]."#,
    ),
    (
        "geometry",
        "angle_out_of_bounds",
        r#"The angle [%f] is out of bounds. Expected value in [-90,270]."#,
    ),
    (
        "geometry",
        "bad_angle_or_radius",
        r#"Tried to obtain (x,y) coordinate from angle [%s] and radius [%s], but one of these was not defined."#,
    ),
    (
        "graphics",
        "brush_zero_size",
        r#"Cannot create a brush with zero width"#,
    ),
    (
        "heatmap",
        "rescale_boundary_bad_fmt",
        r#"Could not parse the color mapping boundary string [%s]. The format is x1:z1,x2:z2,... where xi is the position desired for color index zi."#,
    ),
    (
        "heatmap",
        "rescale_boundary_bad_position",
        r#"The the color mapping boundary position [%s] is not a number."#,
    ),
    (
        "heatmap",
        "rescale_boundary_bad_value",
        r#"The the color mapping boundary value [%s] is not an integer."#,
    ),
    (
        "heatmap",
        "rescale_boundary_position_not_increasing",
        r#"Your color mapping boundaries do not specify increasing positions. Saw successive positions of [%d] and [%d]."#,
    ),
    (
        "heatmap",
        "rescale_boundary_position_out_of_bounds",
        r#"The color mapping boundary [%f] is beyond the range of plot value range [%f,%f]"#,
    ),
    (
        "heatmap",
        "rescale_boundary_value_not_increasing",
        r#"Your color mapping boundaries do not specify increasing color index. Saw successive values of [%d] and [%d]."#,
    ),
    (
        "heatmap",
        "rescale_boundary_value_out_of_bounds",
        r#"You asked to rescale the color mapping to center color index [%d] on value [%f]. The index is out of range -- you only have [%d] colors to pick from. Set the color index to be in the range [0-%d]"#,
    ),
    (
        "ideogram",
        "bad_relative_scale",
        r#"Relative scale for a chromosome must be in the range (0,1). The scale value is meant to represent the fraction of the circle occupied by the ideogram. Your value [%s] for ideogram [%s, tag %s] is out of bounds.
If you want to make all ideograms the same physical size on the figure, set the same relative scale to each. For example, use

 chromosomes_scale = /./=0.1r"#,
    ),
    (
        "ideogram",
        "bad_scaled_position",
        r#"Could not correctly apply scaling to find pixel position for ideogram [%s] position [%s]."#,
    ),
    (
        "ideogram",
        "bad_spacing_scale",
        r#"The relative_scale_spacing parameter had a value that could not be understood [%s]. Options are min|max|average|mode for spacing based on scale statistics of all ideograms and minadj|maxadj|averageadj|modeadj if you wish to consider only ideograms flanking the space.

You can also specify the scale using a positive floating point value."#,
    ),
    (
        "ideogram",
        "cannot_place",
        r#"Chromosomes_order string cannot be processed because group
 %s
cannot be placed in the figure. This may be due to more tags in the chromosomes_order field than ideograms."#,
    ),
    (
        "ideogram",
        "max_number",
        r#"You have asked to draw [%d] ideograms, but the maximum is currently set at [%d]. To increase this number change max_ideograms in etc/housekeeping.conf. Keep in mind that drawing that many ideograms may create an image that is too busy and uninterpretable."#,
    ),
    (
        "ideogram",
        "multiple_end_anchors",
        r#"Only one chromosome order group can have an end '$' anchor"#,
    ),
    (
        "ideogram",
        "multiple_start_anchors",
        r#"Only one chromosome order group can have a start '^' anchor"#,
    ),
    (
        "ideogram",
        "multiple_tag",
        r#"Incorrectly formatted chromosomes_order field (or content of chromosomes_order_file). Tag [%s] appears multiple times, but must be unique."#,
    ),
    (
        "ideogram",
        "no_ideograms_to_draw",
        r#"No ideograms to draw. Either define some in 'chromosomes' parameter or set
 chromosomes_display_default = yes"#,
    ),
    (
        "ideogram",
        "no_such_idx",
        r#"Tried to fetch a chromosome with index [%d], but no such chromosome exists."#,
    ),
    (
        "ideogram",
        "no_such_name",
        r#"You referenced a chromosome with name [%s], but no such chromosome exists. Check the karyotype file to make sure that it is defined."#,
    ),
    (
        "ideogram",
        "orphan_tag",
        r#"Incorrectly formatted chromosomes_order field (or content of chromosomes_order_file). Tag [%s] is not associated with any chromosome."#,
    ),
    (
        "ideogram",
        "regex_tag",
        r#"You have used a regular expression in the 'chromosomes' parameter in the string
 %s
together with a tag [%s]. This combination is not supported."#,
    ),
    (
        "ideogram",
        "reserved_chr",
        r#"You have an ideogram with the name [%s] which is not allowed, as this is a reserved keyword"#,
    ),
    (
        "ideogram",
        "reserved_tag",
        r#"You have an ideogram with the tag [%s] which is not allowed, as this is a reserved keyword"#,
    ),
    (
        "ideogram",
        "start_and_end_anchors",
        r#"You have a chromosome order group with both start '^' and end '$' anchors.
 %s
This is not supported.
If you want to limit which ideograms are drawn, use '-' in front of their names in the chromosomes field. For example,
 chromosomes = -hs1,-hs2"#,
    ),
    (
        "ideogram",
        "undefined_axis_break_style",
        r#"You asked to use axis break style [%s] but this style is not defined. Please make sure you have an <break_style %s> block in the <ideogram><spacing> block."#,
    ),
    (
        "ideogram",
        "unparsable_def",
        r#"Chromosome definition
 %s
could not be parsed. It must be in the format CHR_NAME or CHR_NAME:RUN_LIST. For example
 hs1
 hs1:10-20
 hs1:10-20,30-50
 hs1:(-20,30-)"#,
    ),
    (
        "ideogram",
        "use_undefined",
        r#"Entry in 'chromosomes' parameter [%s] mentions chromosome [%s] which is not defined the karyotype file. Make sure that list_record_delim and list_field_delim are defined (see etc/housekeeping.conf) in order for the 'chromosomes' parameter to be parsed correctly."#,
    ),
    (
        "io",
        "cannot_find",
        r#"Cannot guess the location of file [%s]. Tried to look in the following directories
%s"#,
    ),
    (
        "io",
        "cannot_read",
        r#"Cannot read file [%s] for reading %s. (error %s)"#,
    ),
    (
        "io",
        "cannot_write",
        r#"Cannot open file [%s] for writing %s. Make sure that the directory for this file exists (Circos will not create directories) and is writeable. (error %s)"#,
    ),
    (
        "io",
        "no_directory",
        r#"Cannot find the directory [%s] for writing %s."#,
    ),
    (
        "io",
        "temp_dir_not_created",
        r#"Attempted to automatically determine a directory for temporary files, but failed. Please set the %s parameter to define it."#,
    ),
    (
        "links",
        "duplicate_names",
        r#"Multiple link data sets with name [%s] are defined. This is not supported."#,
    ),
    (
        "links",
        "max_number",
        r#"You have asked to draw [%d] links from file

 %s

but the maximum is currently set at [%d]. To increase this number change max_links in etc/housekeeping.conf. Keep in mind that drawing that many links may create an image that is too busy and uninterpretable."#,
    ),
    (
        "links",
        "single_entry",
        r#"Link [%s] in file [%s] has a single positional entry. A link must have two entries - a start and an end.

 %s"#,
    ),
    (
        "links",
        "too_many_entries",
        r#"Link [%s] in file [%s] has [%s] coordinates. A link must have two coordinates - a start and an end.

 %s"#,
    ),
    (
        "links",
        "too_thick",
        r#"You are attempting to draw a bezier curve of thickness greater than 100 [%d]. This would take a very long time and you don't want to do this."#,
    ),
    (
        "links",
        "too_thin",
        r#"You are attempting to draw a bezier curve of thickness less than 1 [%d]. This would produce nothing. Is this what you want? If so, hide the link. If not, set the thickness to be at least 1."#,
    ),
    (
        "map",
        "url_param_not_set",
        r#"You have tried to use the URL [%s] for an image map, but the parameter in the url [%s] has no value defined for this data point or data set.
To make this error go away, either (a) define the parameter, (b) set
 image_map_missing_parameter = blank
to remove the undefined parameter from the image element, or (c) set
 image_map_missing_parameter = removeurl
to remove the URL from the image element."#,
    ),
    (
        "module",
        "missing",
        r#"You are missing the module [%s]. Use CPAN to install it as described in this tutorial

http://www.circos.ca/documentation/tutorials/configuration/perl_and_modules"#,
    ),
    (
        "parsedata",
        "bad_csv",
        r#"Could not parse comma-delimited list [%s] because of unbalanced parentheses [%d]. Correct syntax is x=(1,2),y=3, which is split along the second comma to x=(1,2) and y=3. If you do not use parentheses, the last item in the list will be considered as a parameter, e.g. x=a,b,c=2 is parsed as x=a,b c=2."#,
    ),
    (
        "parsedata",
        "bad_field_count",
        r#"The line

%s

from file

%s

for a track of type [%s] did not have the expected number of fields, which for this track type are

%s"#,
    ),
    (
        "parsedata",
        "bad_field_format",
        r#"The field [%s] did not have the expected format. The value [%s] was expected to be a [%s]. This was seen in file [%s] on line

%s"#,
    ),
    (
        "parsedata",
        "bad_number",
        r#"The number [%s] did not match expected type [%s]."#,
    ),
    (
        "parsedata",
        "bad_number_range",
        r#"The number [%s] of type [%s] falls outside of allowable range [ %s-%s ]."#,
    ),
    (
        "parsedata",
        "bad_options",
        r#"Error parsing data point options. Saw parameter assignment [%s] but expected it to be in the format x=y. Make sure that you're not using a data file with values for a track that does not require values."#,
    ),
    (
        "parsedata",
        "no_such_ideogram",
        r#"You referenced chromosome [%s] in file [%s], but this chromosome is not defined. Check the karyotype file.

%s"#,
    ),
    (
        "parsedata",
        "no_such_re",
        r#"You tried to test the number [%s] with a number regular expression of type [%s] but this type is not defined. Regexp::Common module returned error [%s]"#,
    ),
    (
        "pattern",
        "cannot_create",
        r#"There was a problem creating the pattern [%s] from image file [%s]."#,
    ),
    (
        "pattern",
        "no_file",
        r#"You asked for pattern [%s] but its associated image file [%s] does not exist."#,
    ),
    (
        "pattern",
        "no_file_def",
        r#"You asked for pattern [%s] but it is not associated with a file definition in the <pattern> block."#,
    ),
    (
        "rule",
        "bad_coord",
        r#"You asked for variable [%s] of coordinate #%s. However, your data has %s coordinates"#,
    ),
    (
        "rule",
        "bad_flow",
        r#"Cannot understand the flow [%s] for the rule tagged [%s]"#,
    ),
    (
        "rule",
        "bad_tag",
        r#"You tried to goto a rule with tag [%s] but no such rule could be found."#,
    ),
    (
        "rule",
        "cannot_undefine",
        r#"You tried to set parameter [%s] to 'undef'. You cannot undefine the position of a data point."#,
    ),
    (
        "rule",
        "conflicting_coord",
        r#"You asked for variable [%s] but your data has [%s] coordinates which have conflicting values of this variable [%s] vs [%s]. Please use %s1 or %s2 to specify which coordinate you wish to use."#,
    ),
    (
        "rule",
        "fn_need_2_coord",
        r#"You've used the function [%s] in the rule

 %s

and applied it to a data value with a single coordinates. This function requires a data value with two coordinates, such as a link. Circos wants to test whether the two coordinates' chromosomes match [%s] and [%s]"#,
    ),
    (
        "rule",
        "fn_wrong_arg",
        r#"You've used the function [%s] in the rule

 %s

with the wrong number of arguments. This function requires [%d] arguments."#,
    ),
    (
        "rule",
        "need_2_coord",
        r#"You asked for variable [%s] for a data point, but the data point only has [%s] coordinates. This variable requires 2 coordinates to compute."#,
    ),
    (
        "rule",
        "no_condition_no_flow",
        r#"This rule has neither a 'condition' nor a 'flow' parameter. One or both are required.
If you want the rule to trigger for each element, set condition = 1
If you want the rule to short circuit all downstream rules, set flow = stop

 %s"#,
    ),
    (
        "rule",
        "wrong_coord_num",
        r#"You tried to parse variables from a data point with an unsupported number of coordinates. Expect 1 or 2, but saw [%s] coordinates."#,
    ),
    (
        "rules",
        "bad_coord",
        r#"You asked for variable [%s] of coordinate #%s. However, your data has %s coordinates"#,
    ),
    (
        "rules",
        "bad_tag",
        r#"You tried to goto a rule with tag [%s] but no such rule could be found."#,
    ),
    (
        "rules",
        "conflicting_coord",
        r#"You asked for variable [%s] but your data has [%s] coordinates which have conflicting values of this variable [%s] vs [%s]. Please use %s1 or %s2 to specify which coordinate you wish to use"#,
    ),
    (
        "rules",
        "flow_syntax_error",
        r#"The flow parameter value [%s] in rule with tag [%s] could not be parsed. Options for this field are

 continue

 restart

 stop {if true|false}

 goto RULETAG {if true|false}"#,
    ),
    (
        "rules",
        "need_2_coord",
        r#"You asked for variable [%s] for a data point, but the data point only has [%s] coordinates. This variable requires 2 coordinates to compute."#,
    ),
    (
        "rules",
        "no_condition",
        r#"This rule does not have a condition field. If you want the rule to trigger for each element, set condition = 1

%s"#,
    ),
    (
        "rules",
        "no_field_value",
        r#"You set up a rule [%s] that uses the parsable field [%s], but this field has no associated value."#,
    ),
    (
        "rules",
        "no_such_field",
        r#"You set up a rule [%s] that uses the parsable field [%s] but the data point you are testing does not have this field. If you want Circos to skip missing fields, set skip_missing_expression_vars=yes in etc/housekeeping.conf

%s."#,
    ),
    (
        "rules",
        "parse_error",
        r#"There was a problem evaluating the string [%s] as code (error: %s)"#,
    ),
    (
        "rules",
        "wrong_coord_num",
        r#"You tried to parse variables from a data point with an unsupported number of coordinates. Expect 1 or 2, but saw [%s] coordinates."#,
    ),
    (
        "rules",
        "wrong_num_elements",
        r#"You set up a rule [%s] that uses the parsable field [%s] but the data point you are testing does not have [%d] elements."#,
    ),
    (
        "support",
        "googlegroup",
        r#"If you are having trouble debugging this error, first read the best practices tutorial for helpful tips that address many common problems
 http://www.circos.ca/documentation/tutorials/reference/best_practices
The debugging facility is helpful to figure out what's happening under the hood
 http://www.circos.ca/documentation/tutorials/configuration/debugging
If you're still stumped, get support in the Circos Google Group.
 http://groups.google.com/group/circos-data-visualization
Please include this error, all your configuration, data files and the version of Circos you're running (circos -v). Do not email me directly -- please use the group."#,
    ),
    ("svg", "no_such_tag", r#"No such SVG tag [%s] is defined."#),
    (
        "system",
        "bad_dimension",
        r#"Dimension [%s] is not defined in expression [%s]"#,
    ),
    (
        "system",
        "bad_error_name",
        r#"What do you know - a fatal error caused by bad error handling.
The error category [%s] and name [%s] is invalid."#,
    ),
    (
        "system",
        "hash_leaf_undef",
        r#"You tried to access the key [%s] of a hash, but it does not exist."#,
    ),
    (
        "system",
        "missing_units_nounit",
        r#"The parameter 'units_nounit' is not defined (usually found in etc/housekeeping.conf). This parameter defines the explicit suffix for unitless quantities. Set it to
 units_nounit = %s"#,
    ),
    (
        "system",
        "missing_units_ok",
        r#"The parameter 'units_ok' is not defined (usually found in etc/housekeeping.conf). This parameter defines allowable units and is required. Set it to
 units_ok = %s"#,
    ),
    (
        "system",
        "undef_parameter",
        r#"The parameter [%s] was not defined. It needs to be defined and have one of these units [%s]."#,
    ),
    (
        "system",
        "unit_format_fail",
        r#"The unit [%s] failed format check. The list of allowable units is set by 'units_ok' (usually in etc/housekeeping.conf)."#,
    ),
    (
        "system",
        "wrong_unit",
        r#"The parameter [%s] value [%s] does not have the correct unit. Saw [%s] but expected one of [%s]."#,
    ),
    (
        "ticks",
        "bad_suffix",
        r#"You used the suffix [%s] in the string [%s]. This suffix is not defined. Use one of K, G, M, or T (or Kb, Gb, Mb, Tb)"#,
    ),
    (
        "ticks",
        "too_many",
        r#"You are trying to draw [%s] ticks on ideogram [%s]. This is a lot of ticks and will take a very long time. Make sure that chromosomes_units parameter is set and read this tutorial

http://www.circos.ca/documentation/tutorials/ticks_and_labels/basics/

To change the maximum tick number, adjust 'max_ticks' in etc/housekeeping.conf"#,
    ),
    (
        "ticks",
        "unparsable",
        r#"The string [%s] cannot be parsed into a numerical quantity."#,
    ),
    (
        "track",
        "bad_type",
        r#"Track type [%s] is not a valid type. Choose one of [%s]. The offending track was

 %s"#,
    ),
    (
        "track",
        "division",
        r#"Cannot divide 0-sized chromosome region [%d,%d] for ticks [%s]."#,
    ),
    (
        "track",
        "duplicate_names",
        r#"Multiple track blocks with name [%s] are defined. This is not supported."#,
    ),
    (
        "track",
        "max_number",
        r#"You have asked to draw [%d] data points in a [%s] track from file

 %s

but the maximum is currently set at [%d]. To increase this number change max_points_per_track in etc/housekeeping.conf. Keep in mind that drawing that many data points may create an image that is too busy and uninterpretable."#,
    ),
    (
        "track",
        "min_larger_than_max",
        r#"Plot min value [%f] is larger than max [%f]"#,
    ),
    (
        "track",
        "no_file",
        r#"You must specify a file for a track. The offending track had type [%s] and id [%s]

 %s"#,
    ),
    (
        "track",
        "no_type",
        r#"You must specify a type for a track. Choose one of [%s]. The offending track id [%s] was

 %s"#,
    ),
    (
        "track",
        "start_larger_than_end",
        r#"Input data line in file [%s] for track type [%s] has start position [%s] greater than end position [%s]."#,
    ),
    (
        "track",
        "too_many_axes",
        r#"You asked for an axis with spacing [%s]. This would result in a very large number [%d] of axes. Is this what you want?"#,
    ),
    (
        "unit",
        "conversion_fail",
        r#"Unable to convert a value [%s] from one unit [%s] to another [%s]. The following from->to combinations were expected: %s"#,
    ),
    (
        "warning",
        "data_range_exceeded",
        r#"Data point of type [%s] [%s] extended past end of ideogram [%s %s]. This data point will be [%s]."#,
    ),
    ("warning", "general", r#"%s"#),
    (
        "warning",
        "paranoid",
        r#"Circos produced a warning and quit because you are running it in paranoid mode. The warning does not nececessarily mean that something is wrong - Circos was likely trying to guess a parameter or massage data to fit the figure.
To change this setting, use -noparanoid flag or change the 'paranoid' parameter in etc/housekeeping.conf to 'paranoid=no'."#,
    ),
    (
        "warning",
        "track_has_no_file",
        r#"Track id [%s] of type [%s] has no file definition. This is alright if you're using the track for side-effects like axes and backgrounds."#,
    ),
    (
        "warning",
        "track_has_no_type",
        r#"Track id [%s] has no type definition. This is alright if you're using the track for side-effects like axes and backgrounds."#,
    ),
];
