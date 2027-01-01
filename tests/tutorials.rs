//! Compare complete images with those drawn by Circos 0.69-10 (`tests/data/expected`, made with
//! `circos -conf X.conf` in `tests/data`; map.html with `png* = yes` and the radius of circles
//! corrected).
use circos_rs::{Output, RunOptions, run_with_options};
use regex::Regex;
use std::path::{Path, PathBuf};

const CONFS: [&str; 3] = ["tracks", "links", "map"];

fn data(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data")
        .join(name)
}
fn expected(name: &str) -> String {
    std::fs::read_to_string(data("expected").join(name)).unwrap()
}
fn draw(conf: &str) -> Output {
    let options = RunOptions {
        silent: true,
        ..Default::default()
    };
    run_with_options(Some(&data(&format!("{conf}.conf"))), &options).unwrap()
}

/// Put the attributes of each element and the lines of `<defs>`, whose order is random
/// upstream, in a fixed order.
fn normalize(svg: &str) -> Vec<String> {
    let attr = Regex::new(r#"[\w:-]+=(?:"[^"]*"|'[^']*')"#).unwrap();
    let tag = Regex::new(r"<\w[^>]*>").unwrap();
    let mut lines: Vec<String> = svg
        .lines()
        .map(|line| {
            tag.replace_all(line, |t: &regex::Captures| {
                let mut attrs: Vec<&str> = attr.find_iter(&t[0]).map(|m| m.as_str()).collect();
                attrs.sort_unstable();
                let mut sorted = attrs.into_iter();
                attr.replace_all(&t[0], |_: &regex::Captures| sorted.next().unwrap())
                    .into_owned()
            })
            .into_owned()
        })
        .collect();
    let find = |s: &str| lines.iter().position(|l| l == s);
    if let (Some(a), Some(b)) = (find("<defs>"), find("</defs>")) {
        lines[a + 1..b].sort_unstable();
    }
    lines
}

/// Upstream writes the transparency of `red_aN` as opacity, a solid slice below each slice with
/// a pattern, patterns without background, a fill for slices of zero width, and a wrong identifier for the pattern
/// `checker-sparse` (see UPSTREAM_BUGS.md).
fn correct_bugs(svg: &str) -> String {
    let inverted = Regex::new(r"(stroke|fill)-opacity:( ?)(0\.\d+)").unwrap();
    let svg = inverted.replace_all(svg, |c: &regex::Captures| {
        let opacity = 1.0 - c[3].parse::<f64>().unwrap();
        format!("{}-opacity:{}{opacity:.*}", &c[1], &c[2], c[3].len() - 2)
    });
    let zero_width = Regex::new(r#"(<path d="M \S+ A\S+ 0\.00 [01],1 \S+" [^>]*)fill:rgb[^;]*;"#);
    let svg = zero_width.unwrap().replace_all(&svg, "${1}fill:none;");
    let sparse = Regex::new(r#"id="checker"([^>]*><line[^>]*stroke-width:2")"#).unwrap();
    let svg = sparse.replace_all(&svg, r#"id="checker-sparse"$1"#);
    // The gaps have the color of the image background
    let background = Regex::new(r#"<rect x="0" y="0" [^>]*style="fill:([^;]*);"/>"#).unwrap();
    let gaps = background
        .captures(&svg)
        .map_or("rgb(255,255,255)".into(), |c| c[1].to_string());
    let pattern = Regex::new(r#"(<pattern [^>]*>)"#).unwrap();
    let rect = format!(r#"$1<rect width="10" height="10" style="fill:{gaps}" />"#);
    let svg = pattern.replace_all(&svg, rect.as_str());
    let below = Regex::new(r"<path [^>]*/>(<path [^>]*fill:url)").unwrap();
    below
        .replace_all(&svg, "$1")
        .replace("; opacity: ", "; fill-opacity: ")
}

fn assert_same(name: &str, svg: &str) {
    let old = correct_bugs(&expected(&format!("{name}.svg")));
    let (new, old) = (normalize(svg), normalize(&old));
    for (i, (n, o)) in new.iter().zip(&old).enumerate() {
        assert_eq!(n, o, "{name}.svg line {}", i + 1);
    }
    assert_eq!(new.len(), old.len(), "{name}.svg: number of lines");
}

#[test]
fn tracks() {
    assert_same("tracks", &draw("tracks").svg);
}

#[test]
fn links() {
    assert_same("links", &draw("links").svg);
}

#[test]
fn image_map() {
    let out = draw("map");
    assert_same("map", &out.svg);
    assert_eq!(out.map.as_deref(), Some(expected("map.html").as_str()));
    let png = out.render_png().unwrap();
    assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
    // Width and height in the IHDR chunk.
    assert_eq!(&png[16..24], [0, 0, 1, 144, 0, 0, 1, 144]);
}

#[test]
fn concurrent_runs_are_independent() {
    std::thread::scope(|s| {
        for name in CONFS.iter().chain(&CONFS) {
            s.spawn(move || assert_same(name, &draw(name).svg));
        }
    });
}

#[test]
fn files_in_memory() {
    let mut options = RunOptions {
        silent: true,
        ..Default::default()
    };
    for f in [
        "map.conf",
        "common.conf",
        "karyotype.txt",
        "links2.txt",
        "value.txt",
    ] {
        let body = std::fs::read(data(f)).unwrap();
        options.files.insert(f.into(), body);
    }
    let out = run_with_options(Some(Path::new("map.conf")), &options).unwrap();
    assert_same("map", &out.svg);
}

#[test]
fn fonts_with_the_same_name() {
    let draw = |a: &str, b: &str| {
        let label = |font: &str, r: &str| {
            format!(
                "<plot>\ntype=text\nfile=t.txt\nlabel_size=14p\nlabel_font={font}\n{r}\n</plot>\n"
            )
        };
        let conf = format!(
            "karyotype=k.txt\n<fonts>\nfa=fonts/modern/cmuntt.ttf,{a}\nfb=fonts/modern/cmunbx.otf,{b}\n\
             </fonts>\n<plots>\n{}{}</plots>\n<ideogram>\n<spacing>\ndefault=0r\n</spacing>\n\
             radius=0.9r\nthickness=5p\nfill=yes\n</ideogram>\n<image>\n<<include etc/image.conf>>\n\
             radius*=400p\n</image>\n<<include etc/colors_fonts_patterns.conf>>\n\
             <<include etc/housekeeping.conf>>\n",
            label("fa", "r0=0.7r\nr1=1r"),
            label("fb", "r0=0.3r\nr1=0.6r"),
        );
        let mut options = RunOptions {
            silent: true,
            ..Default::default()
        };
        for (name, body) in [
            ("t.conf", conf.as_str()),
            ("k.txt", "chr - a a 0 100 blue\n"),
            ("t.txt", "a 10 10 one\na 60 60 two_{3}\n"),
        ] {
            options.files.insert(name.into(), body.into());
        }
        run_with_options(Some(Path::new("t.conf")), &options).unwrap()
    };
    let same = draw("A & B", "A & B");
    assert_eq!(same.svg.matches(r#"font-family="A &amp; B""#).count(), 4);
    let expected = draw("One", "Two").render_png().unwrap();
    assert!(same.render_png().unwrap() == expected);
    assert!(draw("One", "One").render_png().unwrap() == expected);
    assert!(draw("Two", "monospace").render_png().unwrap() == expected);
}

/// SVG of a configuration with one chromosome `a` of 100 bases and the data file `d.txt`.
fn draw_text(body: &str) -> Output {
    let conf = format!(
        "karyotype=k.txt\nchromosomes_units=1\n<ideogram>\n<spacing>\ndefault=0r\n</spacing>\n\
         radius=0.8r\nthickness=5p\nfill=no\n</ideogram>\n<image>\n<<include etc/image.conf>>\n\
         radius*=200p\n</image>\n<<include etc/colors_fonts_patterns.conf>>\n\
         <<include etc/housekeeping.conf>>\n{body}"
    );
    let mut options = RunOptions {
        silent: true,
        ..Default::default()
    };
    for (name, body) in [
        ("t.conf", conf.as_str()),
        ("k.txt", "chr - a a 0 100 blue\n"),
        ("d.txt", "a 10 20 1\na 60 70 2\n"),
        (
            "l.txt",
            "a 5 5 TGF&beta;1\na 20 20 x&#945;y\na 35 35 A&amp;B\na 50 50 p.R&gt;H\na 65 65 &nosuch;\na 80 80 a&\n",
        ),
    ] {
        options.files.insert(name.into(), body.into());
    }
    run_with_options(Some(Path::new("t.conf")), &options).unwrap()
}

#[test]
fn colors_of_scatter_glyphs() {
    for glyph in ["circle", "square"] {
        let count = |colors: &str| {
            let body = format!(
                "<plots>\n<plot>\ntype=scatter\nfile=d.txt\nglyph={glyph}\n{colors}\n</plot>\n</plots>\n"
            );
            draw_text(&body).svg.matches("fill:rgb(1,2,3)").count()
        };
        assert_eq!(count("fill_color=1,2,3"), 2, "{glyph}");
        assert_eq!(count("color=1,2,3"), 2, "{glyph}");
        assert_eq!(count("color=red\nfill_color=1,2,3"), 2, "{glyph}");
        assert_eq!(count("color=010203,000000\nmin=0\nmax=4"), 1, "{glyph}");
    }
    // The own color of a track is used before a fill color of all tracks.
    let count = |all: &str, own: &str| {
        let body = format!(
            "<plots>\n{all}\n<plot>\ntype=scatter\nfile=d.txt\nglyph=circle\nmin=0\nmax=4\n{own}\n</plot>\n</plots>\n"
        );
        draw_text(&body).svg.matches("fill:rgb(1,2,3)").count()
    };
    assert_eq!(count("fill_color=grey", "color=1,2,3"), 2);
    assert_eq!(count("fill_color=1,2,3", ""), 2);
    assert_eq!(count("fill_color=1,2,3\ncolor=red", ""), 2);
    assert_eq!(count("color=red", "fill_color=010203,000000"), 1);
    assert_eq!(count("", "color=1,2,3\nfill_color=none"), 2);
}

#[test]
fn color_mapping_boundaries_move_the_colors() {
    for (kind, rest) in [("heatmap", ""), ("scatter", "glyph=circle"), ("tile", "")] {
        let count = |boundaries: &str| {
            let body = format!(
                "<plots>\n<plot>\ntype={kind}\nfile=d.txt\nmin=0\nmax=4\nr0=0.5r\nr1=0.9r\n\
                 color=010203,000000\n{rest}\n{boundaries}\n</plot>\n</plots>\n"
            );
            draw_text(&body).svg.matches("fill:rgb(1,2,3)").count()
        };
        // The values are 1 and 2; normally the second color starts at 2
        assert_eq!(count(""), 1, "{kind}");
        assert_eq!(count("color_mapping_boundaries=3.5:1"), 2, "{kind}");
    }
}

#[test]
fn tiles_have_patterns() {
    let svg = |pattern: &str| {
        let body = format!(
            "<plots>\n<plot>\ntype=tile\nfile=d.txt\nmin=0\nmax=4\nr0=0.5r\nr1=0.9r\ncolor=red\n\
             {pattern}\n</plot>\n</plots>\n"
        );
        draw_text(&body).svg
    };
    assert_eq!(svg("").matches("fill:url(").count(), 0);
    assert_eq!(svg("pattern=hline").matches("fill:url(").count(), 2);
    // By value, as for heatmaps
    assert_eq!(svg("pattern=solid,hline").matches("fill:url(").count(), 1);
}

#[test]
fn tick_blocks_with_the_same_spacing() {
    let tick = |rest: &str| {
        format!("<tick>\nspacing=10u\nchromosomes_display_default=no\n{rest}\n</tick>\n")
    };
    let out = draw_text(&format!(
        "show_ticks=yes\n<ticks>\nradius=1r\ncolor=black\n{}{}</ticks>\n",
        tick("chromosomes=b\nsize=5p\nthickness=1p"),
        tick("chromosomes=a\nsize=9p\nthickness=4p"),
    ));
    assert_eq!(out.svg.matches("stroke-width:4.0").count(), 11);
}

#[test]
fn unusual_tick_positions_do_not_panic() {
    let positions: Vec<String> = (1..30).rev().map(|i| i.to_string()).collect();
    for i in 0..positions.len() {
        let mut p = positions.clone();
        p[i] = "nan".into();
        draw_text(&format!(
            "show_ticks=yes\n<ticks>\nradius=1r\ncolor=black\n<tick>\nsize=5p\nthickness=1p\n\
             position={}\n</tick>\n</ticks>\n",
            p.join(",")
        ));
    }
}

#[test]
fn rules_can_have_long_chains() {
    let chain = |f: &dyn Fn(usize) -> String| (3..500).map(f).collect::<String>();
    for value in [
        chain(&|i| format!("var(value)=={i} ? 'red' : ")) + "'10,20,30'",
        "if (var(value)==0) {'red'} ".to_string()
            + &chain(&|i| format!("elsif (var(value)=={i}) {{'red'}} "))
            + "else {'10,20,30'}",
    ] {
        let body = format!(
            "<plots>\n<plot>\ntype=scatter\nfile=d.txt\n<rules>\n<rule>\ncondition=1\n\
             fill_color=eval({value})\n</rule>\n</rules>\n</plot>\n</plots>\n"
        );
        let svg = draw_text(&body).svg;
        assert_eq!(svg.matches("fill:rgb(10,20,30)").count(), 2);
    }
}

#[test]
fn patterns_are_opaque() {
    let draw = |pattern: &str| {
        let plot = |rest: &str| {
            format!(
                "<plot>\ntype=heatmap\nfile=d.txt\nr0=0.5r\nr1=0.9r\ncolor=red\n{rest}\n</plot>\n"
            )
        };
        let body = plot("z=1") + &plot(&format!("z=5\n{pattern}"));
        draw_text(&format!("<plots>\n{body}</plots>\n"))
            .render_png()
            .unwrap()
    };
    let solid = draw("");
    for pattern in ["hline", "vline-sparse", "checker", "checker-sparse", "dot"] {
        assert!(draw(&format!("pattern={pattern}")) != solid, "{pattern}");
    }
}

#[test]
fn colors_of_patterns() {
    let svg = |color: &str, background: &str| {
        let conf = format!(
            "<plots>\n<plot>\ntype=histogram\nfile=d.txt\nfill_color={color}\npattern=hline\n</plot>\n\
             </plots>\n<image>\nbackground*={background}\n</image>\n"
        );
        draw_text(&conf).svg
    };
    let gaps = |s: &str| format!(r#"<rect width="10" height="10" style="fill:rgb({s})" />"#);
    let map = svg("black:red,white:yellow", "white");
    assert!(map.contains(&gaps("255,244,80")), "{map}");
    assert!(map.contains("stroke:rgb(251,106,74);stroke-width:5"));
    let dark = svg("red", "black");
    assert!(dark.contains(&gaps("0,0,0")) && !dark.contains(&gaps("255,255,255")));
    assert!(svg("red", "transparent").contains(&gaps("255,255,255")));
}

#[test]
fn entities_in_labels() {
    let out = draw_text(
        "<plots>\n<plot>\ntype=text\nfile=l.txt\nlabel_size=10p\nr0=0.3r\nr1=0.9r\n</plot>\n</plots>\n",
    );
    for label in [
        "TGF\u{3b2}1",
        "x\u{3b1}y",
        "A&amp;B",
        "p.R>H",
        "&amp;nosuch;",
        "a&amp;",
    ] {
        assert!(out.svg.contains(&format!(">{label}</text>")), "{label}");
    }
}

#[test]
fn transparent_elements_are_not_visible() {
    let plot = |rest: &str| {
        format!(
            "<plots>\n<plot>\ntype=histogram\nfile=d.txt\nextend_bin=no\n{rest}\n</plot>\n</plots>\n"
        )
    };
    let empty = draw_text("").render_png().unwrap();
    for color in ["transparent", "nothing"] {
        for pattern in ["", "pattern=hline"] {
            let body = plot(&format!("color={color}\nfill_color={color}\n{pattern}"));
            let out = draw_text(&format!("<colors>\nnothing=transparent\n</colors>\n{body}"));
            assert!(out.render_png().unwrap() == empty, "{color} {pattern}");
        }
    }
    let out = draw_text(
        "<colors>\nnothing=transparent\n</colors>\n<image>\nbackground*=nothing\n</image>\n",
    );
    assert!(out.svg.contains(r#"height="400px" style="fill:none;""#));
}

#[test]
fn errors_are_returned() {
    let conf = data("no_such.conf");
    assert!(run_with_options(Some(&conf), &RunOptions::default()).is_err());
    let options = RunOptions {
        params: vec![("karyotype".into(), "no_such.txt".into())],
        ..Default::default()
    };
    assert!(run_with_options(Some(&data("map.conf")), &options).is_err());
}

#[cfg(feature = "cli")]
mod cli {
    use super::*;
    use std::process::Command;

    fn circos(args: &[&str]) -> std::process::Output {
        Command::new(env!("CARGO_BIN_EXE_circos-rs"))
            .current_dir(data(""))
            .args(args)
            .output()
            .unwrap()
    }

    #[test]
    fn writes_the_files() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path().to_str().unwrap();
        let r = circos(&["-conf", "map.conf", "-outputdir", d, "-outputfile", "x.png"]);
        let err = String::from_utf8_lossy(&r.stderr);
        assert!(r.status.success(), "{err}");
        let stdout = String::from_utf8_lossy(&r.stdout);
        assert!(stdout.contains("created SVG image"), "{stdout}");
        let svg = std::fs::read_to_string(dir.path().join("x.svg")).unwrap();
        assert_same("map", &svg);
        assert!(dir.path().join("x.png").exists());
        let map = std::fs::read_to_string(dir.path().join("map.html")).unwrap();
        assert_eq!(map, expected("map.html"));
    }

    #[test]
    fn switches() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path().to_str().unwrap();
        let r = circos(&["-conf", "map.conf", "-silent", "-nopng", "-dir", d]);
        assert!(r.status.success());
        assert!(r.stdout.is_empty());
        assert!(dir.path().join("map.svg").exists());
        assert!(!dir.path().join("map.png").exists());
    }

    #[test]
    fn failures_have_a_message_and_a_status() {
        for args in [
            &["-conf", "no_such.conf"][..],
            &["-bogus"],
            &["-conf", "map.conf", "-outputdir", "/no/such/dir"],
        ] {
            let r = circos(args);
            assert_eq!(r.status.code(), Some(1), "{args:?}");
            assert!(!r.stderr.is_empty());
        }
        let r = circos(&["-version"]);
        assert!(r.status.success());
        assert!(String::from_utf8_lossy(&r.stdout).contains("0.69-10"));
    }
}
