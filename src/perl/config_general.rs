//! The subset of `Config::General` selected by the options in `loadconfiguration`:
//! `-SplitPolicy equalsign -AllowMultiOptions -LowerCaseNames -IncludeAgain -AutoTrue`,
//! without C comments, globs or directory includes.
use super::V;
use regex::Regex;
use smol_str::SmolStr;
use std::sync::LazyLock;

/// Access to files: returns (resolved path, contents) for a file name or `None` if missing.
pub(crate) type Open<'a> = &'a dyn Fn(&str) -> Option<(String, Vec<u8>)>;

// Upstream recurses until memory runs out on cyclic includes.
const MAX_INCLUDE_DEPTH: usize = 64;
const MAX_INCLUDED_FILES: usize = 10_000;
const MAX_TOTAL_BYTES: usize = 256 << 20;
/// Also bounds the recursion of everything that walks the configuration tree.
const MAX_BLOCK_DEPTH: usize = 100;

/// Parse the config file `name` (`-ConfigFile`), resolving `<<include>>`s through `open`.
/// Returns the root hash, or an error message.
pub(crate) fn parse(name: &str, open: Open<'_>) -> Result<V, String> {
    let mut r = Reader {
        open,
        content: Vec::new(),
        stack: Vec::new(),
        files: 0,
        bytes: 0,
    };
    r.open_file(name)?;
    let root = V::hash();
    parse_content(&root, &r.content, 1)?;
    Ok(root)
}

/// Perl `\s` on byte strings.
fn is_space(c: char) -> bool {
    matches!(c, '\t'..='\r' | ' ')
}
fn trim(s: &str) -> &str {
    s.trim_matches(is_space)
}

/// An entry of the preprocessed content stack.
enum Line {
    Text(String),
    /// Here-document: option name and value.
    Here(String, String),
}

struct Reader<'a> {
    open: Open<'a>,
    content: Vec<Line>,
    /// Files being read, outermost first.
    stack: Vec<String>,
    files: usize,
    bytes: usize,
}

