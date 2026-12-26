//! Two passes over one PDF: find what repeats, then remove it.
use super::Options;
use crate::pdf::{
    PdfDocument, Rect,
    page::{self, Erase},
};
use anyhow::{Context, Result, ensure};
use mupdf::pdf::PdfAnnotationType;
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

/// Everything found on a page, in displayed page coordinates.
#[derive(Default)]
struct Scan {
    bounds: Rect,
    lines: Vec<(Rect, String)>,
    images: Vec<(Rect, i32)>,
}

type Key = (String, i32);
#[derive(Default)]
struct Plan {
    logos: BTreeSet<i32>,
    edges: Vec<(Key, Rect)>,
    areas: Vec<Rect>,
}

/// Page numbers become `#` so "Trang 1" and "Trang 12" count as the same line.
fn key(text: &str, y: f32) -> Key {
    let mut result = String::new();
    let mut digit = false;
    for c in text.chars() {
        if !c.is_ascii_digit() {
            result.push(c);
        } else if !digit {
            result.push('#');
        }
        digit = c.is_ascii_digit();
    }
    (result, (y / 6.).round() as i32)
}

fn exact(t: &str) -> String {
    t.trim().trim_end_matches([':', '.', ' ']).to_lowercase()
}

fn scan(doc: &PdfDocument, p: usize, text: bool, images: bool) -> Result<Scan> {
    let mut page = page::load(doc, p)?;
    let (w, h) = page::size(&page)?;
    let view = page::to_view(&page)?;
    let mut scan = Scan {
        bounds: Rect::new(0., 0., w, h),
        ..Default::default()
    };
    if text || images {
        scan.lines = page::lines(&mut page)?
            .into_iter()
            .map(|l| {
                (
                    l.bounds.transform(&view),
                    l.glyphs.iter().map(|g| g.0).collect(),
                )
            })
            .collect();
    }
    if images {
        let direct: HashSet<i32> = page::direct_images(&page)?.into_values().collect();
        scan.images = page::identified_images(&mut page)?
            .into_iter()
            .filter_map(|i| {
                Some((
                    i.bounds.transform(&view),
                    i.xref.filter(|x| direct.contains(x))?,
                ))
            })
            .collect();
    }
    Ok(scan)
}

fn analyze(scan: Scan, opt: &Options) -> Plan {
    let page = scan.bounds;
    let (w, h) = (page.width(), page.height());
    let mut plan = Plan::default();
    let needle = exact(&opt.line);
    let mut has_text = false;
    for (r, text) in scan.lines {
        let text = text.trim();
        if text.is_empty() {
            continue;
        }
        has_text = true;
        if !needle.is_empty() && exact(text) == needle {
            plan.areas.push(r);
        } else if opt.edges && (r.y1 < page.y0 + h * 0.12 || r.y0 > page.y0 + h * 0.88) {
            plan.edges
                .push((key(text, r.y0), r.expand(1.5).intersect(&page)));
        }
    }
    if has_text && opt.logos {
        plan.logos = scan
            .images
            .iter()
            .filter(|(r, _)| r.area() >= w * h * 0.15)
            .map(|(_, id)| *id)
            .collect();
    }
    if opt.top > 0. {
        plan.areas.push(Rect {
            y1: page.y0 + h * opt.top / 100.,
            ..page
        });
    }
    if opt.bottom > 0. {
        plan.areas.push(Rect {
            y0: page.y1 - h * opt.bottom / 100.,
            ..page
        });
    }
    plan.areas.extend(
        opt.regions
            .iter()
            .map(|r| Rect::from(*r).scale(w / 100., h / 100.)),
    );
    plan
}

fn edit(doc: &mut PdfDocument, p: usize, plan: &Plan, opt: &Options) -> Result<()> {
    let mut page = page::load(doc, p)?;
    page::detach_images(doc, &page, &plan.logos)?;
    if !plan.areas.is_empty() {
        for annotation in page.annotations() {
            ensure!(
                annotation.r#type()? != PdfAnnotationType::Redact,
                "PDF has pending redactions"
            );
        }
        let back = page::from_view(&page)?;
        let areas: Vec<_> = plan.areas.iter().map(|r| r.transform(&back)).collect();
        let what = if opt.pixels {
            Erase::TextAndPixels
        } else {
            Erase::Text
        };
        page::erase(&mut page, &areas, what)?;
        page::draw(doc, &mut page, |shape| {
            areas
                .iter()
                .try_for_each(|r| page::fill_rect(shape, r, [1.; 3], false))
        })?;
    }
    if opt.rotation != 0 {
        page.set_rotation((page::rotation(&page)? + opt.rotation) % 360)?;
    }
    Ok(())
}

pub fn clean(
    src: &Path,
    dest: &Path,
    opt: &Options,
    cancel: &AtomicBool,
    mut progress: impl FnMut(i32, i32),
) -> Result<i32> {
    let mut doc = page::open(src)?;
    let count = doc.page_count()?;
    let check = || {
        ensure!(!cancel.load(Ordering::Relaxed), "Đã dừng");
        Ok(())
    };
    let mut logos = HashMap::<i32, i32>::new();
    let mut edges = HashMap::<Key, i32>::new();
    let mut plans = Vec::new();
    for p in 0..count {
        check()?;
        let found = scan(
            &doc,
            p as usize,
            opt.edges || !opt.line.is_empty(),
            opt.logos,
        )
        .with_context(|| format!("Quét trang {}", p + 1))?;
        let plan = analyze(found, opt);
        for id in &plan.logos {
            *logos.entry(*id).or_default() += 1;
        }
        for k in plan.edges.iter().map(|(k, _)| k).collect::<HashSet<_>>() {
            *edges.entry(k.clone()).or_default() += 1;
        }
        plans.push(plan);
        progress(p + 1, count * 2);
    }
    let need = if count == 1 {
        1
    } else {
        2.max((count * 3 + 2) / 5)
    };
    for (p, mut plan) in (0..count).zip(plans) {
        check()?;
        if opt.includes(p + 1)? {
            plan.logos.retain(|id| logos[id] >= need);
            let repeated = std::mem::take(&mut plan.edges)
                .into_iter()
                .filter(|(k, _)| count > 1 && edges[k] >= need);
            plan.areas.extend(repeated.map(|(_, r)| r));
            if !plan.logos.is_empty() || !plan.areas.is_empty() || opt.rotation != 0 {
                edit(&mut doc, p as usize, &plan, opt)
                    .with_context(|| format!("Sửa trang {}", p + 1))?;
            }
        }
        progress(count + p + 1, count * 2);
    }
    check()?;
    page::save(&doc, dest, 1)?;
    drop(doc);
    ensure!(
        page::open(dest)?.page_count()? == count,
        "Sai số trang sau khi ghi"
    );
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges() {
        let mut o = Options {
            pages: "1, 3-5, 8-".into(),
            ..Default::default()
        };
        assert!(o.includes(8).unwrap() && !o.includes(6).unwrap());
        o.pages = "0-5".into();
        assert!(o.validate().is_err());
    }
    #[test]
    fn numbers() {
        assert_eq!(key("Trang 12", 20.), key("Trang 1", 20.));
    }
    #[test]
    fn scan_is_safe() {
        let scanned_page = Scan {
            bounds: Rect::new(0., 0., 100., 100.),
            images: vec![(Rect::new(0., 0., 90., 90.), 5)],
            ..Default::default()
        };
        let opt = Options {
            logos: true,
            ..Default::default()
        };
        assert!(analyze(scanned_page, &opt).logos.is_empty());
    }
}
