//! Circos::Font.
//!
//! Label placement depends on the integer bounding boxes that GD reports for a string, so this
//! follows `gdImageStringFTEx` of libgd 2.3 and the glyph metrics of FreeType to the bit.
use super::ctx::Ctx;
use super::debug::dbg_group;
use super::error::{Result, fatal_error};
use super::utils::{get_file_annotation, locate_file};
use crate::perl::V;
use skrifa::outline::{
    DrawSettings, Engine, GlyphStyles, HintingInstance, HintingOptions, OutlinePen, SmoothMode,
    Target,
};
use skrifa::raw::tables::cmap::{CmapSubtable, PlatformId};
use skrifa::raw::types::NameId;
use skrifa::raw::{FontRef, TableProvider};
use skrifa::{GlyphId, MetadataProvider, Tag, prelude::LocationRef, prelude::Size};
use std::cell::{OnceCell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;
use std::sync::Arc;

/// Private caches/tables of this module.
#[derive(Default)]
pub(crate) struct State {
    /// `$font_table`
    font_table: RefCell<HashMap<String, FontEntry>>,
    faces: RefCell<HashMap<String, Rc<Face>>>,
    /// Font families of the bitmap and their files
    families: RefCell<BTreeMap<String, String>>,
}

/// The name for font `key` on the bitmap. This is `name` unless that is in use for another file.
pub(crate) fn bitmap_family(cx: &Ctx, key: &str, name: &str) -> Result<String> {
    let file = get_font_file_from_key(cx, key, "")?;
    let mut families = cx.font.families.borrow_mut();
    match families.get(name) {
        Some(f) if *f != file => {
            let unique = format!("{name} {file}");
            families.insert(unique.clone(), file);
            Ok(unique)
        }
        Some(_) => Ok(name.into()),
        None => {
            families.insert(name.into(), file);
            Ok(name.into())
        }
    }
}

/// Families and contents of the font files that were used.
pub(crate) fn used_fonts(cx: &Ctx) -> Result<Vec<(String, Arc<Vec<u8>>)>> {
    let families = cx.font.families.borrow();
    families
        .iter()
        .map(|(name, file)| Ok((name.clone(), face(cx, file)?.data.clone())))
        .collect()
}

#[derive(Default)]
struct FontEntry {
    def: Option<String>,
    file: Option<String>,
    name: Option<String>,
}

fn or_role(role: &str) -> V {
    V::from(if role.is_empty() { "?" } else { role })
}

/// Definition of a font key, e.g. `serif_roman` -> `fonts/modern/cmunrm.otf,CMUSerif-Roman`
pub(crate) fn get_font_def_from_key(cx: &Ctx, key: &str, role: &str) -> Result<String> {
    if let Some(def) = cx
        .font
        .font_table
        .borrow()
        .get(key)
        .and_then(|e| e.def.clone())
    {
        return Ok(def);
    }
    let def = cx.fetch_conf(&["fonts", key]);
    if !def.truthy() {
        return Err(fatal_error(
            cx,
            "font",
            "no_def",
            &[V::from(key), or_role(role)],
        ));
    }
    let def = def.str().to_string();
    let mut table = cx.font.font_table.borrow_mut();
    table.entry(key.to_string()).or_default().def = Some(def.clone());
    Ok(def)
}

/// File of a font key, e.g. `serif_roman` -> `fonts/modern/cmunrm.otf`
pub(crate) fn get_font_file_from_key(cx: &Ctx, key: &str, role: &str) -> Result<String> {
    if let Some(file) = cx
        .font
        .font_table
        .borrow()
        .get(key)
        .and_then(|e| e.file.clone())
    {
        return Ok(file);
    }
    let def = get_font_def_from_key(cx, key, role)?;
    let file = locate_file(cx, &def, role)?;
    if file.is_empty() {
        let args = [V::from(key), V::from(def.as_str()), or_role(role)];
        return Err(fatal_error(cx, "font", "no_file", &args));
    }
    let mut table = cx.font.font_table.borrow_mut();
    table.entry(key.to_string()).or_default().file = Some(file.clone());
    Ok(file)
}

/// PostScript name of a font key, e.g. `serif_roman` -> `CMUSerif-Roman`: the annotation in the
/// definition or else the name in the font file.
pub(crate) fn get_font_name_from_key(cx: &Ctx, key: &str, role: &str) -> Result<String> {
    if let Some(name) = cx
        .font
        .font_table
        .borrow()
        .get(key)
        .and_then(|e| e.name.clone())
    {
        return Ok(name);
    }
    let def = get_font_def_from_key(cx, key, role)?;
    let mut name = get_file_annotation(&def);
    if name.is_empty() || name == "0" {
        let file = get_font_file_from_key(cx, key, role)?;
        name = get_font_name_from_file(cx, &file)?;
    }
    let mut table = cx.font.font_table.borrow_mut();
    table.entry(key.to_string()).or_default().name = Some(name.clone());
    Ok(name)
}

pub(crate) fn get_font_name_from_file(cx: &Ctx, file: &str) -> Result<String> {
    if let Some(name) = cx
        .font
        .font_table
        .borrow()
        .get(file)
        .and_then(|e| e.name.clone())
    {
        return Ok(name);
    }
    let face = face(cx, file)?;
    let Ok(font) = FontRef::from_index(&face.data, 0) else {
        return Err(fatal_error(cx, "font", "init_error", &[V::from(file)]));
    };
    let Some(name) = find_name(&font, NameId::POSTSCRIPT_NAME) else {
        return Err(fatal_error(cx, "font", "no_name_in_font", &[V::from(file)]));
    };
    let mut table = cx.font.font_table.borrow_mut();
    table.entry(file.to_string()).or_default().name = Some(name.clone());
    Ok(name)
}

/// `Font::TTF::Name::find_name`: first non-empty string in its order of preference.
pub(crate) fn find_name(font: &FontRef, id: NameId) -> Option<String> {
    // (platform, encoding, language); any language if None
    const LOOKUP: [(u16, u16, Option<u16>); 9] = [
        (3, 1, Some(1033)),
        (3, 1, None),
        (3, 0, Some(1033)),
        (3, 0, None),
        (2, 1, None),
        (2, 2, None),
        (2, 0, None),
        (0, 0, Some(0)),
        (1, 0, Some(0)),
    ];
    let name = font.name().ok()?;
    LOOKUP.iter().find_map(|&(platform, encoding, lang)| {
        name.name_record()
            .iter()
            .filter(|r| r.name_id() == id && r.platform_id() == platform)
            .filter(|r| r.encoding_id() == encoding && lang.is_none_or(|l| l == r.language_id()))
            .find_map(|r| {
                let s: String = r.string(name.string_data()).ok()?.chars().collect();
                (!s.is_empty()).then_some(s)
            })
    })
}

// ---- GD and FreeType ----------------------------------------------------------------------

/// A parsed font file with the metrics of the glyphs used so far.
struct Face {
    data: Arc<Vec<u8>>,
    /// Index of the encoding record that GD selects, and whether it is a symbol encoding.
    charmap: Option<(usize, bool)>,
    /// Whether FreeType uses its automatic hinter (TrueType font without instructions)
    autohint: bool,
    styles: OnceCell<GlyphStyles>,
    /// Pair adjustments of the `kern` table in font units
    kern: HashMap<(u32, u32), i32>,
    units_per_em: u16,
    sizes: RefCell<HashMap<(i32, bool), Rc<SizedFace>>>,
}

/// A face at one size
struct SizedFace {
    hinting: HintingInstance,
    glyphs: RefCell<HashMap<u32, Glyph>>,
}

/// The relevant part of `FT_Glyph_Metrics` in 1/64 pixels
#[derive(Clone, Copy)]
struct Glyph {
    index: u32,
    hori_advance: i64,
    hori_bearing_x: i64,
    hori_bearing_y: i64,
    height: i64,
}

/// Sizes kept per face. Text size can be a function of data, so it has to be bounded.
const MAX_SIZES: usize = 256;

/// METRIC_RES: GD lays out text at this resolution ...
const METRIC_RES: i64 = 300;
/// GD_RESOLUTION: ... and scales the bounds to this one.
const GD_RESOLUTION: f64 = 96.0;
/// Default line spacing
const LINESPACE: f64 = 1.05;

impl Face {
    fn new(data: Arc<Vec<u8>>) -> Option<Face> {
        let font = FontRef::from_index(&data, 0).ok()?;
        let units_per_em = font.head().ok()?.units_per_em();
        if units_per_em == 0 {
            return None;
        }
        let outlines = font.outline_glyphs();
        outlines.format()?;
        let autohint = !outlines.prefer_interpreter() && !outlines.require_interpreter();
        let fixed_width = font.post().is_ok_and(|p| p.is_fixed_pitch() != 0);
        let kern = if fixed_width {
            HashMap::new()
        } else {
            kern_pairs(&font)
        };
        let charmap = select_charmap(&font);
        Some(Face {
            charmap,
            autohint,
            styles: OnceCell::new(),
            kern,
            units_per_em,
            sizes: Default::default(),
            data,
        })
    }

    /// `scaled`: em size in 1/64 pixels
    fn at_size(&self, scaled: i32, autohint: bool) -> Option<Rc<SizedFace>> {
        if let Some(s) = self.sizes.borrow().get(&(scaled, autohint)) {
            return Some(s.clone());
        }
        let font = FontRef::from_index(&self.data, 0).ok()?;
        let outlines = font.outline_glyphs();
        let engine = if autohint {
            let styles = self.styles.get_or_init(|| GlyphStyles::new(&outlines));
            Engine::Auto(Some(styles.clone()))
        } else {
            Engine::Interpreter
        };
        let options = HintingOptions {
            engine,
            target: Target::Smooth {
                mode: SmoothMode::Normal,
                symmetric_rendering: true,
                preserve_linear_metrics: false,
            },
        };
        let size = Size::new(scaled as f32 / 64.0);
        let hinting =
            HintingInstance::new(&outlines, size, LocationRef::default(), options).ok()?;
        let sized = Rc::new(SizedFace {
            hinting,
            glyphs: Default::default(),
        });
        let mut sizes = self.sizes.borrow_mut();
        if sizes.len() >= MAX_SIZES {
            sizes.clear();
        }
        sizes.insert((scaled, autohint), sized.clone());
        Some(sized)
    }

    /// Metrics as after `FT_Load_Glyph(face, FT_Get_Char_Index(face, ch), FT_LOAD_DEFAULT)`
    fn load_char(&self, sized: &SizedFace, ch: u32) -> Option<Glyph> {
        if let Some(g) = sized.glyphs.borrow().get(&ch) {
            return Some(*g);
        }
        let font = FontRef::from_index(&self.data, 0).ok()?;
        let cmap = font.cmap().ok()?;
        let record = cmap.encoding_records().get(self.charmap?.0)?;
        let index = map_codepoint(&record.subtable(cmap.offset_data()).ok()?, ch);
        let outlines = font.outline_glyphs();
        let settings = if sized.hinting.is_enabled() || outlines.fractional_size_hinting() {
            DrawSettings::hinted(&sized.hinting, false)
        } else {
            // The font turned hinting off for this size. FreeType still rounds the size.
            let ppem = sized.hinting.size().ppem().unwrap_or(0.0).round();
            DrawSettings::unhinted(Size::new(ppem), LocationRef::default())
        };
        let mut pen = CBoxPen::default();
        let adjusted = outlines.get(index)?.draw(settings, &mut pen).ok()?;
        // FreeType prefers `hmtx` over the width in a CFF outline.
        let cff = font.cff().is_ok() || font.cff2().is_ok();
        let advance = match adjusted
            .advance_width
            .filter(|_| !cff || font.hmtx().is_err())
        {
            Some(a) => (a * 64.0) as i64,
            None => {
                let glyphs = font.glyph_metrics(Size::unscaled(), LocationRef::default());
                let units = glyphs.advance_width(index).unwrap_or(0.0) as i64;
                mul_fix(units, self.scale(sized.hinting.size()))
            }
        };
        // ft_glyphslot_grid_fit_metrics
        let [x_min, y_min, _, y_max] = pen.cbox.unwrap_or_default();
        let (top, bottom) = (pix_floor(y_max + 63), pix_floor(y_min));
        let glyph = Glyph {
            index: index.to_u32(),
            hori_advance: pix_floor(advance + 32),
            hori_bearing_x: pix_floor(x_min),
            hori_bearing_y: top,
            height: top - bottom,
        };
        sized.glyphs.borrow_mut().insert(ch, glyph);
        Some(glyph)
    }

    /// `x_scale`: 16.16 factor from font units to 1/64 pixels
    fn scale(&self, size: Size) -> i64 {
        let scaled = (size.ppem().unwrap_or(0.0) * 64.0) as i64;
        let upem = i64::from(self.units_per_em);
        ((scaled << 16) + upem / 2) / upem
    }

    /// `FT_Get_Kerning` with FT_KERNING_DEFAULT
    fn kerning(&self, sized: &SizedFace, left: u32, right: u32) -> i64 {
        let Some(&units) = self.kern.get(&(left, right)) else {
            return 0;
        };
        let size = sized.hinting.size();
        let ppem = pix_floor((size.ppem().unwrap_or(0.0) * 64.0) as i64 + 32) / 64;
        let mut x = mul_fix(i64::from(units), self.scale(size));
        if ppem < 25 {
            // FT_MulDiv rounds half away from zero
            x = (x.abs() * ppem + 12) / 25 * x.signum();
        }
        pix_floor(x + 32)
    }
}

/// `FT_MulFix`: rounds half away from zero
fn mul_fix(a: i64, b: i64) -> i64 {
    let p = a * b;
    (p.abs() + 0x8000) / 0x10000 * p.signum()
}

fn pix_floor(x: i64) -> i64 {
    x & !63
}

/// Control box of an outline in 1/64 pixels
#[derive(Default)]
struct CBoxPen {
    cbox: Option<[i64; 4]>,
}
impl CBoxPen {
    fn point(&mut self, x: f32, y: f32) {
        let (x, y) = ((x * 64.0).floor() as i64, (y * 64.0).floor() as i64);
        let b = self.cbox.get_or_insert([x, y, x, y]);
        *b = [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)];
    }
}
impl OutlinePen for CBoxPen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.point(x, y);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.point(x, y);
    }
    fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
        self.point(cx0, cy0);
        self.point(x, y);
    }
    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        self.point(cx0, cy0);
        self.point(cx1, cy1);
        self.point(x, y);
    }
    fn close(&mut self) {}
}

