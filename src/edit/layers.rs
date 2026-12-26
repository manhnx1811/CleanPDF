//! What can be picked on a page: the layer lists and hit testing.
use super::{
    blocks,
    cleanup::EdgeMode,
    objects::{Item, Kind, Replacement, items},
    session::{MarkKind, Session},
};
use crate::pdf::{Rect, page};
use anyhow::Result;
use std::collections::{HashMap, HashSet};

#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    /// Position in `state.marks`.
    Mark(usize),
    /// Position in `state.boxes`.
    Box(usize),
    Item(Box<Item>),
}

/// `bounds` are in unrotated page coordinates.
#[derive(Clone, Debug)]
pub struct Row {
    pub target: Target,
    pub bounds: Rect,
    pub title: String,
}

pub fn kind_name(kind: Kind) -> (&'static str, &'static str) {
    match kind {
        Kind::Markup => ("Markup", "highlighter"),
        Kind::Box => ("Text box", "square-pen"),
        Kind::Text => ("Text", "type"),
        Kind::Fill => ("Background", "paint-bucket"),
        Kind::Image => ("Image", "image"),
    }
}
pub fn mark_name(kind: &MarkKind) -> (&'static str, &'static str) {
    match kind {
        MarkKind::Note(_) => ("Note", "message-square-plus"),
        MarkKind::Image(_) => ("Placed image", "image-plus"),
        MarkKind::Frame => ("Rectangle", "square"),
        MarkKind::Highlight => ("Highlight", "highlighter"),
    }
}

fn rounded(r: &Rect) -> [i32; 4] {
    r.edges().map(|v| (v * 10.).round_ties_even() as i32)
}

pub fn rows(s: &mut Session, p: usize, kind: Kind) -> Result<Vec<Row>> {
    match kind {
        Kind::Box => {
            let boxes = s
                .state
                .boxes
                .iter()
                .enumerate()
                .filter(|(_, b)| b.page == p);
            return Ok(boxes
                .map(|(i, b)| Row {
                    target: Target::Box(i),
                    bounds: s.box_bounds(b),
                    title: b.text(),
                })
                .collect());
        }
        Kind::Markup => {
            let marks = s
                .state
                .marks
                .iter()
                .enumerate()
                .filter(|(_, m)| m.page == p);
            return Ok(marks
                .map(|(i, m)| {
                    let r = m.bounds;
                    let note = matches!(m.kind, MarkKind::Note(_));
                    Row {
                        target: Target::Mark(i),
                        bounds: if note {
                            Rect::new(r.x0, r.y0, r.x0 + 20., r.y0 + 20.)
                        } else {
                            r
                        },
                        title: mark_name(&m.kind).0.into(),
                    }
                })
                .collect());
        }
        _ => {}
    }
    let mut found = items(&mut page::load(&s.source, p)?, p, kind)?;
    if kind == Kind::Text && s.text_blocks {
        let locked = if s.original {
            HashSet::new()
        } else {
            locked_lines(s, p, &found)?
        };
        found = blocks::join(found, &locked);
    }
    Ok(found
        .into_iter()
        .map(|item| {
            let change = s.state.changes.get(&item.key()).filter(|_| !s.original);
            let mut title = if kind == Kind::Image {
                format!("Image {}", item.label)
            } else {
                item.label.clone()
            };
            let mut bounds = item.bounds;
            match change.map(|c| (&c.replacement, c.bounds)) {
                None => {}
                Some((None, _)) => title = format!("Deleted · {title}"),
                Some((Some(Replacement::Text(text)), _)) => {
                    title = text.text();
                    bounds = s.box_bounds(text);
                }
                Some((Some(_), moved)) => {
                    bounds = moved.unwrap_or(bounds);
                    title = format!("Modified · {title}");
                }
            }
            Row {
                target: Target::Item(Box::new(item)),
                bounds,
                title,
            }
        })
        .collect())
}

/// Lines that are changed or cleaned already, so they cannot join a paragraph.
fn locked_lines(s: &mut Session, p: usize, lines: &[Item]) -> Result<HashSet<super::objects::Key>> {
    let mut locked: HashSet<_> = s.state.changes.keys().copied().collect();
    let mut areas = blocks::partly_changed(&s.state, p);
    areas.extend(s.active_regions(p).into_iter().map(|(_, r)| r));
    let covered = |i: &&Item| areas.iter().any(|r| r.intersects(&i.bounds));
    locked.extend(lines.iter().filter(covered).map(Item::key));
    if s.state.options.mode != EdgeMode::Off {
        let visible: HashSet<_> = page::lines(&mut s.rendered(p)?)?
            .iter()
            .map(|l| rounded(&l.bounds))
            .collect();
        let gone = |i: &&Item| !visible.contains(&rounded(&i.bounds));
        locked.extend(lines.iter().filter(gone).map(Item::key));
    }
    Ok(locked)
}

