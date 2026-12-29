//! Per-run state: everything that is a package global (`our %CONF`, `$DIMS`, ...) or a
//! file-scoped `my`/memoize cache upstream. No Rust globals, so runs are independent.
use super::error::{Error, Result};
use crate::perl::V;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// In-memory files that take precedence over the disk, keyed by the path used in the config.
pub(crate) type VirtualFiles = HashMap<String, Arc<[u8]>>;

/// Most bytes read from a pipe or device, which may have no end.
const MAX_STREAM: u64 = 1 << 30;

/// Prefix of paths that refer to the embedded copy of upstream's `etc/`, `fonts/`, `data/`.
pub(crate) const EMBEDDED: &str = "<circos>";

pub(crate) struct Ctx {
    /// `%OPT`
    pub opt: V,
    /// `%CONF`
    pub conf: V,
    /// `$DIMS`
    pub dims: V,
    /// `$COUNTER`
    pub counter: V,
    /// `%seen` of `init_counter`
    pub counter_seen: RefCell<HashSet<String>>,
    /// `$KARYOTYPE` (filled in place)
    pub karyotype: V,
    /// `@IDEOGRAMS`, each a hash
    pub ideograms: RefCell<Vec<V>>,
    /// `$GCIRCUM`
    pub gcircum: Cell<f64>,
    /// `$GCIRCUM360`
    pub gcircum360: Cell<f64>,
    /// `$GSIZE_NOSCALE`
    pub gsize_noscale: Cell<f64>,
    /// Number of tick positions computed so far
    pub tick_positions: Cell<usize>,
    pub png_make: Cell<bool>,
    pub svg_make: Cell<bool>,
    pub map_make: Cell<bool>,
    /// The `SVG` file handle
    pub svg: RefCell<String>,
    /// Differences of the bitmap: position in `svg`, the text there, and its replacement
    pub png_edits: RefCell<Vec<PngEdit>>,
    /// The strings in `png_edits`, most of which are used many times
    edit_strings: RefCell<HashSet<Arc<str>>>,
    /// `@MAP_ELEMENTS`: {string, type, coords}
    pub map_elements: RefCell<Vec<V>>,
    /// Size of the image map, and number of positions sampled for it
    pub map_bytes: Cell<usize>,
    pub map_steps: Cell<f64>,
    /// Lines printed by `printout`; also echoed to stdout if `echo`.
    pub messages: RefCell<Vec<String>>,
    pub echo: bool,
    /// Parsed `debug_group`, see `debug_or_group`
    pub debug_groups: RefCell<(String, HashSet<String>)>,
    pub start: std::time::Instant,
    /// State of Perl's `rand` (drand48). Seeded with a constant for reproducible output.
    rng: Cell<u64>,
    pub files: VirtualFiles,

    // Module-private state (caches, tables). Each type is defined by its module.
    pub colors: super::colors::State,
    pub font: super::font::State,
    pub unit: super::unit::State,
    pub geometry: super::layout::State,
    pub patterns: super::draw::State,
}

pub(crate) type PngEdit = (usize, Arc<str>, Arc<str>);

/// Larger documents are of no use, but could fill the memory.
const MAX_SVG_SIZE: usize = 1 << 30;

impl Ctx {
    pub fn new(files: VirtualFiles, echo: bool) -> Self {
        let cx = Ctx {
            opt: V::hash(),
            conf: V::hash(),
            dims: V::hash(),
            counter: V::hash(),
            counter_seen: Default::default(),
            karyotype: V::hash(),
            ideograms: Default::default(),
            gcircum: Cell::new(0.0),
            gcircum360: Cell::new(0.0),
            gsize_noscale: Cell::new(0.0),
            tick_positions: Cell::new(0),
            png_make: Cell::new(false),
            svg_make: Cell::new(false),
            map_make: Cell::new(false),
            svg: Default::default(),
            png_edits: Default::default(),
            edit_strings: Default::default(),
            map_bytes: Default::default(),
            map_steps: Default::default(),
            map_elements: Default::default(),
            messages: Default::default(),
            echo,
            debug_groups: Default::default(),
            start: std::time::Instant::now(),
            rng: Cell::new(0),
            files,
            colors: Default::default(),
            font: Default::default(),
            unit: Default::default(),
            geometry: Default::default(),
            patterns: Default::default(),
        };
        cx.srand(0);
        cx
    }

    /// `fetch_conf(@path)`
    pub fn fetch_conf(&self, path: &[&str]) -> V {
        self.conf.path(path)
    }

    /// `srand($seed)`
    pub fn srand(&self, seed: u32) {
        self.rng.set((u64::from(seed) << 16) | 0x330E);
    }
    /// `rand()`: uniform in [0,1), same sequence as Perl for the same seed.
    pub fn rand(&self) -> f64 {
        let x = self.rng.get().wrapping_mul(0x5_DEEC_E66D).wrapping_add(0xB) & 0xFFFF_FFFF_FFFF;
        self.rng.set(x);
        x as f64 / (1u64 << 48) as f64
    }