fn map_codepoint(table: &CmapSubtable, ch: u32) -> GlyphId {
    table.map_codepoint(ch).unwrap_or_default()
}

/// The first charmap that is Unicode or MS Symbol. A variation selector table (format 14) cannot
/// be selected and leaves the default of FreeType: the last UCS-4 map, else the last Unicode one.
fn select_charmap(font: &FontRef) -> Option<(usize, bool)> {
    let cmap = font.cmap().ok()?;
    let records = cmap.encoding_records();
    let is_unicode = |i: usize| {
        let r = &records[i];
        matches!(
            (r.platform_id(), r.encoding_id()),
            (PlatformId::Unicode, _) | (PlatformId::Windows, 1 | 10) | (PlatformId::ISO, 1)
        )
    };
    let format14 = |i: usize| {
        matches!(
            records[i].subtable(cmap.offset_data()),
            Ok(CmapSubtable::Format14(_))
        )
    };
    let valid: Vec<usize> = (0..records.len())
        .filter(|&i| records[i].subtable(cmap.offset_data()).is_ok())
        .collect();
    let is_symbol =
        |i: usize| records[i].platform_id() == PlatformId::Windows && records[i].encoding_id() == 0;
    let first = *valid.iter().find(|&&i| is_unicode(i) || is_symbol(i))?;
    if !format14(first) {
        return Some((first, is_symbol(first)));
    }
    let is_ucs4 = |i: usize| {
        matches!(
            (records[i].platform_id(), records[i].encoding_id()),
            (PlatformId::Windows, 10) | (PlatformId::Unicode, 4)
        )
    };
    let mut usable = valid
        .iter()
        .rev()
        .copied()
        .filter(|&i| is_unicode(i) && !format14(i));
    let last = usable
        .clone()
        .find(|&i| is_ucs4(i))
        .or_else(|| usable.next())?;
    Some((last, false))
}

