//! Automatic watermark, header and footer removal, plus areas drawn by the user.
use super::objects;
use crate::pdf::{
    PdfDocument, PdfPage, Rect,
    page::{self, Erase},
};
use anyhow::{Context, Result, bail};
use std::collections::{BTreeMap, BTreeSet, HashMap};

const WATERMARK_MIN_AREA: f32 = 0.15;
const EDGE_ZONE: f32 = 0.12;
const EDGE_PADDING: f32 = 1.5;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum EdgeMode {
    Auto,
    Manual,
    Off,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Options {
    pub automatic: bool,
    pub manual: bool,
    pub watermark: bool,
    pub mode: EdgeMode,
    pub custom_margins: bool,
    /// Percent of the page height.
    pub header: f32,
    pub footer: f32,
    pub erase_pixels: bool,
    pub paper_fill: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            automatic: true,
            manual: true,
            watermark: true,
            mode: EdgeMode::Auto,
            custom_margins: false,
            header: 4.5,
            footer: 4.,
            erase_pixels: false,
            paper_fill: false,
        }
    }
}

impl Options {
    /// Options left after the automatic and manual master switches.
    pub fn effective(&self) -> Self {
        let mut o = self.clone();
        if !o.automatic {
            o.watermark = false;
            if o.mode == EdgeMode::Auto {
                o.mode = EdgeMode::Off;
            }
        }
        if !o.manual {
            o.erase_pixels = false;
            o.custom_margins = false;
            if o.mode == EdgeMode::Manual {
                o.mode = EdgeMode::Off;
            }
        }
        o
    }
}

/// An area drawn by the user. `rect` holds fractions of the page as displayed in the
/// source PDF.
#[derive(Clone, Debug, PartialEq)]
pub struct Region {
    pub pages: BTreeSet<usize>,
    pub rect: Rect,
}

/// "1, 3-5, 8-" to zero-based pages below `count`.
pub fn parse_ranges(text: &str, count: usize) -> Result<BTreeSet<usize>> {
    let mut compact = String::new();
    for c in text.trim().chars() {
        if c == '-' {
            compact.truncate(compact.trim_end().len());
        } else if c.is_whitespace() && compact.ends_with('-') {
            continue;
        }
        compact.push(c);
    }
    let mut pages = BTreeSet::new();
    for part in compact.split(|c: char| matches!(c, ',' | ';') || c.is_whitespace()) {
        if part.is_empty() {
            continue;
        }
        let number = |s: &str, default: usize| {
            if s.is_empty() {
                Some(default)
            } else {
                s.parse::<usize>().ok()
            }
        };
        let range = match part.split_once('-') {
            Some(("", "")) => None,
            Some((a, b)) => number(a, 1).zip(number(b, count)),
            None => number(part, 0).map(|n| (n, n)),
        };
        let Some((a, b)) = range else {
            bail!("Invalid page range: {part}");
        };
        let (a, b) = (a.min(b), a.max(b));
        pages.extend(a.max(1) - 1..b.min(count));
    }
    Ok(pages)
}

fn enough(count: usize, share: f32) -> usize {
    if count == 1 {
        1
    } else {
        ((count as f32 * share + 0.5) as usize).max(2)
    }
}

/// Large images repeated on at least 60% of the pages that also contain text.
pub fn detect_watermarks(doc: &PdfDocument) -> Result<BTreeSet<i32>> {
    let count = page::page_count(doc)?;
    let mut seen = BTreeMap::<i32, BTreeSet<usize>>::new();
    for p in 0..count {
        let mut page = page::load(doc, p)?;
        if !page::has_text(&page)? {
            continue;
        }
        let (w, h) = page::size(&page)?;
        for image in page::identified_images(&mut page)? {
            if let Some(xref) = image.xref
                && image.bounds.area() >= WATERMARK_MIN_AREA * w * h
            {
                seen.entry(xref).or_default().insert(p);
            }
        }
    }
    let need = enough(count, 0.6);
    Ok(seen
        .into_iter()
        .filter(|(_, p)| p.len() >= need)
        .map(|(x, _)| x)
        .collect())
}

