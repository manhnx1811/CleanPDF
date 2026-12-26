//! Styled text boxes: fonts, line layout and drawing into the PDF.
use crate::pdf::{
    PdfDocument, PdfPage, Rect,
    geom::{self, derotation_matrix},
    page::{self, Rgb},
};
use anyhow::{Context, Result, bail, ensure};
use mupdf::{Font, shape::TextOptions};
use std::{
    cell::RefCell,
    collections::HashMap,
    path::PathBuf,
    rc::Rc,
    sync::{Arc, LazyLock, Mutex},
};
use unicode_normalization::UnicodeNormalization;

/// Families with all four faces installed: regular, bold, italic, bold italic.
pub static FONTS: LazyLock<Vec<(&'static str, [PathBuf; 4])>> = LazyLock::new(|| {
    let windows = std::env::var_os("WINDIR").map_or_else(|| "C:/Windows".into(), PathBuf::from);
    [
        ("Times New Roman", "times", true),
        ("Arial", "arial", true),
        ("Calibri", "calibri", false),
        ("Georgia", "georgia", false),
        ("Verdana", "verdana", false),
        ("Segoe UI", "segoeui", false),
        ("Courier New", "cour", true),
    ]
    .into_iter()
    .map(|(family, base, long)| {
        let faces = if long {
            ["", "bd", "i", "bi"]
        } else {
            ["", "b", "i", "z"]
        };
        (
            family,
            faces.map(|f| windows.join("Fonts").join(format!("{base}{f}.ttf"))),
        )
    })
    .filter(|(_, faces)| faces.iter().all(|p| p.is_file()))
    .collect()
});

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Face {
    pub family: &'static str,
    pub bold: bool,
    pub italic: bool,
}

impl Face {
    pub fn data(self) -> Result<Arc<Vec<u8>>> {
        static CACHE: LazyLock<Mutex<HashMap<Face, Arc<Vec<u8>>>>> = LazyLock::new(Mutex::default);
        let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(data) = cache.get(&self) {
            return Ok(data.clone());
        }
        let (_, faces) = FONTS
            .iter()
            .find(|f| f.0 == self.family)
            .or(FONTS.first())
            .context("No supported font is installed.")?;
        let path = &faces[usize::from(self.bold) + 2 * usize::from(self.italic)];
        let data = Arc::new(std::fs::read(path).with_context(|| path.display().to_string())?);
        cache.insert(self, data.clone());
        Ok(data)
    }

    /// Ascent plus descent for one point of font size.
    pub fn line_height(self) -> Result<f32> {
        let font = self.metrics()?;
        Ok(font.ascender() - font.descender())
    }