/// Horizontal pairs of the `kern` table (`tt_face_load_kern`, `tt_face_get_kerning`)
fn kern_pairs(font: &FontRef) -> HashMap<(u32, u32), i32> {
    fn u16_at(d: &[u8], i: usize) -> Option<usize> {
        Some(u16::from_be_bytes([*d.get(i)?, *d.get(i + 1)?]).into())
    }
    fn read(d: &[u8], pairs: &mut HashMap<(u32, u32), i32>) -> Option<()> {
        if u16_at(d, 0)? != 0 {
            return None;
        }
        let mut p = 4;
        for _ in 0..u16_at(d, 2)?.min(32) {
            let (length, coverage) = (u16_at(d, p + 2)?, u16_at(d, p + 4)?);
            if length <= 14 {
                break;
            }
            let next = (p + length).min(d.len());
            if coverage & !8 == 1 && p + 14 <= next {
                let table = &d[p + 14..next];
                let mut seen = std::collections::HashSet::new();
                for pair in table.as_chunks::<6>().0.iter().take(u16_at(d, p + 6)?) {
                    let key = (u16_at(pair, 0)? as u32, u16_at(pair, 2)? as u32);
                    if !seen.insert(key) {
                        continue;
                    }
                    let value = i32::from(u16_at(pair, 4)? as u16 as i16);
                    let e = pairs.entry(key).or_insert(0);
                    *e = if coverage & 8 != 0 { value } else { *e + value };
                }
            }
            p = next;
        }
        Some(())
    }
    let mut pairs = HashMap::new();
    if let Some(d) = font.table_data(Tag::new(b"kern")) {
        read(d.as_bytes(), &mut pairs);
    }
    pairs
}