/// Something under the pointer. `bounds` are in displayed page coordinates.
#[derive(Clone, Debug)]
pub struct Hit {
    pub kind: Kind,
    pub target: Target,
    pub bounds: Rect,
    pub label: String,
    pub icon: &'static str,
    pub title: String,
    /// Only the outline can be picked.
    pub frame: bool,
}

pub struct LayerMap {
    hits: Vec<Hit>,
}

impl LayerMap {
    pub fn new(s: &mut Session, p: usize) -> Result<Self> {
        let mut rendered = s.rendered(p)?;
        let images: HashSet<_> = page::images(&mut rendered)?
            .iter()
            .map(|i| rounded(&i.bounds))
            .collect();
        let mut text = HashMap::<i32, Vec<Rect>>::new();
        for line in page::lines(&mut rendered)? {
            text.entry(line.bounds.y0 as i32)
                .or_default()
                .push(line.bounds);
        }
        drop(rendered);
        let cleared: Vec<Rect> = s
            .state
            .changes
            .values()
            .filter(|c| c.item.page == p && c.clear_fill)
            .filter_map(|c| c.item.background)
            .collect();
        let view = s.view(p);
        let (w, h) = s.page_size(p);
        let sheet = Rect::new(0., 0., w, h);
        let mut entries = Vec::new();
        for kind in [Kind::Markup, Kind::Box, Kind::Text, Kind::Fill, Kind::Image] {
            let added = matches!(kind, Kind::Box | Kind::Markup);
            if s.original && added || !s.original && s.state.hidden.contains(&(p, kind)) {
                continue;
            }
            for (order, row) in rows(s, p, kind)?.into_iter().enumerate() {
                let raw = row.bounds;
                if raw.is_empty() || !raw.edges().iter().all(|v| v.is_finite()) {
                    continue;
                }
                let (mut label, mut icon) = kind_name(kind);
                let mut lines = 0;
                let mut frame = false;
                match &row.target {
                    Target::Mark(i) => {
                        let mark = &s.state.marks[*i].kind;
                        (label, icon) = mark_name(mark);
                        frame = *mark == MarkKind::Frame;
                    }
                    Target::Item(item) => {
                        if !item.members.is_empty() {
                            icon = "align-left";
                            lines = item.members.len();
                        }
                        let change = s.state.changes.get(&item.key());
                        let gone = match change {
                            Some(c) => c.replacement.is_none(),
                            None => match kind {
                                Kind::Fill => cleared.contains(&raw),
                                Kind::Image => !images.contains(&rounded(&raw)),
                                _ => !(raw.y0 as i32 - 1..=raw.y0 as i32 + 1)
                                    .filter_map(|y| text.get(&y))
                                    .flatten()
                                    .any(|r| (r.y0 - raw.y0).abs() < 1. && r.intersects(&raw)),
                            },
                        };
                        if !s.original && gone {
                            continue;
                        }
                    }
                    Target::Box(_) => {}
                }
                let bounds = raw.transform(&view).intersect(&sheet);
                if bounds.is_empty() {
                    continue;
                }
                let label = if lines > 0 {
                    format!("Text block · {lines} lines")
                } else {
                    label.to_owned()
                };
                let hit = Hit {
                    kind,
                    target: row.target,
                    bounds,
                    label,
                    icon,
                    title: row.title,
                    frame,
                };
                entries.push((order, hit));
            }
        }
        // Topmost kind, then the smallest, then the one drawn last.
        entries.sort_by(|(i, a), (j, b)| {
            a.kind
                .cmp(&b.kind)
                .then(a.bounds.area().total_cmp(&b.bounds.area()))
                .then(j.cmp(i))
        });
        Ok(Self {
            hits: entries.into_iter().map(|e| e.1).collect(),
        })
    }

    /// Everything under the point, best match first.
    pub fn at(&self, x: f32, y: f32, zoom: f32) -> impl Iterator<Item = &Hit> {
        self.hits.iter().filter(move |hit| {
            let r = hit.bounds;
            let inside = r.x0 <= x && x <= r.x1 && r.y0 <= y && y <= r.y1;
            let edge = (x - r.x0).min(r.x1 - x).min(y - r.y0).min(r.y1 - y) * zoom;
            inside && (!hit.frame || edge <= 5.)
        })
    }
}