    /// `printsvg(...)`: append a line to the SVG document.
    pub fn printsvg(&self, s: &str) {
        if self.svg_make.get() || self.png_make.get() {
            let mut o = self.svg.borrow_mut();
            o.push_str(s);
            o.push('\n');
        }
    }
    /// Fail if the document has become too large. Called after each element of the data.
    /// Replace `from`, at `at` in the document, by `to` on the bitmap.
    pub fn png_edit(&self, at: usize, from: &str, to: &str) {
        let mut strings = self.edit_strings.borrow_mut();
        let mut shared = |s: &str| {
            if let Some(s) = strings.get(s) {
                return s.clone();
            }
            let new: Arc<str> = s.into();
            strings.insert(new.clone());
            new
        };
        let (from, to) = (shared(from), shared(to));
        self.png_edits.borrow_mut().push((at, from, to));
    }
    pub fn check_svg_size(&self) -> Result<()> {
        let what = if self.svg.borrow().len() > MAX_SVG_SIZE {
            "SVG document"
        } else if self.map_bytes.get() > MAX_SVG_SIZE {
            "image map"
        } else {
            return Ok(());
        };
        Err(Error::other(
            "svg_size",
            format!("The {what} would be larger than {} MB.", MAX_SVG_SIZE >> 20),
        ))
    }
    /// `printout`: one line on the message stream.
    pub fn printout(&self, s: &str) {
        if self.conf.get("silent").truthy() || self.opt.get("silent").truthy() {
            return;
        }
        if self.echo {
            use std::io::Write;
            // A closed stdout must not abort the run.
            let _ = writeln!(std::io::stdout(), "{s}");
        } else {
            self.messages.borrow_mut().push(s.to_string());
        }
    }

    // ---- files ---------------------------------------------------------------------------
    fn asset(&self, path: &str) -> Option<&'static [u8]> {
        let rel = path.strip_prefix(EMBEDDED)?;
        let mut parts: Vec<&str> = Vec::new();
        for p in rel.split('/') {
            match p {
                "" | "." => {}
                ".." => {
                    parts.pop();
                }
                p => parts.push(p),
            }
        }
        let rel = parts.join("/");
        crate::assets::ASSETS
            .iter()
            .find(|a| a.0 == rel)
            .map(|a| a.1)
    }
    /// Read an embedded file such as `error/configuration.missing.txt`.
    pub fn read_asset(&self, rel: &str) -> Option<Vec<u8>> {
        self.asset(&format!("{EMBEDDED}/{rel}")).map(<[u8]>::to_vec)
    }
    /// `-e $path` for anything but a directory (virtual, embedded or on disk).
    pub fn file_exists(&self, path: &str) -> bool {
        self.files.contains_key(path)
            || self.asset(path).is_some()
            || std::fs::metadata(path).is_ok_and(|m| !m.is_dir())
    }
    /// Read a file found with `file_exists`/`locate_file`.
    pub fn read_file(&self, path: &str) -> Result<Vec<u8>> {
        if let Some(b) = self.files.get(path) {
            return Ok(b.to_vec());
        }
        if let Some(b) = self.asset(path) {
            return Ok(b.to_vec());
        }
        let read = || {
            if Path::new(path).is_file() {
                return std::fs::read(path);
            }
            let mut data = Vec::new();
            let mut stream = std::fs::File::open(path)?.take(MAX_STREAM + 1);
            if stream.read_to_end(&mut data)? as u64 > MAX_STREAM {
                return Err(std::io::Error::other("more than 1 GB of data"));
            }
            Ok(data)
        };
        read().map_err(|e| Error {
            category: "io".into(),
            id: "cannot_read".into(),
            message: format!("Cannot read file [{path}]: {e}"),
        })
    }
    /// Read a text file. If it is not UTF-8, every byte is a Latin-1 character, as for Perl.
    pub fn read_text(&self, path: &str) -> Result<String> {
        let latin1 = |b: &[u8]| b.iter().map(|&b| char::from(b)).collect();
        Ok(String::from_utf8(self.read_file(path)?).unwrap_or_else(|e| latin1(e.as_bytes())))
    }
    /// `$FindBin::RealBin`: directory of the executable, followed by the embedded `bin`.
    pub fn realbin(&self) -> Vec<String> {
        let exe = std::env::current_exe()
            .and_then(std::fs::canonicalize)
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf));
        let exe = exe.map(|p: PathBuf| p.to_string_lossy().into_owned());
        exe.into_iter().chain([format!("{EMBEDDED}/bin")]).collect()
    }
}

impl Drop for Ctx {
    fn drop(&mut self) {
        // `next`/`prev` make the ideograms a reference cycle.
        for i in self.ideograms.get_mut() {
            i.delete("next");
            i.delete("prev");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rand_matches_perl() {
        // perl -e 'srand(42); print rand()'
        let cx = Ctx::new(Default::default(), false);
        cx.srand(42);
        assert!((cx.rand() - 0.744525000061007).abs() < 1e-12);
    }
    #[cfg(unix)]
    #[test]
    fn streams_are_read_and_directories_are_not() {
        use std::io::Write;
        use std::os::fd::AsRawFd;
        let cx = Ctx::new(Default::default(), false);
        let (read, mut write) = std::io::pipe().unwrap();
        let path = format!("/dev/fd/{}", read.as_raw_fd());
        write.write_all(b"chr \xe9").unwrap();
        drop(write);
        // Looking for the file must not take anything from the pipe.
        let found = super::super::utils::locate_file(&cx, &path, "test").unwrap();
        assert_eq!(cx.read_text(&found).unwrap(), "chr \u{e9}");
        assert!(!cx.file_exists("src") && cx.read_file("src").is_err());
    }
}