/// `gdTcl_UtfToUniChar`: next character, or HTML entity, and its length in bytes. `s` must not be
/// empty. Characters outside the BMP are not decoded: each byte counts as one character.
fn next_char(s: &[u8]) -> (u32, usize) {
    let at = |i: usize| s.get(i).copied().unwrap_or(0);
    let byte = u32::from(at(0));
    if at(0) == b'&' {
        if at(1) == b'#' {
            let (radix, start) = if matches!(at(2), b'x' | b'X') {
                (16, 3)
            } else {
                (10, 2)
            };
            let mut n = 0;
            for i in start..8 {
                match char::from(at(i)).to_digit(radix) {
                    Some(d) => n = n * radix + d,
                    None if at(i) == b';' => return (n, i + 1),
                    None => break,
                }
            }
        } else if let Some(len) = s.iter().take(10).position(|&b| b == b';') {
            let name = &s[1..len];
            if let Ok(i) = ENTITIES.binary_search_by(|e| e.0.as_bytes().cmp(name)) {
                return (ENTITIES[i].1, len + 1);
            }
        }
        return (byte, 1);
    }
    let trail = |i: usize| (at(i) & 0xC0 == 0x80).then_some(u32::from(at(i)) & 0x3F);
    match (at(0), trail(1), trail(2)) {
        (0xC0..=0xDF, Some(a), _) => ((byte & 0x1F) << 6 | a, 2),
        (0xE0..=0xEF, Some(a), Some(b)) => ((byte & 0x0F) << 12 | a << 6 | b, 3),
        _ => (byte, 1),
    }
}

