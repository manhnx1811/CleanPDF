//! Editable things found on a page, and the changes applied to them.
use super::text::{self, Runs, Style, TextBox};
use crate::pdf::{
    PdfDocument, PdfPage, Rect,
    page::{self, Erase, Rgb, hex},
};
use anyhow::{Result, ensure};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};
use unicode_normalization::UnicodeNormalization;

/// In stacking order, topmost first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Kind {
    Markup,
    Box,
    Text,
    Fill,
    Image,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub page: usize,
    pub kind: Kind,
    pub bounds: Rect,
    pub label: String,
    pub runs: Runs,
    pub background: Option<Rect>,
    /// Position among its kind on the page. Negative for exact text matches.
    pub index: i32,
    pub block: usize,
    /// Lines of a joined paragraph.
    pub members: Vec<Item>,
}

/// Identifies an item for as long as the source PDF is open.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Key(usize, Kind, i32, [u32; 4]);

impl Item {
    pub fn new(page: usize, kind: Kind, bounds: Rect, label: String, index: i32) -> Self {
        Self {
            page,
            kind,
            bounds,
            label,
            runs: Vec::new(),
            background: None,
            index,
            block: 0,
            members: Vec::new(),
        }
    }
    pub fn key(&self) -> Key {
        Key(
            self.page,
            self.kind,
            self.index,
            self.bounds.edges().map(f32::to_bits),
        )
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Replacement {
    Text(TextBox),
    Image(Arc<[u8]>),
    Color(Rgb),
}

/// No replacement means the item is deleted.
#[derive(Clone, Debug, PartialEq)]
pub struct Change {
    pub item: Item,
    pub replacement: Option<Replacement>,
    pub clear_fill: bool,
    /// New position of a background.
    pub bounds: Option<Rect>,
}

impl Change {
    pub fn new(item: Item, replacement: Option<Replacement>) -> Self {
        Self {
            item,
            replacement,
            clear_fill: false,
            bounds: None,
        }
    }
}

/// Case-insensitive text with single spaces.
pub fn norm(value: &str) -> String {
    let lower = value.nfc().collect::<String>().to_lowercase();
    lower.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn fills(page: &PdfPage, number: usize) -> Result<Vec<Item>> {
    let mut out = Vec::new();
    for (i, g) in page::graphics(page)?.into_iter().enumerate() {
        if let Some(fill) = g.fill
            && g.plain
            && !g.bounds.is_empty()
        {
            let color = fill.map(|c| (c * 255.).round() as u8);
            out.push(Item::new(
                number,
                Kind::Fill,
                g.bounds,
                hex(color),
                i as i32,
            ));
        }
    }
    Ok(out)
}

pub fn overlap(a: &Rect, b: &Rect) -> f32 {
    a.intersect(b).area()
}

/// True when `outer` mostly covers `r` without being much larger than it.
pub fn fits(outer: &Rect, r: &Rect, wide: f32, tall: f32) -> bool {
    overlap(outer, r) > 0.7 * r.area()
        && outer.width() <= wide * r.width()
        && outer.height() <= tall * r.height()
}

pub fn items(page: &mut PdfPage, number: usize, kind: Kind) -> Result<Vec<Item>> {
    match kind {
        Kind::Fill => fills(page, number),
        Kind::Image => Ok(page::images(page)?
            .into_iter()
            .enumerate()
            .map(|(i, im)| {
                let label = format!("{} × {}", im.width, im.height);
                Item::new(number, kind, im.bounds, label, i as i32)
            })
            .collect()),
        Kind::Text => {
            let backgrounds = fills(page, number)?;
            let mut out = Vec::new();
            for line in page::lines(page)? {
                let runs: Runs = line
                    .spans
                    .iter()
                    .filter(|s| !s.text.is_empty())
                    .map(|s| (Style::of(s), s.text.clone()))
                    .collect();
                let label = text::plain(&runs).trim().to_owned();
                if label.is_empty() {
                    continue;
                }
                let mut item = Item::new(number, kind, line.bounds, label, out.len() as i32);
                item.background = backgrounds
                    .iter()
                    .map(|b| b.bounds)
                    .find(|b| fits(b, &line.bounds, 1.22, 1.6));
                item.runs = runs;
                item.block = line.block;
                out.push(item);
            }
            Ok(out)
        }
        Kind::Markup | Kind::Box => Ok(Vec::new()),
    }
}

/// The text as an editable box over its original position.
pub fn editable_box(page: &PdfPage, item: &Item) -> Result<TextBox> {
    let r = item.bounds.transform(&page::to_view(page)?);
    let (w, h) = page::size(page)?;
    let largest = item.runs.iter().map(|r| r.0.size).fold(0., f32::max);
    let height = r.height().max(largest * 1.35);
    let width = if item.members.is_empty() {
        (r.width() * 1.06).max(90.)
    } else {
        r.width()
    };
    let area = Rect::new(
        (r.x0 / w).max(0.),
        (r.y0 / h).max(0.),
        ((r.x0 + width) / w).min(1.),
        ((r.y0 + height) / h).min(1.),
    );
    Ok(TextBox::new(item.page, area, item.runs.clone()))
}

/// Applies every change for one page. `hidden` kinds are removed completely.
pub fn apply(
    doc: &mut PdfDocument,
    page: &mut PdfPage,
    changes: &[&Change],
    hidden: &BTreeSet<Kind>,
) -> Result<()> {
    if changes.is_empty() && hidden.is_empty() {
        return Ok(());
    }
    let mut masks = BTreeMap::<Kind, Vec<Rect>>::new();
    let mut mask = |kind, r: Rect| {
        let list = masks.entry(kind).or_default();
        if !list.contains(&r) {
            list.push(r);
        }
    };
    let (w, h) = page::size(page)?;
    for kind in [Kind::Text, Kind::Image] {
        if hidden.contains(&kind) {
            mask(
                kind,
                Rect::new(0., 0., w, h).transform(&page::from_view(page)?),
            );
        }
    }
    if hidden.contains(&Kind::Fill) {
        for item in fills(page, 0)? {
            mask(Kind::Fill, item.bounds);
        }
    }
    for change in changes {
        let item = &change.item;
        if let (true, Some(background)) = (change.clear_fill, item.background) {
            mask(Kind::Fill, background);
        }
        if hidden.contains(&item.kind) {
            continue;
        }
        let r = item.bounds;
        match (item.kind, &change.replacement) {
            // A thin strip through the middle removes this line and spares its neighbours.
            (Kind::Text, _) => {
                let side = (r.width() * 0.1).min(0.3);
                let (top, bottom) = (r.height() * 0.32, r.height() * 0.45);
                // The bottom inset is taken after the top one, as a share of what is left.
                let bottom = bottom.min((r.height() - top) * 0.45);
                mask(
                    Kind::Text,
                    Rect::new(r.x0 + side, r.y0 + top, r.x1 - side, r.y1 - bottom),
                );
            }
            (Kind::Fill, Some(Replacement::Color(color))) => {
                if change.bounds.is_some() || hex(*color) != item.label {
                    page::replace_fill(doc, page, r, change.bounds.unwrap_or(r), *color)?;
                }
            }
            (kind, _) => mask(kind, r),
        }
    }
    for (kind, areas) in &masks {
        let mut areas = areas.clone();
        if *kind == Kind::Fill {
            let graphics = page::graphics(page)?;
            for r in &mut areas {
                *r = r.expand(0.1);
                let other = |g: &&page::Graphic| {
                    r.encloses(&g.bounds)
                        && !g.bounds.is_empty()
                        && !masks[kind].iter().any(|m| m.distance(&g.bounds) < 0.001)
                };
                ensure!(
                    !graphics.iter().any(|g| other(&g)),
                    "This background contains other graphics. Select a smaller area."
                );
            }
        }
        if *kind == Kind::Image && !hidden.contains(kind) {
            let images = page::images(page)?;
            for r in &areas {
                ensure!(
                    images.iter().filter(|i| i.bounds.intersects(r)).count() <= 1,
                    "Overlapping images cannot be removed independently."
                );
            }
        }
        let what = match kind {
            Kind::Image => Erase::Images,
            Kind::Fill => Erase::Graphics,
            _ => Erase::Text,
        };
        page::erase(page, &areas, what)?;
    }
    let visible = |c: &&&Change| !hidden.contains(&c.item.kind);
    for change in changes.iter().filter(visible) {
        if let Some(Replacement::Image(bytes)) = &change.replacement {
            page::place_image(doc, page, change.item.bounds, bytes, false)?;
        }
    }
    for change in changes.iter().filter(visible) {
        if let Some(Replacement::Text(value)) = &change.replacement {
            text::draw(doc, page, value)?;
        }
    }
    Ok(())
}