/// Repeated header and footer text for every page, in displayed coordinates.
pub fn detect_edges(doc: &PdfDocument) -> Result<Vec<Vec<Rect>>> {
    let count = page::page_count(doc)?;
    let mut pages = Vec::with_capacity(count);
    let mut totals = HashMap::<(String, i32), usize>::new();
    for p in 0..count {
        let mut page = page::load(doc, p)?;
        let (_, h) = page::size(&page)?;
        let view = page::to_view(&page)?;
        let mut found = Vec::new();
        for (r, text) in page::blocks(&mut page)? {
            let r = r.transform(&view);
            let text = text.trim();
            if text.is_empty() || (r.y1 >= h * EDGE_ZONE && r.y0 <= h * (1. - EDGE_ZONE)) {
                continue;
            }
            let key = (without_numbers(text), (r.y0 / 6.).round_ties_even() as i32);
            *totals.entry(key.clone()).or_default() += 1;
            found.push((key, r));
        }
        pages.push(found);
    }
    let need = enough(count, 0.6);
    Ok(pages
        .into_iter()
        .map(|found| {
            found
                .into_iter()
                .filter(|(key, _)| count > 1 && totals[key] >= need)
                .map(|(_, r)| r)
                .collect()
        })
        .collect())
}

fn without_numbers(text: &str) -> String {
    let mut out = String::new();
    let mut digit = false;
    for c in text.chars() {
        if !c.is_numeric() {
            out.push(c);
        } else if !digit {
            out.push('#');
        }
        digit = c.is_numeric();
    }
    out
}

/// Header and footer areas for one page, in displayed coordinates.
pub fn edge_areas(w: f32, h: f32, detected: Option<&[Rect]>, opt: &Options) -> Vec<Rect> {
    let mut areas = Vec::new();
    if let (EdgeMode::Auto, Some(found)) = (opt.mode, detected) {
        areas.extend(found.iter().map(|r| r.expand(EDGE_PADDING)));
    }
    if opt.mode == EdgeMode::Manual || opt.custom_margins {
        if opt.header > 0. {
            areas.push(Rect::new(0., 0., w, h * opt.header / 100.));
        }
        if opt.footer > 0. {
            areas.push(Rect::new(0., h * (1. - opt.footer / 100.), w, h));
        }
    }
    areas
}

/// Median colour of the paper just outside each area.
fn paper_colors(page: &PdfPage, areas: &[Rect]) -> Result<Vec<[f32; 3]>> {
    const ZOOM: f32 = 48. / 72.;
    const MARGIN: f32 = 8.;
    let pixmap = page::render(page, ZOOM)?;
    let (w, h) = (pixmap.width() as i32, pixmap.height() as i32);
    let (stride, n) = (pixmap.stride() as usize, usize::from(pixmap.n()));
    let samples = pixmap.samples();
    Ok(areas
        .iter()
        .map(|r| {
            let strips = [
                Rect::new(r.x0 - MARGIN, r.y0 - MARGIN, r.x1 + MARGIN, r.y0),
                Rect::new(r.x0 - MARGIN, r.y1, r.x1 + MARGIN, r.y1 + MARGIN),
                Rect::new(r.x0 - MARGIN, r.y0, r.x0, r.y1),
                Rect::new(r.x1, r.y0, r.x1 + MARGIN, r.y1),
            ];
            let mut channels: [Vec<u8>; 3] = Default::default();
            for s in strips.map(|s| s.scale(ZOOM, ZOOM)) {
                let (x0, x1) = ((s.x0.floor() as i32).max(0), (s.x1.ceil() as i32).min(w));
                for y in (s.y0.floor() as i32).max(0)..(s.y1.ceil() as i32).min(h) {
                    for x in x0..x1 {
                        let at = y as usize * stride + x as usize * n;
                        for (channel, value) in channels.iter_mut().zip(&samples[at..at + 3]) {
                            channel.push(*value);
                        }
                    }
                }
            }
            if channels[0].is_empty() {
                return [1.; 3];
            }
            channels.map(|mut c| {
                let middle = c.len() / 2;
                f32::from(*c.select_nth_unstable(middle).1) / 255.
            })
        })
        .collect())
}