/// `text` with characters instead of HTML entities such as `&beta;`, as GD draws it.
pub(crate) fn expand_entities(text: &str) -> std::borrow::Cow<'_, str> {
    if !text.contains('&') {
        return text.into();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find('&') {
        let (ch, len) = next_char(&rest.as_bytes()[i..]);
        out.push_str(&rest[..i]);
        match char::from_u32(ch).filter(|c| len > 1 && *c != '\0') {
            Some(c) => out.push(c),
            None => out.push_str(&rest[i..i + len]),
        }
        rest = &rest[i + len..];
    }
    out.push_str(rest);
    out.into()
}

/// Bounds of `gdImageStringFTEx` relative to the origin of the text; None if it fails.
fn string_ft(face: &Face, ptsize: f64, angle: f64, x: i32, y: i32, text: &str) -> Option<[f64; 8]> {
    let (sin_a, cos_a) = angle.sin_cos();
    // FT_Set_Char_Size
    let char_size = ((ptsize * 64.0) as i64).clamp(64, 1 << 31);
    let scaled = (char_size * METRIC_RES + 36) / 72;
    if (scaled + 32) >> 6 > 0xFFFF {
        return None;
    }
    // The automatic hinter is not used for rotations other than multiples of 90 degrees.
    let (xx, yx) = ((cos_a * 65536.0) as i64, (sin_a * 65536.0) as i64);
    let autohint = face.autohint && ((yx == 0) != (xx == 0));
    let sized = face.at_size(scaled as i32, autohint)?;
    let symbol = face.charmap?.1;

    // textLayout: glyphs with their kerned advance
    let mut rest = text.as_bytes();
    let mut info: Vec<(u32, Glyph)> = Vec::with_capacity(rest.len());
    let mut previous = 0;
    while !rest.is_empty() && rest[0] != 0 {
        let (mut ch, len) = next_char(rest);
        rest = rest.get(len..).unwrap_or_default();
        if symbol {
            ch |= 0xf000;
        }
        let glyph = face.load_char(&sized, ch)?;
        if previous != 0
            && glyph.index != 0
            && let Some(last) = info.last_mut()
        {
            last.1.hori_advance += face.kerning(&sized, previous, glyph.index);
        }
        let newline = ch == u32::from(b'\r') || ch == u32::from(b'\n');
        previous = if newline { 0 } else { glyph.index };
        info.push((ch, glyph));
    }

    let (mut pen_x, mut pen_y) = (0i64, 0i64);
    let (mut min_x, mut min_y, mut max_x, mut max_y) = (0i64, 0i64, 0i64, 0i64);
    for (i, (ch, g)) in info.iter().enumerate() {
        if *ch == u32::from(b'\r') {
            pen_x = 0;
            continue;
        }
        if *ch == u32::from(b'\n') {
            pen_x = 0;
            pen_y = (pen_y as f64 + LINESPACE * ptsize * 64.0 * METRIC_RES as f64 / 72.0) as i64;
            pen_y = pix_floor(pen_y);
            continue;
        }
        let x0 = pen_x + g.hori_bearing_x;
        let y0 = pen_y.saturating_sub(g.hori_bearing_y);
        let x1 = pen_x + g.hori_advance;
        let y1 = y0.saturating_add(g.height);
        if i == 0 {
            (min_x, min_y, max_x, max_y) = (x0, y0, x1, y1);
        } else {
            min_x = min_x.min(x0);
            min_y = min_y.min(y0);
            max_x = max_x.max(x1);
            max_y = max_y.max(y1);
        }
        pen_x += g.hori_advance;
    }

    let scale = GD_RESOLUTION / (64 * METRIC_RES) as f64;
    let (min_x, min_y) = (min_x as f64, min_y as f64);
    let (max_x, max_y) = (max_x as f64, max_y as f64);
    // Conversion to int truncates.
    let bx = |px: f64, py: f64| (f64::from(x) + (px * cos_a + py * sin_a) * scale) as i32 as f64;
    let by = |px: f64, py: f64| (f64::from(y) - (px * sin_a - py * cos_a) * scale) as i32 as f64;
    Some([
        bx(min_x, max_y),
        by(min_x, max_y),
        bx(max_x, max_y),
        by(max_x, max_y),
        bx(max_x, min_y),
        by(max_x, min_y),
        bx(min_x, min_y),
        by(min_x, min_y),
    ])
}