impl Reader<'_> {
    /// `_open`
    fn open_file(&mut self, name: &str) -> Result<(), String> {
        let Some((path, bytes)) = (self.open)(name) else {
            return Err(format!(
                "Config::General: The file \"{name}\" does not exist within ConfigPath!"
            ));
        };
        self.files += 1;
        self.bytes = self.bytes.saturating_add(bytes.len());
        if self.stack.contains(&path) {
            return Err(format!(
                "Config::General: The file \"{path}\" includes itself ({} -> {path})!",
                self.stack.join(" -> ")
            ));
        }
        if self.stack.len() >= MAX_INCLUDE_DEPTH
            || self.files > MAX_INCLUDED_FILES
            || self.bytes > MAX_TOTAL_BYTES
        {
            return Err(format!(
                "Config::General: Too many nested or repeated includes at file \"{path}\"!"
            ));
        }
        let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
        let text = match std::str::from_utf8(bytes) {
            Ok(s) => s.to_string(),
            // Not UTF-8: every byte is a Latin-1 character, as for Perl.
            Err(_) => bytes.iter().map(|&b| char::from(b)).collect(),
        };
        self.stack.push(path);
        self.read(&text)?;
        self.stack.pop();
        Ok(())
    }

    /// `_read`: strip comments, join continued lines, collect here-documents, expand includes.
    fn read(&mut self, text: &str) -> Result<(), String> {
        static HERE: LazyLock<Option<Regex>> = LazyLock::new(|| {
            Regex::new(r"^[\t-\r ]*(.+?)[\t-\r ]*=[\t-\r ]*<<[\t-\r ]*(.+?)[\t-\r ]*$").ok()
        });
        static INCLUDE: LazyLock<Option<Regex>> =
            LazyLock::new(|| Regex::new(r"(?i)^[\t-\r ]*<<include[\t-\r ]+(.+?)>>[\t-\r ]*$").ok());
        let mut longline = String::new();
        // (option, end marker, lines)
        let mut here: Option<(String, String, Vec<&str>)> = None;

        for line in text.split_terminator('\n') {
            if let Some((name, end, mut doc)) = here.take() {
                let rest = line.trim_start_matches(is_space);
                let closes = rest
                    .strip_prefix(end.as_str())
                    .is_some_and(|r| trim(r).is_empty());
                if closes {
                    // The indentation of the end marker is removed from every line.
                    let indent = &line[..line.len() - rest.len()];
                    for l in &mut doc {
                        *l = l.strip_prefix(indent).unwrap_or(l);
                    }
                    let value = trim(&doc.join("\n")).to_string();
                    self.content.push(Line::Here(name, value));
                } else {
                    doc.push(line);
                    here = Some((name, end, doc));
                }
                continue;
            }

            let line = strip_comment(line);

            if let Some(l) = line.strip_suffix('\\').filter(|l| !l.ends_with('\\')) {
                longline.push_str(l.trim_start_matches(is_space));
                continue;
            }

            if let Some((start, end)) = explicit_empty_block(line) {
                self.content.push(Line::Text(start));
                self.content.push(Line::Text(end));
                continue;
            }

            if line.contains("<<")
                && let Some(c) = HERE.as_ref().and_then(|r| r.captures(line))
            {
                here = Some((c[1].to_string(), c[2].to_string(), Vec::new()));
                continue;
            }

            if !longline.is_empty() {
                longline.push_str(line.trim_start_matches(is_space));
                self.content.push(Line::Text(std::mem::take(&mut longline)));
                continue;
            }
            if trim(line).is_empty() {
                continue;
            }
            if line.contains("<<")
                && let Some(c) = INCLUDE.as_ref().and_then(|r| r.captures(line))
            {
                self.open_file(unquote_file(&c[1]))?;
            } else {
                self.content.push(Line::Text(line.to_string()));
            }
        }
        if let Some((name, end, _)) = here {
            return Err(format!(
                "Config::General: Here-document of option \"{name}\" has no end marker \"{end}\"!"
            ));
        }
        // Continuation on the last line of the file.
        if !longline.is_empty() {
            self.content.push(Line::Text(longline));
        }
        Ok(())
    }
}

/// `s/(?<!\\)#.*$//`
fn strip_comment(line: &str) -> &str {
    let b = line.as_bytes();
    let pos = (0..b.len()).find(|&i| b[i] == b'#' && (i == 0 || b[i - 1] != b'\\'));
    pos.map_or(line, |i| &line[..i])
}

/// Quoted file names in `<<include "file">>`.
fn unquote_file(f: &str) -> &str {
    for q in ['"', '\''] {
        if let Some(x) = f.strip_prefix(q).and_then(|x| x.strip_suffix(q)) {
            return x;
        }
    }
    f
}

/// `<block name/>` -> (`<block name>`, `</block>`)
fn explicit_empty_block(line: &str) -> Option<(String, String)> {
    let body = line.trim_end_matches(is_space).strip_suffix("/>")?;
    let (i, _) = body.match_indices('<').find(|(i, _)| {
        let r = &body[i + 1..];
        !r.is_empty() && !r.starts_with('/')
    })?;
    let block = body[i + 1..].split(is_space).next().unwrap_or("");
    Some((format!("{body}>"), format!("</{block}>")))
}

/// The inside of `<...>`.
fn start_block(l: &str) -> Option<&str> {
    l.strip_prefix('<')?
        .strip_suffix('>')
        .filter(|b| !b.is_empty() && !b.starts_with('/'))
}
/// The inside of `</...>`.
fn end_block(l: &str) -> Option<&str> {
    l.strip_prefix("</")?
        .strip_suffix('>')
        .filter(|b| !b.is_empty())
}