/// Removes text (and optionally pixels) inside `areas`, then covers them.
pub fn cover(
    doc: &mut PdfDocument,
    page: &mut PdfPage,
    areas: &[Rect],
    opt: &Options,
) -> Result<()> {
    let (w, h) = page::size(page)?;
    let paper = Rect::new(0., 0., w, h);
    let areas: Vec<_> = areas
        .iter()
        .map(|r| r.intersect(&paper))
        .filter(|r| !r.is_empty() && r.width() > 0.5 && r.height() > 0.5)
        .collect();
    if areas.is_empty() {
        return Ok(());
    }
    let colors = if opt.paper_fill {
        paper_colors(page, &areas)?
    } else {
        vec![[1.; 3]; areas.len()]
    };
    let back = page::from_view(page)?;
    let areas: Vec<_> = areas.iter().map(|r| r.transform(&back)).collect();
    let what = if opt.erase_pixels {
        Erase::TextAndPixels
    } else {
        Erase::Text
    };
    page::erase(page, &areas, what)?;
    page::draw(doc, page, |shape| {
        areas
            .iter()
            .zip(colors)
            .try_for_each(|(r, color)| page::fill_rect(shape, r, color, true))
    })
}

/// Removes watermark images that are only reachable through a form.
///
/// Each one is erased through a point no other image covers, so nothing else is lost.
pub fn remove_nested_images(page: &mut PdfPage, targets: &BTreeSet<i32>) -> Result<()> {
    if targets.is_empty() {
        return Ok(());
    }
    let images = page::identified_images(page)?;
    let is_target = |x: Option<i32>| x.is_some_and(|x| targets.contains(&x));
    let mut points = Vec::new();
    for image in images.iter().filter(|i| is_target(i.xref)) {
        let r = image.bounds;
        let spots = (0..81).map(|i| {
            let (a, b) = ((i % 9) as f32 / 8., (i / 9) as f32 / 8.);
            let x = r.x0 + 0.5 + a * (r.width() - 1.2);
            let y = r.y0 + 0.5 + b * (r.height() - 1.2);
            Rect::new(x, y, x + 0.2, y + 0.2)
        });
        let free = |s: &Rect| {
            !images
                .iter()
                .any(|i| !is_target(i.xref) && objects::overlap(&i.bounds, s) > 0.)
        };
        points.extend(spots.into_iter().find(free));
    }
    page::erase(page, &points, Erase::Images).context("Could not remove a watermark")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_ranges() {
        let parse = |s| parse_ranges(s, 8).map(|p| p.into_iter().collect::<Vec<_>>());
        assert_eq!(parse("1, 3 - 5; 8-").unwrap(), [0, 2, 3, 4, 7]);
        assert_eq!(parse("-2 99").unwrap(), [0, 1]);
        assert_eq!(parse("5-3").unwrap(), [2, 3, 4]);
        assert!(parse("0").unwrap().is_empty());
        assert!(parse("a").is_err() && parse("-").is_err() && parse("1-2-3").is_err());
    }

    #[test]
    fn master_switches() {
        let o = Options {
            automatic: false,
            manual: false,
            custom_margins: true,
            ..Default::default()
        };
        let e = o.effective();
        assert!(!e.watermark && !e.custom_margins && e.mode == EdgeMode::Off);
        assert!(edge_areas(100., 100., Some(&[Rect::default()]), &e).is_empty());
    }
}