    fn metrics(self) -> Result<Rc<Font>> {
        thread_local!(static CACHE: RefCell<HashMap<Face, Rc<Font>>> = RefCell::default());
        CACHE.with_borrow_mut(|cache| {
            if let Some(font) = cache.get(&self) {
                return Ok(font.clone());
            }
            let font = Rc::new(Font::from_bytes(self.family, &self.data()?)?);
            cache.insert(self, font.clone());
            Ok(font)
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Style {
    pub family: &'static str,
    pub size: f32,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    /// 1 superscript, -1 subscript, 0 normal.
    pub script: i8,
    pub color: Rgb,
    pub highlight: Option<Rgb>,
}

impl Default for Style {
    fn default() -> Self {
        Self {
            family: FONTS.first().map_or("", |f| f.0),
            size: 12.,
            bold: false,
            italic: false,
            underline: false,
            strike: false,
            script: 0,
            color: [0; 3],
            highlight: None,
        }
    }
}

impl Style {
    pub fn points(&self) -> f32 {
        self.size * if self.script == 0 { 1. } else { 0.68 }
    }
    /// How far the baseline moves up.
    pub fn shift(&self) -> f32 {
        f32::from(self.script) * self.size * if self.script > 0 { 0.35 } else { 0.2 }
    }
    pub fn face(&self) -> Face {
        Face {
            family: self.family,
            bold: self.bold,
            italic: self.italic,
        }
    }
    /// Closest editable style for text already in a PDF.
    pub fn of(span: &page::Span) -> Self {
        let plain = |s: &str| s.to_lowercase().replace(' ', "");
        let font = plain(&span.font);
        let family = FONTS.iter().map(|f| f.0).find(|f| font.contains(&plain(f)));
        Self {
            family: family.unwrap_or(Self::default().family),
            size: (span.size * 100.).round() / 100.,
            bold: span.bold,
            italic: span.italic,
            color: span.color,
            ..Default::default()
        }
    }
}

pub type Runs = Vec<(Style, String)>;

pub fn plain(runs: &[(Style, String)]) -> String {
    runs.iter().map(|r| r.1.as_str()).collect()
}

/// Joins neighbouring characters that share a style.
pub fn to_runs(chars: impl IntoIterator<Item = (char, Style)>) -> Runs {
    let mut runs = Runs::new();
    for (c, style) in chars {
        match runs.last_mut() {
            Some((last, text)) if *last == style => text.push(c),
            _ => runs.push((style, c.into())),
        }
    }
    runs
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Align {
    #[default]
    Left,
    Center,
    Right,
    Justify,
}
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Anchor {
    #[default]
    Top,
    Middle,
    Bottom,
}

/// `rect` holds fractions of the page as displayed in the source PDF, turned by
/// `turn` degrees when the box was made on a page the user had rotated.
#[derive(Clone, Debug, PartialEq)]
pub struct TextBox {
    pub page: usize,
    pub rect: Rect,
    pub runs: Runs,
    pub align: Align,
    pub anchor: Anchor,
    pub spacing: f32,
    pub turn: i32,
}

impl TextBox {
    pub fn new(page: usize, rect: Rect, runs: Runs) -> Self {
        Self {
            page,
            rect,
            runs,
            align: Align::default(),
            anchor: Anchor::default(),
            spacing: 1.,
            turn: 0,
        }
    }
    pub fn text(&self) -> String {
        plain(&self.runs)
    }
}

/// Text sharing one style on one line, positioned inside its box.
#[derive(Clone, Debug, PartialEq)]
pub struct Piece {
    pub style: Style,
    pub text: String,
    pub x: f32,
    pub baseline: f32,
    pub width: f32,
    pub top: f32,
    pub height: f32,
}

#[derive(Clone, Copy)]
struct Glyph {
    c: char,
    style: Style,
    width: f32,
    ascent: f32,
    descent: f32,
}
struct Row {
    glyphs: Vec<Glyph>,
    width: f32,
    ascent: f32,
    descent: f32,
    wrapped: bool,
}

#[derive(Default)]
struct Rows {
    done: Vec<Row>,
    line: Vec<Glyph>,
    used: f32,
}
impl Rows {
    fn push(&mut self, g: Glyph) {
        self.used += g.width;
        self.line.push(g);
    }
    fn finish(&mut self, style: &Style, wrapped: bool) {
        let tallest = |f: fn(&Glyph) -> f32| self.line.iter().map(f).reduce(f32::max);
        self.done.push(Row {
            ascent: tallest(|g| g.ascent).unwrap_or(style.size * 0.9),
            descent: tallest(|g| g.descent).unwrap_or(style.size * 0.25),
            width: self.used,
            wrapped,
            glyphs: std::mem::take(&mut self.line),
        });
        self.used = 0.;
    }
}

fn expand_tabs(text: &str) -> String {
    let (mut out, mut column) = (String::new(), 0);
    for c in text.chars() {
        match c {
            '\t' => {
                let n = 4 - column % 4;
                out.extend(std::iter::repeat_n(' ', n));
                column += n;
            }
            '\n' => {
                out.push(c);
                column = 0;
            }
            _ => {
                out.push(c);
                column += 1;
            }
        }
    }
    out
}

fn measure(c: char, style: &Style) -> Result<Glyph> {
    let font = style.face().metrics()?;
    let id = font.encode_character(c as i32)?;
    ensure!(
        id > 0,
        "{} does not support '{c}'. Choose another font.",
        style.family
    );
    let points = style.points();
    Ok(Glyph {
        c,
        style: *style,
        width: font.advance_glyph(id)? * points,
        ascent: font.ascender() * points + style.shift(),
        descent: -font.descender() * points - style.shift(),
    })
}

fn wrap(runs: &[(Style, String)], width: f32) -> Result<Vec<Row>> {
    let mut rows = Rows::default();
    let mut last = Style::default();
    let mut word: Vec<Glyph> = Vec::new();
    let place = |rows: &mut Rows, word: &mut Vec<Glyph>| -> Result<()> {
        let Some(first) = word.first() else {
            return Ok(());
        };
        let length: f32 = word.iter().map(|g| g.width).sum();
        if !rows.line.is_empty() && rows.used + length > width {
            while let Some(g) = rows.line.pop_if(|g| g.c.is_whitespace()) {
                rows.used -= g.width;
            }
            rows.finish(&first.style, true);
        }
        for g in word.drain(..) {
            ensure!(
                g.width <= width,
                "Increase the box width or reduce the font size."
            );
            if rows.used + g.width > width {
                rows.finish(&g.style, false);
            }
            rows.push(g);
        }
        Ok(())
    };
    for (style, text) in runs {
        for c in expand_tabs(text).nfc() {
            last = *style;
            if c == '\n' {
                place(&mut rows, &mut word)?;
                rows.finish(style, false);
                continue;
            }
            let g = measure(c, style)?;
            if !c.is_whitespace() {
                word.push(g);
                continue;
            }
            place(&mut rows, &mut word)?;
            // Spaces that do not fit are dropped instead of starting a line.
            if rows.used + g.width <= width {
                rows.push(g);
            }
        }
    }
    place(&mut rows, &mut word)?;
    if !rows.line.is_empty() {
        rows.finish(&last, false);
    }
    Ok(rows.done)
}

fn total_height(rows: &[Row], spacing: f32) -> f32 {
    rows.iter()
        .enumerate()
        .map(|(i, r)| (r.ascent + r.descent) * if i + 1 < rows.len() { spacing } else { 1. })
        .sum()
}

/// Height the text needs at this width.
pub fn needed_height(text: &TextBox, width: f32) -> Result<f32> {
    Ok(total_height(&wrap(&text.runs, width)?, text.spacing))
}

/// Width of the longest line when nothing wraps.
pub fn natural_width(text: &TextBox) -> Result<f32> {
    Ok(wrap(&text.runs, f32::INFINITY)?
        .iter()
        .map(|r| r.width)
        .fold(0., f32::max))
}

pub fn layout(text: &TextBox, width: f32, height: f32) -> Result<Vec<Piece>> {
    let rows = wrap(&text.runs, width)?;
    let total = total_height(&rows, text.spacing);
    if total > height + 0.001 {
        bail!(
            "Text needs {total:.1} pt. Box height is {height:.1} pt. Increase height or reduce font size."
        );
    }
    let mut y = (height - total)
        * match text.anchor {
            Anchor::Top => 0.,
            Anchor::Middle => 0.5,
            Anchor::Bottom => 1.,
        };
    let mut pieces = Vec::new();
    for row in rows {
        let mut x = (width - row.width)
            * match text.align {
                Align::Left | Align::Justify => 0.,
                Align::Center => 0.5,
                Align::Right => 1.,
            };
        let spaces = row.glyphs.iter().filter(|g| g.c == ' ').count();
        let extra = if row.wrapped && spaces > 0 && text.align == Align::Justify {
            (width - row.width) / spaces as f32
        } else {
            0.
        };
        let height = row.ascent + row.descent;
        let same = |a: &Glyph, b: &Glyph| {
            a.style == b.style && (extra == 0. || (a.c == ' ') == (b.c == ' '))
        };
        for group in row.glyphs.chunk_by(same) {
            let mut w: f32 = group.iter().map(|g| g.width).sum();
            if group[0].c == ' ' {
                w += extra * group.len() as f32;
            }
            let style = group[0].style;
            pieces.push(Piece {
                style,
                text: group.iter().map(|g| g.c).collect(),
                x,
                baseline: y + row.ascent - style.shift(),
                width: w,
                top: y,
                height,
            });
            x += w;
        }
        y += height * text.spacing;
    }
    Ok(pieces)
}

/// Draws the box. The page rotation must still be the one stored in the source PDF.
pub fn draw(doc: &mut PdfDocument, target: &mut PdfPage, text: &TextBox) -> Result<()> {
    let (w, h) = page::size(target)?;
    let source = page::rotation(target)?;
    let (uw, uh) = if source % 180 == 0 { (w, h) } else { (h, w) };
    let turned = (source + text.turn).rem_euclid(360);
    let (vw, vh) = if turned % 180 == 0 {
        (uw, uh)
    } else {
        (uh, uw)
    };
    let area = text.rect.scale(vw, vh);
    let back = derotation_matrix(turned, uw, uh);
    let pieces = layout(text, area.x1 - area.x0, area.y1 - area.y0)?;
    let mut names: Vec<Face> = Vec::new();
    // Highlights go first so they never cover letters that overhang their box.
    page::draw(doc, target, |shape| {
        for p in &pieces {
            if let Some(color) = p.style.highlight {
                let (x, y) = (area.x0 + p.x, area.y0 + p.top);
                let r = Rect::new(x, y, x + p.width, y + p.height).transform(&back);
                page::fill_rect(shape, &r, page::unit(color), false)?;
            }
        }
        for p in &pieces {
            let (x, y) = (area.x0 + p.x, area.y0 + p.baseline);
            let face = p.style.face();
            let index = names.iter().position(|n| *n == face).unwrap_or_else(|| {
                names.push(face);
                names.len() - 1
            });
            let data = face.data()?;
            let color = page::unit(p.style.color);
            shape.insert_text(
                geom::point(&back, x, y),
                &p.text,
                &TextOptions {
                    fontsize: p.style.points(),
                    fontname: format!("CleanText{index}x{}", face_id(face)),
                    fontfile: Some(&data),
                    color: Some(color.into()),
                    rotate: turned,
                    ..Default::default()
                },
            )?;
            for (on, offset) in [(p.style.underline, 0.1), (p.style.strike, -0.28)] {
                if on {
                    let line = y + offset * p.style.points();
                    page::stroke_line(
                        shape,
                        geom::point(&back, x, line),
                        geom::point(&back, x + p.width, line),
                        color,
                        p.style.points() / 18.,
                    )?;
                }
            }
        }
        Ok(())
    })
}

/// Draws only the box on an empty sheet of its own size.
pub fn preview(text: &TextBox, width: f32, height: f32, zoom: f32) -> Result<mupdf::Pixmap> {
    let mut doc = PdfDocument::new();
    let mut sheet = doc.new_page(mupdf::Size::new(width, height))?;
    let whole = TextBox {
        page: 0,
        rect: Rect::new(0., 0., 1., 1.),
        turn: 0,
        ..text.clone()
    };
    draw(&mut doc, &mut sheet, &whole)?;
    page::render(&sheet, zoom)
}

/// Stable per-face suffix, so two boxes on a page never reuse a name for different fonts.
fn face_id(face: Face) -> usize {
    let family = FONTS.iter().position(|f| f.0 == face.family).unwrap_or(0);
    family * 4 + usize::from(face.bold) + 2 * usize::from(face.italic)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn boxed(text: &str) -> TextBox {
        TextBox::new(
            0,
            Rect::new(0., 0., 1., 1.),
            vec![(Style::default(), text.into())],
        )
    }

    #[test]
    fn wraps_and_justifies() {
        let mut b = boxed("một hai ba bốn năm sáu bảy tám chín mười");
        let left = layout(&b, 90., 200.).unwrap();
        assert!(left.len() > 1);
        assert!(left.iter().all(|p| p.x == 0. && p.width <= 90.));
        b.align = Align::Justify;
        let full = layout(&b, 90., 200.).unwrap();
        let end = full
            .iter()
            .filter(|p| p.top == 0.)
            .map(|p| p.x + p.width)
            .fold(0., f32::max);
        assert!((end - 90.).abs() < 0.01);
    }

    #[test]
    fn explains_what_does_not_fit() {
        let error = |r: Result<Vec<Piece>>| r.unwrap_err().to_string();
        assert!(error(layout(&boxed("a\nb\nc"), 90., 20.)).starts_with("Text needs"));
        assert!(error(layout(&boxed("W"), 2., 90.)).starts_with("Increase the box width"));
        assert!(error(layout(&boxed("\u{10ffff}"), 90., 90.)).contains("does not support"));
    }

    #[test]
    fn composes_vietnamese_and_expands_tabs() {
        let p = layout(&boxed("e\u{302}\u{301}\tx"), 90., 90.).unwrap();
        assert_eq!(p[0].text, "ế x");
        assert_eq!(expand_tabs("a\tb"), "a   b");
    }
}