fn face(cx: &Ctx, file: &str) -> Result<Rc<Face>> {
    if let Some(f) = cx.font.faces.borrow().get(file) {
        return Ok(f.clone());
    }
    let data = Arc::new(cx.read_file(file)?);
    let Some(face) = Face::new(data) else {
        return Err(fatal_error(cx, "font", "init_error", &[V::from(file)]));
    };
    let face = Rc::new(face);
    cx.font
        .faces
        .borrow_mut()
        .insert(file.to_string(), face.clone());
    Ok(face)
}

/// `GD::Image->stringFT(color,file,size,angle,x,y,text)`: [llx,lly,lrx,lry,urx,ury,ulx,uly]
pub(crate) fn string_ttf(
    cx: &Ctx,
    file: &str,
    size: f64,
    angle: f64,
    x: f64,
    y: f64,
    text: &str,
) -> Result<[f64; 8]> {
    let face = face(cx, file)?;
    string_ft(&face, size, angle, x as i32, y as i32, text)
        .ok_or_else(|| fatal_error(cx, "font", "no_ttf", &[V::from(file)]))
}

/// (width, height)
pub(crate) fn get_label_size(cx: &Ctx, file: &str, size: f64, text: &str) -> Result<(f64, f64)> {
    // An empty text is measured as such only if arguments are validated upstream (the default).
    let text = if text.is_empty() && !cx.conf.get("debug_validate").truthy() {
        "M"
    } else {
        text
    };
    let bounds = string_ttf(cx, file, size, 0.0, 0.0, 0.0, text)?;
    Ok(get_label_wh_from_bounds(&bounds))
}

/// Width and height of the unrotated string from the bounds returned by `string_ttf`.
///
/// Upstream reads the upper corners as left,right although GD returns right,left. This has no
/// effect on unrotated text, the only kind measured with it.
fn get_label_wh_from_bounds(bounds: &[f64; 8]) -> (f64, f64) {
    let [llx, lly, lrx, lry, ulx, uly, _, _] = *bounds;
    if lly == lry {
        ((lrx - llx).abs() - 1.0, (uly - lly).abs() - 1.0)
    } else {
        let side = |dx: f64, dy: f64| (dx.abs() - 1.0).hypot(dy.abs() - 1.0);
        (side(lrx - llx, lry - lly), side(ulx - llx, uly - lly))
    }
}

/// Check that text can be measured with every font.
pub(crate) fn sanity_check(cx: &Ctx) -> Result<()> {
    for key in cx.fetch_conf(&["fonts"]).keys() {
        let file = get_font_file_from_key(cx, &key, "")?;
        let name = get_font_name_from_key(cx, &key, "")?;
        let (w, h) = match get_label_size(cx, &file, 10.0, "abc123") {
            // FreeType reads more formats. It matters only if the font is used.
            Err(e) if e.id == "init_error" => continue,
            size => size?,
        };
        if w == 0.0 || h == 0.0 {
            return Err(fatal_error(cx, "font", "no_ttf", &[V::from(file.as_str())]));
        }
        dbg_group!(cx, "font", key, name.as_str(), file.as_str());
    }
    Ok(())
}

