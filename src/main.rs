//! Command line program with the options of upstream `bin/circos`.
use circos_rs::{CIRCOS_VERSION, CIRCOS_VERSION_DATE, Output, RunOptions, run_with_options};
use std::path::Path;
use std::process::ExitCode;
use std::time::Instant;

const USAGE: &str = "\
Usage:
  # without -conf, circos.conf is searched for in and around the current directory
  circos-rs

  # use specific configuration file
  circos-rs -conf circos.conf

  # detailed debugging for code components
  circos-rs -debug_group GROUP1,[GROUP2,...]

  # full debugging
  circos-rs -debug_group _all

  # absolutely no reporting
  circos-rs ... [-silent]

  # configuration dump of a block (or block tree) or
  # any parameters that match REGEXP (optional)
  circos-rs -cdump [BLOCK1/[BLOCK2/...]]{:REGEXP}

  # override configuration parameters
  circos-rs -param image/radius=2000p -param ideogram/show=no

Options (names can be shortened to an unambiguous prefix; - and -- are equivalent):
  -configfile FILE              configuration file
  -outputdir DIR, -dir DIR      directory of the output files
  -outputfile FILE, -file FILE  name of the output files
  -png, -nopng                  toggle PNG output
  -svg, -nosvg                  toggle SVG output
  -param PATH/NAME=VALUE        override a configuration parameter; can be repeated
  -show_ticks, -noshow_ticks    override the display of ticks
  -show_tick_labels, -noshow_tick_labels
                                override the display of tick labels
  -randomcolor [COLOR,...]      randomize all colors except those listed
  -cdump [PATH][:REGEXP]        print the configuration and exit
  -debug                        basic debugging output
  -debug_group [+-]GROUP,...    debugging output for specific groups; without groups, list them
  -silent                       no reporting
  -paranoid, -noparanoid        treat warnings as errors, or not
  -warnings, -nowarnings        display warnings, or not
  -fakeerror [CATEGORY][,ID]    show an error message, or list them
  -version                      show the version
  -help, -man                   show this text
";

/// Value taken by an option, in the notation of Perl's Getopt::Long.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    /// no value
    Flag,
    /// `!`: can be negated with the prefix `no` or `no-`
    Toggle,
    /// `+`: counts
    Count,
    /// `=s`
    Str,
    /// `:s`
    OptStr,
}

const SPEC: &[(&str, Kind)] = &[
    ("configfile", Kind::Str),
    ("param", Kind::Str),
    ("cdump", Kind::OptStr),
    ("dir", Kind::Str),
    ("file", Kind::Str),
    ("outputdir", Kind::Str),
    ("outputfile", Kind::Str),
    ("png", Kind::Toggle),
    ("svg", Kind::Toggle),
    ("imagemap", Kind::Flag),
    ("color_cache_rebuild", Kind::Flag),
    ("color_cache_static", Kind::Flag),
    ("randomcolor", Kind::OptStr),
    ("wmmn", Kind::OptStr),
    ("help", Kind::Flag),
    ("man", Kind::Flag),
    ("silent", Kind::Flag),
    ("paranoid", Kind::Toggle),
    ("warnings", Kind::Toggle),
    ("fakeerror", Kind::OptStr),
    ("debug", Kind::Count),
    ("debug_group", Kind::OptStr),
    ("version", Kind::Flag),
    ("time", Kind::Flag),
    ("timer", Kind::Flag),
    ("timers", Kind::Flag),
    ("show_ticks", Kind::Toggle),
    ("show_tick_labels", Kind::Toggle),
];

/// Remove `--` or `-`, as the pattern `(--|-)` does.
fn strip_prefix(arg: &str) -> Option<&str> {
    arg.strip_prefix("--").or_else(|| arg.strip_prefix('-'))
}

/// Parse options like Getopt::Long with the settings of upstream (`posix_default`,
/// `auto_abbrev`): `--opt=value` needs two dashes, case is ignored, and the first argument that
/// is not an option ends the options, which is an error here. Returns (name, value) in the order
/// given; only `param` can occur more than once.
fn parse_args(args: &[String]) -> Result<Vec<(String, String)>, String> {
    // (name on the command line, option, negated)
    let mut names: Vec<(String, &str, Kind, bool)> = Vec::new();
    for &(name, kind) in SPEC {
        names.push((name.into(), name, kind, false));
        if kind == Kind::Toggle {
            names.push((format!("no{name}"), name, kind, true));
            names.push((format!("no-{name}"), name, kind, true));
        }
    }
    let mut out: Vec<(String, String)> = Vec::new();
    let mut args = args.iter().peekable();
    while let Some(arg) = args.next() {
        if arg == "--" {
            break;
        }
        let Some(mut opt) = strip_prefix(arg).filter(|o| !o.is_empty()) else {
            return Err(format!("unexpected argument [{arg}]"));
        };
        let mut attached = None;
        if arg.starts_with("--")
            && let Some(i) = opt.char_indices().skip(1).find(|c| c.1 == '=')
        {
            (opt, attached) = (&opt[..i.0], Some(&opt[i.0 + 1..]));
        }
        let lc = opt.to_lowercase();
        let hits: Vec<_> = names.iter().filter(|n| n.0.starts_with(&lc)).collect();
        let hit = match hits.iter().find(|n| n.0 == lc).or(hits.first()) {
            None => return Err(format!("unknown option [{arg}]")),
            Some(h) if hits.len() > 1 && h.0 != lc => {
                let all: Vec<&str> = hits.iter().map(|n| n.0.as_str()).collect();
                return Err(format!("option [{arg}] is ambiguous ({})", all.join(", ")));
            }
            Some(h) => h,
        };
        let &(_, name, kind, negated) = *hit;
        let value = match kind {
            Kind::Flag | Kind::Toggle | Kind::Count => {
                if attached.is_some() {
                    return Err(format!("option [{name}] does not take an argument"));
                }
                if kind == Kind::Count {
                    let n = out.iter().find(|o| o.0 == name).map_or("0", |o| &o.1);
                    (n.parse::<u32>().unwrap_or(0).saturating_add(1)).to_string()
                } else {
                    if negated { "0" } else { "1" }.to_string()
                }
            }
            Kind::Str => match attached {
                Some(v) => Some(v.to_string()).filter(|v| !v.is_empty()),
                None => args.next().cloned(),
            }
            .ok_or_else(|| format!("option [{name}] requires an argument"))?,
            Kind::OptStr => match attached {
                Some(v) => v.to_string(),
                None => args
                    .next_if(|a| *a == "-" || strip_prefix(a).is_none())
                    .cloned()
                    .unwrap_or_default(),
            },
        };
        match out.iter_mut().find(|o| o.0 == name) {
            Some(o) if name != "param" => o.1 = value,
            _ => out.push((name.to_string(), value)),
        }
    }
    match args.next() {
        Some(a) => Err(format!("unexpected argument [{a}]")),
        None => Ok(out),
    }
}