/// Split the inside of `<...>` into block type and optional name; each may be quoted.
fn block_name(block: &str) -> (SmolStr, Option<SmolStr>) {
    static NAMED: LazyLock<Option<Regex>> = LazyLock::new(|| {
        Regex::new(r#"^(?:"([^"]+)"|([^\t-\r ]+))(?:[\t-\r ]+(?:"([^"]+)"|(.*)))?$"#).ok()
    });
    let normalize = |s: &str| SmolStr::new(s.trim_end_matches(is_space));
    let (mut kind, mut name) = (block, None);
    let quoted = block
        .strip_prefix('"')
        .and_then(|b| b.strip_suffix('"'))
        .filter(|b| !b.is_empty() && !b.contains('"'));
    if let Some(q) = quoted {
        kind = q;
    } else if let Some(c) = NAMED.as_ref().and_then(|r| r.captures(block)) {
        kind = c.get(1).or(c.get(2)).map_or(block, |m| m.as_str());
        name = c.get(3).or(c.get(4)).map(|m| normalize(m.as_str()));
    }
    (
        SmolStr::new(normalize(kind).to_ascii_lowercase()),
        name.filter(|n| !n.is_empty()),
    )
}

/// `_parse`: fill the hash `config` from `content`.
fn parse_content(config: &V, content: &[Line], level: usize) -> Result<(), String> {
    if level > MAX_BLOCK_DEPTH {
        return Err(format!(
            "Config::General: Blocks are nested more than {MAX_BLOCK_DEPTH} levels deep!"
        ));
    }
    // Open block: type, name, index of its first line.
    let mut block: Option<(SmolStr, Option<SmolStr>, usize)> = None;
    let mut block_level = 0usize;

    for (i, line) in content.iter().enumerate() {
        let text = match line {
            Line::Text(t) => trim(t),
            Line::Here(name, value) => {
                if block.is_none() {
                    add_option(config, name, Some(value));
                }
                continue;
            }
        };
        if let Some(b) = start_block(text) {
            if block.is_some() {
                block_level += 1;
            } else {
                let (kind, name) = block_name(b);
                block = Some((kind, name, i + 1));
            }
        } else if let Some(b) = end_block(text) {
            if block_level > 0 {
                block_level -= 1;
                continue;
            }
            let Some((kind, name, start)) = block.take() else {
                return Err(format!(
                    "Config::General: EndBlock \"</{b}>\" has no StartBlock statement (level: {level}, chunk {})!",
                    i + 1
                ));
            };
            let node = V::hash();
            let parent = block_parent(config, &kind, name.as_ref())?;
            parse_content(&node, &content[start..i], level + 1)?;
            let key = name.as_ref().unwrap_or(&kind);
            // A repeated block becomes an array.
            match parent.get(key) {
                old @ V::Arr(_) => old.push(node),
                old if parent.exists(key) => parent.set(key, vec![old, node]),
                _ => parent.set(key, node),
            }
        } else if block.is_none() {
            match text.split_once('=') {
                Some((o, v)) => add_option(
                    config,
                    o.trim_end_matches(is_space),
                    Some(v.trim_start_matches(is_space)),
                ),
                None => add_option(config, text, None),
            }
        }
    }
    if let Some((kind, _, _)) = block {
        return Err(format!(
            "Config::General: Block \"<{kind}>\" has no EndBlock statement (level: {}, chunk {})!",
            level + 1,
            content.len()
        ));
    }
    Ok(())
}

/// The hash that receives a block: `config`, or `config->{kind}` for a named block.
fn block_parent(config: &V, kind: &str, name: Option<&SmolStr>) -> Result<V, String> {
    let exists = config.exists(kind);
    let old = config.get(kind);
    let Some(name) = name else {
        if exists && !old.is_ref() {
            return Err(format!(
                "Config::General: Cannot create hashref from <{kind}> because there is\nalready a scalar option '{kind}' with value '{}'",
                old.str()
            ));
        }
        return Ok(config.clone());
    };
    if !exists {
        let h = V::hash();
        config.set(kind, h.clone());
        return Ok(h);
    }
    if old.is_arr() {
        return Err(format!(
            "Config::General: Cannot append named block <{kind} {name}> to array of scalars!\nBlock <{kind}> or scalar '{kind}' occurs more than once."
        ));
    }
    if !old.is_hash() {
        return Err(format!(
            "Config::General: Block <{kind}> already exists as scalar entry!"
        ));
    }
    Ok(old)
}

/// Insert a key/value pair; a repeated key becomes an array.
fn add_option(config: &V, option: &str, value: Option<&str>) {
    let option = option.to_ascii_lowercase();
    let value = value.map_or(V::Undef, |v| {
        parse_value(
            v.strip_prefix('"')
                .and_then(|x| x.strip_suffix('"'))
                .unwrap_or(if v == "\"" { "" } else { v }),
        )
    });
    match config.get(&option) {
        old @ V::Arr(_) => old.push(value),
        old if config.exists(&option) => config.set(&option, vec![old, value]),
        _ => config.set(&option, value),
    }
}

/// `_parse_value`: `-AutoTrue` and unescaping of `\$ \\ \" \#`.
fn parse_value(v: &str) -> V {
    let is = |list: [&str; 4]| list.iter().any(|x| v.eq_ignore_ascii_case(x));
    if is(["on", "yes", "true", "1"]) {
        return 1.0.into();
    }
    if is(["off", "no", "false", "0"]) {
        return 0.0.into();
    }
    if !v.contains('\\') {
        return v.into();
    }
    let mut out = String::with_capacity(v.len());
    let mut it = v.chars().peekable();
    while let Some(c) = it.next() {
        match it.peek() {
            Some(&n) if c == '\\' && matches!(n, '$' | '\\' | '"' | '#') => {
                out.push(n);
                it.next();
            }
            _ => out.push(c),
        }
    }
    out.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn load(files: &[(&str, &str)]) -> Result<String, String> {
        let open = |n: &str| {
            let f = files.iter().find(|f| f.0 == n)?;
            Some((n.to_string(), f.1.as_bytes().to_vec()))
        };
        parse("main", &open).map(|v| format!("{v:?}"))
    }

    #[test]
    fn values() {
        // Expected values from Config::General 2.67.
        let conf = r#"
A = YES
b = off
c = \#ff0000 # comment
d = "quoted "
e = '  single'
f = a \
   b = c \
   tail
g = a\\b\"c\$d\e
h = <<EOT
   line one # not comment
  two
   EOT
i=a=b
i = 2
j
"#;
        let want = concat!(
            r##"{"a": 1, "b": 0, "c": "#ff0000", "d": "quoted ", "e": "'  single'", "##,
            r#""f": "a b = c tail", "g": "a\\b\"c$d\\e", "h": "line one # not comment\n  two", "#,
            r#""i": ["a=b", "2"], "j": undef}"#
        );
        assert_eq!(load(&[("main", conf)]).unwrap(), want);
    }

    #[test]
    fn blocks_and_includes() {
        let main = "<<include x.conf>>\n<Plot a>\nr = 1\n</Plot>\n<plot  a >\nr=2\n</plot>\n\
                    <plot \"b c\">\n</plot>\n<z/>\n<<INCLUDE x.conf>>\n";
        let x = "<b>\n<c>\nk = v\n</c>\n</b>\n";
        assert_eq!(
            load(&[("main", main), ("x.conf", x)]).unwrap(),
            r#"{"b": [{"c": {"k": "v"}}, {"c": {"k": "v"}}], "plot": {"a": [{"r": 1}, {"r": "2"}], "b c": {}}, "z": {}}"#
        );
    }

    #[test]
    fn errors() {
        let fails = |c: &str, msg: &str| {
            let e = load(&[("main", c)]).unwrap_err();
            assert!(e.contains(msg), "{e}");
        };
        fails("<a>\nx=1\n", "no EndBlock");
        fails("</a>\n", "no StartBlock");
        fails("a=1\n<a>\n</a>", "already a scalar option");
        fails("a=1\n<a b>\n</a>", "already exists as scalar");
        fails(
            "<a>\n</a>\n<a>\n</a>\n<a b>\n</a>",
            "Cannot append named block",
        );
        fails("<<include y>>", "does not exist within ConfigPath");
        fails("<<include main>>", "includes itself");
        fails("a = <<EOT\nx", "no end marker");
        let deep = "<a>\n".repeat(200) + &"</a>\n".repeat(200);
        fails(&deep, "nested more than");
    }
}