/// Entities of HTML 4, which GD expands in text
#[rustfmt::skip]
static ENTITIES: &[(&str, u32)] = &[
    ("AElig", 198), ("Aacute", 193), ("Acirc", 194), ("Agrave", 192), ("Alpha", 913),
    ("Aring", 197), ("Atilde", 195), ("Auml", 196), ("Beta", 914), ("Ccedil", 199), ("Chi", 935),
    ("Dagger", 8225), ("Delta", 916), ("ETH", 208), ("Eacute", 201), ("Ecirc", 202),
    ("Egrave", 200), ("Epsilon", 917), ("Eta", 919), ("Euml", 203), ("Gamma", 915),
    ("Iacute", 205), ("Icirc", 206), ("Igrave", 204), ("Iota", 921), ("Iuml", 207),
    ("Kappa", 922), ("Lambda", 923), ("Mu", 924), ("Ntilde", 209), ("Nu", 925), ("OElig", 338),
    ("Oacute", 211), ("Ocirc", 212), ("Ograve", 210), ("Omega", 937), ("Omicron", 927),
    ("Oslash", 216), ("Otilde", 213), ("Ouml", 214), ("Phi", 934), ("Pi", 928), ("Prime", 8243),
    ("Psi", 936), ("Rho", 929), ("Scaron", 352), ("Sigma", 931), ("THORN", 222), ("Tau", 932),
    ("Theta", 920), ("Uacute", 218), ("Ucirc", 219), ("Ugrave", 217), ("Upsilon", 933),
    ("Uuml", 220), ("Xi", 926), ("Yacute", 221), ("Yuml", 376), ("Zeta", 918), ("aacute", 225),
    ("acirc", 226), ("acute", 180), ("aelig", 230), ("agrave", 224), ("alefsym", 8501),
    ("alpha", 945), ("amp", 38), ("and", 8743), ("ang", 8736), ("aring", 229), ("asymp", 8776),
    ("atilde", 227), ("auml", 228), ("bdquo", 8222), ("beta", 946), ("brvbar", 166),
    ("bull", 8226), ("cap", 8745), ("ccedil", 231), ("cedil", 184), ("cent", 162), ("chi", 967),
    ("circ", 710), ("clubs", 9827), ("cong", 8773), ("copy", 169), ("crarr", 8629), ("cup", 8746),
    ("curren", 164), ("dArr", 8659), ("dagger", 8224), ("darr", 8595), ("deg", 176),
    ("delta", 948), ("diams", 9830), ("divide", 247), ("eacute", 233), ("ecirc", 234),
    ("egrave", 232), ("empty", 8709), ("emsp", 8195), ("ensp", 8194), ("epsilon", 949),
    ("equiv", 8801), ("eta", 951), ("eth", 240), ("euml", 235), ("euro", 8364), ("exist", 8707),
    ("fnof", 402), ("forall", 8704), ("frac12", 189), ("frac14", 188), ("frac34", 190),
    ("frasl", 8260), ("gamma", 947), ("ge", 8805), ("gt", 62), ("hArr", 8660), ("harr", 8596),
    ("hearts", 9829), ("hellip", 8230), ("iacute", 237), ("icirc", 238), ("iexcl", 161),
    ("igrave", 236), ("image", 8465), ("infin", 8734), ("int", 8747), ("iota", 953),
    ("iquest", 191), ("isin", 8712), ("iuml", 239), ("kappa", 954), ("lArr", 8656),
    ("lambda", 955), ("lang", 9001), ("laquo", 171), ("larr", 8592), ("lceil", 8968),
    ("ldquo", 8220), ("le", 8804), ("lfloor", 8970), ("lowast", 8727), ("loz", 9674),
    ("lrm", 8206), ("lsaquo", 8249), ("lsquo", 8216), ("lt", 60), ("macr", 175), ("mdash", 8212),
    ("micro", 181), ("middot", 183), ("minus", 8722), ("mu", 956), ("nabla", 8711), ("nbsp", 160),
    ("ndash", 8211), ("ne", 8800), ("ni", 8715), ("not", 172), ("notin", 8713), ("nsub", 8836),
    ("ntilde", 241), ("nu", 957), ("oacute", 243), ("ocirc", 244), ("oelig", 339),
    ("ograve", 242), ("oline", 8254), ("omega", 969), ("omicron", 959), ("oplus", 8853),
    ("or", 8744), ("ordf", 170), ("ordm", 186), ("oslash", 248), ("otilde", 245),
    ("otimes", 8855), ("ouml", 246), ("para", 182), ("part", 8706), ("permil", 8240),
    ("perp", 8869), ("phi", 966), ("pi", 960), ("piv", 982), ("plusmn", 177), ("pound", 163),
    ("prime", 8242), ("prod", 8719), ("prop", 8733), ("psi", 968), ("quot", 34), ("rArr", 8658),
    ("radic", 8730), ("rang", 9002), ("raquo", 187), ("rarr", 8594), ("rceil", 8969),
    ("rdquo", 8221), ("real", 8476), ("reg", 174), ("rfloor", 8971), ("rho", 961), ("rlm", 8207),
    ("rsaquo", 8250), ("rsquo", 8217), ("sbquo", 8218), ("scaron", 353), ("sdot", 8901),
    ("sect", 167), ("shy", 173), ("sigma", 963), ("sigmaf", 962), ("sim", 8764), ("spades", 9824),
    ("sub", 8834), ("sube", 8838), ("sum", 8721), ("sup", 8835), ("sup1", 185), ("sup2", 178),
    ("sup3", 179), ("supe", 8839), ("szlig", 223), ("tau", 964), ("there4", 8756), ("theta", 952),
    ("thetasym", 977), ("thinsp", 8201), ("thorn", 254), ("tilde", 732), ("times", 215),
    ("trade", 8482), ("uArr", 8657), ("uacute", 250), ("uarr", 8593), ("ucirc", 251),
    ("ugrave", 249), ("uml", 168), ("upsih", 978), ("upsilon", 965), ("uuml", 252),
    ("weierp", 8472), ("xi", 958), ("yacute", 253), ("yen", 165), ("yuml", 255), ("zeta", 950),
    ("zwj", 8205), ("zwnj", 8204),
];