/// Write `data`, with the message upstream gives if this fails.
fn write_file(path: &Path, what: &str, data: &[u8]) -> Result<(), String> {
    let dir = path
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    if !dir.is_dir() {
        return Err(format!(
            "Cannot find the directory [{}] for writing {what}.",
            dir.display()
        ));
    }
    std::fs::write(path, data).map_err(|e| {
        format!(
            "Cannot open file [{}] for writing {what}. Make sure that the directory for this file exists (Circos will not create directories) and is writeable. (error {e})",
            path.display()
        )
    })
}

fn write_output(out: &Output, start: Instant) -> Result<(), String> {
    let write = |path: &Path, what: &str, title: &str, data: &[u8]| {
        write_file(path, what, data)?;
        if out.report_files {
            print_line(&format!(
                "debuggroup output {:.2}s created {title} {} ({} kb)",
                start.elapsed().as_secs_f64(),
                path.display(),
                (data.len() + 500) / 1000
            ));
        }
        Ok::<(), String>(())
    };
    if let (Some(p), Some(map)) = (&out.map_path, &out.map) {
        write(p, "HTML map file", "HTML image map at", map.as_bytes())?;
    }
    if let Some(p) = &out.svg_path {
        write(p, "SVG image file", "SVG image", out.svg.as_bytes())?;
    }
    if let Some(p) = &out.png_path {
        let png = out.render_png().map_err(|e| e.to_string())?;
        write(p, "PNG file", "PNG image", &png)?;
    }
    Ok(())
}

/// `println!` that tolerates a closed pipe.
fn print_line(s: &str) {
    use std::io::Write;
    let _ = writeln!(std::io::stdout(), "{s}");
}

fn real_main() -> Result<(), String> {
    let start = Instant::now();
    let args = std::env::args_os()
        .skip(1)
        .map(|a| {
            a.into_string()
                .map_err(|a| format!("argument [{}] is not valid UTF-8", a.display()))
        })
        .collect::<Result<Vec<String>, String>>()?;
    let mut opts = parse_args(&args).map_err(|e| {
        format!("Some of the command-line options you provided are either unknown or ambiguous: {e}.\nUse -help for a list of options.")
    })?;
    let has = |name: &str| opts.iter().any(|o| o.0 == name);
    if has("help") || has("man") {
        print_line(USAGE.trim_end());
        return Ok(());
    }
    if has("version") {
        print_line(&format!(
            "circos-rs {} | circos v {CIRCOS_VERSION} | {CIRCOS_VERSION_DATE}",
            env!("CARGO_PKG_VERSION")
        ));
        return Ok(());
    }

    let mut options = RunOptions {
        echo: true,
        check_output_dir: true,
        ..Default::default()
    };
    let mut configfile = None;
    for (name, value) in opts.drain(..) {
        match name.as_str() {
            "configfile" => configfile = Some(value),
            "param" => {
                let (k, v) = value.split_once('=').ok_or_else(|| {
                    format!("The argument of -param must have the form PATH/NAME=VALUE, but it is [{value}].")
                })?;
                options.params.push((k.into(), v.into()));
            }
            _ => options.options.push((name, value)),
        }
    }
    let out = run_with_options(configfile.as_deref().map(Path::new), &options)
        .map_err(|e| e.to_string())?;
    if let Some(dump) = &out.config_dump {
        print_line(dump.trim_end());
        return Ok(());
    }
    write_output(&out, start)
}

fn main() -> ExitCode {
    match real_main() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("*** CIRCOS ERROR ***\n{e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Same notation as the expected output: sorted `name=value`, or `err`.
    fn parse(line: &str) -> String {
        let args: Vec<String> = line
            .split('|')
            .filter(|_| !line.is_empty())
            .map(String::from)
            .collect();
        match parse_args(&args) {
            Err(_) => "err".into(),
            Ok(o) => {
                let mut m = std::collections::BTreeMap::<String, Vec<String>>::new();
                for (k, v) in o {
                    m.entry(k).or_default().push(v);
                }
                m.iter()
                    .map(|(k, v)| format!("{k}={}", v.join(";")))
                    .collect::<Vec<_>>()
                    .join("|")
            }
        }
    }

    #[test]
    fn options_parse_like_getopt_long() {
        // Generated with Getopt::Long 2.52 and the option list of bin/circos.
        for line in include_str!("../tests/data/getopt.txt").lines() {
            let (args, expected) = line.split_once(" => ").unwrap();
            assert_eq!(parse(args), expected, "{args}");
        }
    }
}