#[cfg(test)]
mod tests {
    use super::*;

    const SANS: &str = "<circos>/fonts/modern/cmunbmr.ttf";

    fn bounds(file: &str, size: f64, angle: f64, x: f64, y: f64, text: &str) -> [f64; 8] {
        let cx = Ctx::new(Default::default(), false);
        string_ttf(
            &cx,
            &format!("<circos>/fonts/{file}"),
            size,
            angle,
            x,
            y,
            text,
        )
        .unwrap()
    }

    /// Expected values: `GD::Image->stringFT(0, file, size, angle, x, y, text)`
    #[test]
    fn bounds_match_gd() {
        let b = bounds("modern/cmunbmr.ttf", 24.0, 0.0, 0.0, 0.0, "chr1");
        assert_eq!(b, [1., 0., 59., 0., 59., -22., 1., -22.]);
        let b = bounds("modern/cmunrm.otf", 10.0, 0.0, 0.0, 0.0, "100 Mb");
        assert_eq!(b, [0., 0., 44., 0., 44., -9., 0., -9.]);
        let b = bounds("symbols/circossymbols.otf", 50.0, 0.0, 0.0, 0.0, "a");
        assert_eq!(b, [1., -18., 13., -18., 13., -29., 1., -29.]);
        let b = bounds("modern/cmuntt.ttf", 30.0, 0.0, 0.0, 0.0, " x ");
        assert_eq!(b, [0., 0., 63., 0., 63., -17., 0., -17.]);
        // multi-byte characters, entity, missing glyph, newline
        let text = "\u{e5}&alpha;\u{1f600} \n-1.5";
        let b = bounds("modern/cmunbmr.ttf", 13.37, 0.0, 0.0, 0.0, text);
        assert_eq!(b, [0., 18., 76., 18., 76., -13., 0., -13.]);
        let b = bounds("modern/cmunbmr.ttf", 30.0, 0.7, 100.0, 200.0, "AVA");
        assert_eq!(b, [100., 199., 161., 148., 143., 126., 82., 177.]);
        let b = bounds("modern/cmunbmr.ttf", 20.0, 0.7, 30.0, 40.0, "");
        assert_eq!(b, [30., 40., 30., 40., 30., 40., 30., 40.]);
    }

    #[test]
    fn label_size() {
        let cx = Ctx::new(Default::default(), false);
        assert_eq!(get_label_size(&cx, SANS, 24.0, "chr1"), Ok((57.0, 21.0)));
        assert_eq!(get_label_size(&cx, SANS, 24.0, ""), Ok((24.0, 21.0)));
        cx.conf.set("debug_validate", "yes");
        assert_eq!(get_label_size(&cx, SANS, 24.0, ""), Ok((-1.0, -1.0)));
        assert_eq!(get_label_size(&cx, SANS, 24.0, "0"), Ok((14.0, 20.0)));
        let (w, h) = get_label_wh_from_bounds(&[10., 20., 30., 5., 40., 8., 3., 12.]);
        assert!((w - 23.6008474424119).abs() < 1e-9 && (h - 31.0161248385416).abs() < 1e-9);
    }

    #[test]
    fn name_from_file() {
        let cx = Ctx::new(Default::default(), false);
        assert_eq!(
            get_font_name_from_file(&cx, SANS).as_deref(),
            Ok("CMUBright-Roman")
        );
    }

    #[test]
    fn invalid_fonts_and_sizes() {
        let font = Ctx::new(Default::default(), false).read_file(SANS).unwrap();
        let files = [
            ("empty".to_string(), Vec::new().into()),
            ("cut".to_string(), font[..font.len() / 3].to_vec().into()),
        ];
        let cx = Ctx::new(files.into(), false);
        for file in ["empty", "cut", "missing"] {
            assert!(get_label_size(&cx, file, 10.0, "a").is_err());
        }
        assert!(get_label_size(&cx, SANS, 1e300, "a").is_err());
        for size in [0.0, -1.0, f64::NAN] {
            assert!(get_label_size(&cx, SANS, size, "a").is_ok());
        }
    }
}
