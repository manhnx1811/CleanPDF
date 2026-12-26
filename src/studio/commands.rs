//! Edits started from the toolbar or the page.
use super::{
    App, Mode,
    dialogs::{Dialog, LogoRow, Similar, TextTarget},
    native,
    prefs::Tab,
};
use crate::{
    edit::{
        blocks,
        cleanup::{Options, Region},
        layers::{self, Hit, Target},
        objects::{Change, Item, Kind, Replacement, editable_box, items},
        repeats,
        session::{Mark, MarkKind},
        text::{FONTS, TextBox},
    },
    pdf::{Rect, geom::apply, page},
};
use anyhow::{Context, Result, ensure};
use std::{
    collections::{BTreeSet, HashMap},
    sync::Arc,
};

const NEW_BOX: (f32, f32) = (220., 52.);

pub fn read_image(title: &str) -> Result<Option<Arc<[u8]>>> {
    let dialog = native::file_dialog(title).add_filter("Images", &["jpg", "jpeg", "png"]);
    let Some(path) = dialog.pick_file() else {
        return Ok(None);
    };
    let data = std::fs::read(&path).with_context(|| path.display().to_string())?;
    Ok(Some(data.into()))
}

impl App {
    /// Changes the cleanup options of every document in scope.
    pub fn set_option(&mut self, change: impl Fn(&mut Options)) {
        change(&mut self.options);
        let targets = self.targets();
        self.attempt(|a| {
            for i in targets {
                a.docs[i].edit(|state| {
                    change(&mut state.options);
                    Ok(())
                })?;
            }
            Ok(())
        });
        self.refresh(true);
    }

    /// Scrolls to an object and outlines it. `bounds` are unrotated.
    pub fn show_object(&mut self, p: usize, bounds: Rect) {
        let Some(s) = self.doc() else { return };
        let Some(i) = s.state.order.iter().position(|n| *n == p) else {
            return;
        };
        let shown = bounds.transform(&s.view(p));
        self.focus = Some((p, bounds));
        self.canvas.goto(i, Some(shown));
    }

    // Repeats

    pub fn scan(&mut self) -> Result<()> {
        self.leave_original();
        self.repeats.similar = false;
        self.repeats.clear();
        self.focus = None;
        let (query, mode) = (self.repeats.query.clone(), self.repeats.mode);
        let Some(s) = self.doc_mut() else {
            return Ok(());
        };
        self.repeats.groups = repeats::scan(s, &query, mode)?;
        if !self.repeats.groups.is_empty() {
            self.visit(0);
        } else if mode == repeats::Match::Smart {
            self.notice("No matches. Try Whole line or Exact text.");
        } else {
            self.notice("No matches found.");
        }
        Ok(())
    }

    pub fn visit(&mut self, step: isize) {
        let count = self.repeats.current().len() as isize;
        if count == 0 {
            return;
        }
        self.repeats.hit = (self.repeats.hit as isize + step).rem_euclid(count) as usize;
        let item = &self.repeats.current()[self.repeats.hit];
        let (p, bounds) = (item.page, item.bounds);
        self.show_object(p, bounds);
    }

    /// Picks the match under a click, or searches for the clicked text.
    pub fn repeat_at(&mut self, x: f32, y: f32) -> Result<()> {
        let Some(s) = self.doc() else { return Ok(()) };
        let p = s.page();
        let mut group = self.repeats.current().iter();
        if let Some(i) = group.position(|o| o.page == p && o.bounds.contains(x, y)) {
            self.focus = Some((p, self.repeats.current()[i].bounds));
            self.repeats.hit = i;
            return Ok(());
        }
        let found = items(&mut page::load(&s.source, p)?, p, Kind::Text)?
            .into_iter()
            .find(|o| o.bounds.contains(x, y) && repeats::available(s, o));
        if let Some(item) = found {
            self.repeats.query = item.label;
            self.repeats.mode = repeats::Match::Smart;
            self.scan()?;
        }
        Ok(())
    }

    pub fn remove_matches(&mut self, single: bool) -> Result<()> {
        let (g, hit) = (self.repeats.group, self.repeats.hit);
        let mut group = self.repeats.current().to_vec();
        if group.is_empty() {
            return Ok(());
        }
        if single {
            group = vec![group.swap_remove(hit)];
        }
        let clear_fill = self.repeats.with_background;
        let pages: Vec<usize> = group
            .iter()
            .map(|o| o.page)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        if group.len() > 1 {
            let fills = group
                .iter()
                .filter(|o| clear_fill && o.background.is_some())
                .count();
            let mut text = format!("Remove {} matches on {} pages", group.len(), pages.len());
            if fills > 0 {
                text += &format!(" and {fills} matching backgrounds");
            }
            if !native::confirm(&(text + "?")) {
                return Ok(());
            }
        }
        let Some(s) = self.doc_mut() else {
            return Ok(());
        };
        s.edit_checked(&pages, |state| {
            for item in &group {
                if item.members.is_empty() {
                    let change = Change {
                        clear_fill,
                        ..Change::new(item.clone(), None)
                    };
                    state.changes.insert(item.key(), change);
                } else {
                    blocks::write(state, item, None);
                }
            }
            Ok(())
        })?;
        let removed = group.len();
        let mut left = std::mem::take(&mut self.repeats.groups);
        if single && left[g].len() > 1 {
            left[g].remove(hit);
        } else {
            left.remove(g);
        }
        self.refresh(true);
        let group = g.min(left.len().saturating_sub(1));
        self.repeats.groups = left;
        self.repeats.group = group;
        self.repeats.hit = if single && group == g { hit } else { 0 };
        self.repeats.hit %= self.repeats.current().len().max(1);
        self.visit(0);
        self.notice(format!("Removed {removed} matches"));
        Ok(())
    }

    pub fn open_similar(&mut self) {
        let row = self.layers.selected.and_then(|i| self.layers.rows.get(i));
        let Some(Target::Item(item)) = row.map(|r| &r.target) else {
            self.notice("Select existing text, a fill or an image.");
            return;
        };
        self.dialog = Some(Dialog::Similar {
            item: item.clone(),
            choice: 0,
        });
    }
    pub fn select_similar(&mut self, item: &Item, by: Similar) -> Result<()> {
        let kind = item.kind;
        let Some(s) = self.doc_mut() else {
            return Ok(());
        };
        let mut group = Vec::new();
        for p in s.state.order.clone() {
            for row in layers::rows(s, p, kind)? {
                if let Target::Item(o) = row.target
                    && by.same(item, &o)
                    && repeats::available(s, &o)
                {
                    group.push(*o);
                }
            }
        }
        if group.is_empty() {
            self.notice("No matching unedited objects.");
            return Ok(());
        }
        let count = group.len();
        self.switch_tab(Tab::Repeats);
        self.repeats.clear();
        self.repeats.similar = true;
        self.repeats.groups = vec![group];
        self.repeats.query.clear();
        self.repeats.with_background = false;
        self.visit(0);
        self.notice(format!("{count} matches by {}", by.name().to_lowercase()));
        Ok(())
    }

    // Find

    pub fn find_next(&mut self, step: isize) -> Result<()> {
        let text = self.find.text.trim().to_owned();
        let Some(s) = self.current.and_then(|i| self.docs.get_mut(i)) else {
            return Ok(());
        };
        if text.is_empty() {
            return Ok(());
        }
        let key = Some((text, s.revision, s.original));
        if self.find.key != key {
            self.find.hits.clear();
            self.find.at = None;
            for p in s.state.order.clone() {
                let hits = page::search(&mut s.rendered(p)?, self.find.text.trim())?;
                self.find.hits.extend(hits.into_iter().map(|r| (p, r)));
            }
            self.find.key = key;
        }
        let count = self.find.hits.len();
        if count == 0 {
            self.notice("No matches found.");
            return Ok(());
        }
        let at = match self.find.at {
            Some(i) => (i as isize + step).rem_euclid(count as isize) as usize,
            None if step > 0 => 0,
            None => count - 1,
        };
        self.find.at = Some(at);
        let (p, bounds) = self.find.hits[at];
        self.show_object(p, bounds);
        self.notice(format!("{} of {count}", at + 1));
        Ok(())
    }

    // Layers

    pub fn select_hit(&mut self, index: usize, hit: &Hit) {
        let Some(s) = self.doc_mut() else { return };
        s.index = index;
        self.layers.kind = hit.kind;
        self.switch_tab(Tab::Layers);
        self.attempt(Self::update_rows);
        let same = |t: &Target| match (t, &hit.target) {
            (Target::Item(a), Target::Item(b)) => a.key() == b.key(),
            (a, b) => a == b,
        };
        if let Some(i) = self.layers.rows.iter().position(|r| same(&r.target)) {
            self.pick_layer(i, false);
        }
    }

    pub fn pick_layer(&mut self, i: usize, reveal: bool) {
        self.attempt(Self::update_rows);
        let Some(bounds) = self.layers.rows.get(i).map(|r| r.bounds) else {
            return;
        };
        let Some(p) = self.doc().map(|s| s.page()) else {
            return;
        };
        self.layers.selected = Some(i);
        if reveal {
            self.show_object(p, bounds);
        }
        self.focus = Some((p, bounds));
        self.attempt(|a| a.show_tools(false));
    }

    pub fn toggle_layer(&mut self) -> Result<()> {
        let kind = self.layers.kind;
        let Some(s) = self.doc_mut() else {
            return Ok(());
        };
        let p = s.page();
        s.edit_checked(&[p], |state| {
            if !state.hidden.remove(&(p, kind)) {
                state.hidden.insert((p, kind));
            }
            Ok(())
        })?;
        self.refresh(true);
        Ok(())
    }

    /// Edits or deletes the selected object.
    pub fn edit_layer(&mut self, delete: bool) {
        self.attempt(|a| a.edit_selected(delete));
    }
    fn edit_selected(&mut self, delete: bool) -> Result<()> {
        let target = self
            .layers
            .selected
            .and_then(|i| self.layers.rows.get(i))
            .map(|r| r.target.clone());
        let Some(target) = target else {
            self.notice("Select an object first.");
            return Ok(());
        };
        let Some(s) = self.doc_mut() else {
            return Ok(());
        };
        let item = match target {
            Target::Box(i) if delete => {
                s.edit(|state| {
                    state.boxes.remove(i);
                    Ok(())
                })?;
                self.refresh(true);
                return Ok(());
            }
            Target::Box(i) => {
                let text = s.state.boxes[i].clone();
                return self.open_text(text, TextTarget::Box(Some(i)));
            }
            Target::Mark(i) => {
                if delete {
                    s.edit(|state| {
                        state.marks.remove(i);
                        Ok(())
                    })?;
                    self.refresh(true);
                } else if let Some(i) = self.layers.selected {
                    self.pick_layer(i, true);
                }
                return Ok(());
            }
            Target::Item(item) => *item,
        };
        let previous = s.state.changes.get(&item.key()).cloned();
        let old = previous.as_ref().and_then(|c| c.replacement.clone());
        let replacement = match item.kind {
            _ if delete => None,
            Kind::Text => {
                let text = match old {
                    Some(Replacement::Text(text)) => text,
                    _ => editable_box(&page::load(&s.source, item.page)?, &item)?,
                };
                return self.open_text(text, TextTarget::Item(Box::new(item)));
            }
            Kind::Image => match read_image("Replace image")? {
                Some(data) => Some(Replacement::Image(data)),
                None => return Ok(()),
            },
            _ => {
                let now = match old {
                    Some(Replacement::Color(c)) => Some(c),
                    _ => page::parse_hex(&item.label),
                };
                match native::pick_color(now.unwrap_or([255; 3])) {
                    Some(c) => Some(Replacement::Color(c)),
                    None => return Ok(()),
                }
            }
        };
        let bounds = previous.and_then(|c| c.bounds);
        let Some(s) = self.doc_mut() else {
            return Ok(());
        };
        s.edit_checked(&[item.page], |state| {
            state.hidden.remove(&(item.page, item.kind));
            if item.kind == Kind::Text {
                blocks::write(state, &item, None);
            } else {
                let change = Change {
                    bounds,
                    ..Change::new(item.clone(), replacement)
                };
                state.changes.insert(item.key(), change);
            }
            Ok(())
        })?;
        self.refresh(true);
        Ok(())
    }

    /// Stores the text box dialog's result.
    pub fn save_text(&mut self, text: TextBox, target: &TextTarget) -> Result<()> {
        let Some(s) = self.doc_mut() else {
            return Ok(());
        };
        let p = text.page;
        s.edit_checked(&[p], |state| {
            match target {
                TextTarget::Item(item) => {
                    blocks::write(state, item, Some(text));
                    state.hidden.remove(&(p, Kind::Text));
                }
                TextTarget::Box(at) => {
                    match at {
                        Some(i) => state.boxes[*i] = text,
                        None => state.boxes.push(text),
                    }
                    state.hidden.remove(&(p, Kind::Box));
                }
            }
            Ok(())
        })?;
        self.refresh(true);
        Ok(())
    }

    // Drawing

    /// Uses the active drawing tool. `r` is in displayed page coordinates.
    pub fn draw_shape(&mut self, index: usize, r: Rect) -> Result<()> {
        let Some(s) = self.doc() else { return Ok(()) };
        let p = s.state.order[index];
        let (w, h) = s.page_size(p);
        let tiny = r.width() < 3. || r.height() < 3.;
        let back = s.unview(p);
        let raw = r.transform(&back);
        if self.mode == Mode::Text {
            let mut r = r;
            if tiny {
                let (x, y) = apply(&back, r.x0, r.y0);
                let under = |b: &TextBox| b.page == p && s.box_bounds(b).contains(x, y);
                if let Some(i) = s.state.boxes.iter().rposition(under) {
                    let text = s.state.boxes[i].clone();
                    return self.open_text(text, TextTarget::Box(Some(i)));
                }
                r.x1 = (r.x0 + NEW_BOX.0).min(w);
                r.y1 = (r.y0 + NEW_BOX.1).min(h);
            }
            let mut text = TextBox::new(p, r.scale(1. / w, 1. / h), Vec::new());
            text.turn = s.state.rotation.get(&p).copied().unwrap_or(0);
            return self.open_text(text, TextTarget::Box(None));
        }
        if tiny && self.mode != Mode::Note {
            return Ok(());
        }
        let kind = match self.mode {
            Mode::Region => return self.add_region(index, p, raw),
            Mode::Note => {
                self.dialog = Some(Dialog::Note {
                    page: p,
                    bounds: raw,
                    text: String::new(),
                });
                return Ok(());
            }
            Mode::Image => match read_image("Insert image")? {
                Some(data) => MarkKind::Image(data),
                None => return Ok(()),
            },
            Mode::Highlight => MarkKind::Highlight,
            Mode::Frame => MarkKind::Frame,
            Mode::Hand | Mode::Select | Mode::Text => return Ok(()),
        };
        self.add_mark(Mark {
            page: p,
            kind,
            bounds: raw,
        })
    }

    pub fn add_mark(&mut self, mark: Mark) -> Result<()> {
        let Some(s) = self.doc_mut() else {
            return Ok(());
        };
        let p = mark.page;
        s.edit_checked(&[p], |state| {
            state.marks.push(mark);
            state.hidden.remove(&(p, Kind::Markup));
            Ok(())
        })?;
        self.refresh(true);
        Ok(())
    }

    fn add_region(&mut self, index: usize, p: usize, raw: Rect) -> Result<()> {
        let Some(s) = self.doc() else { return Ok(()) };
        let (w, h) = s.source_size(p);
        let rect = raw.transform(&s.source_view(p)).scale(1. / w, 1. / h);
        let mut plans = Vec::new();
        for i in self.targets() {
            plans.push((i, self.scoped_pages(&self.docs[i], index)?));
        }
        for (i, pages) in plans.into_iter().filter(|(_, pages)| !pages.is_empty()) {
            let pages = pages.into_iter().collect();
            self.docs[i].edit(|state| {
                state.options.manual = true;
                state.regions.push(Region { pages, rect });
                Ok(())
            })?;
            if Some(i) == self.current {
                self.region = Some(self.docs[i].state.regions.len() - 1);
            }
        }
        self.refresh(true);
        Ok(())
    }

    pub fn delete_regions(&mut self, all: bool) {
        let region = self.region;
        self.attempt(|a| {
            let Some(s) = a.doc_mut() else { return Ok(()) };
            s.edit(|state| {
                if all {
                    state.regions.clear();
                } else if let Some(i) = region.filter(|i| *i < state.regions.len()) {
                    state.regions.remove(i);
                }
                Ok(())
            })
        });
        self.region = None;
        self.refresh(true);
    }

    // Watermark images

    pub fn choose_logos(&mut self) -> Result<()> {
        let (scope, files) = (self.scope.name(), self.file_scope.name());
        let Some(s) = self.doc_mut() else {
            return Ok(());
        };
        let p = s.page();
        let found = s.logo_candidates(p)?;
        if found.is_empty() {
            self.notice("No separate images. Use Draw area for a scan.");
            return Ok(());
        }
        let automatic = s.watermarks()?;
        let chosen = s.state.logos.get(&p).cloned().unwrap_or_default();
        let title = format!("Page {}   /   {scope}   /   {files}", s.index + 1);
        let rows = found
            .into_iter()
            .map(|(xref, logo)| {
                let mut label = format!("Image {xref}    {} × {}", logo.width, logo.height);
                if automatic.contains(&xref) {
                    label += "    ·  Auto";
                }
                let was = chosen.contains(&xref);
                LogoRow {
                    logo,
                    label,
                    was,
                    on: was,
                    texture: None,
                }
            })
            .collect();
        self.dialog = Some(Dialog::Logos { title, rows });
        Ok(())
    }

    pub fn apply_logos(&mut self, rows: &[LogoRow]) -> Result<()> {
        let changes: HashMap<_, _> = rows
            .iter()
            .filter(|r| r.on != r.was)
            .map(|r| (r.logo.digest, r.on))
            .collect();
        let Some(s) = self.doc().filter(|_| !changes.is_empty()) else {
            return Ok(());
        };
        let index = s.index;
        let scan = !page::has_text(&page::load(&s.source, s.page())?)?;
        const WARNING: &str = "This page may be a scan. Removing the entire image can also remove its text. Continue?";
        if scan && changes.values().any(|on| *on) && !native::confirm(WARNING) {
            return Ok(());
        }
        let mut plans = Vec::new();
        for i in self.targets() {
            let mut updates = Vec::new();
            for p in self.scoped_pages(&self.docs[i], index)? {
                let old = self.docs[i]
                    .state
                    .logos
                    .get(&p)
                    .cloned()
                    .unwrap_or_default();
                let mut images = old.clone();
                for (xref, logo) in self.docs[i].logo_candidates(p)? {
                    match changes.get(&logo.digest) {
                        Some(true) => _ = images.insert(xref),
                        Some(false) => _ = images.remove(&xref),
                        None => (),
                    }
                }
                if images != old {
                    updates.push((p, images));
                }
            }
            plans.push((i, updates));
        }
        let count: usize = plans.iter().map(|p| p.1.len()).sum();
        for (i, updates) in plans.into_iter().filter(|p| !p.1.is_empty()) {
            self.docs[i].edit(|state| {
                state.options.manual = true;
                for (p, images) in updates {
                    if images.is_empty() {
                        state.logos.remove(&p);
                    } else {
                        state.logos.insert(p, images);
                    }
                }
                Ok(())
            })?;
        }
        self.refresh(true);
        let unit = if count == 1 { "page" } else { "pages" };
        self.notice(format!("Updated manual watermarks on {count} {unit}."));
        Ok(())
    }

    // Pages

    pub fn rotate(&mut self, degrees: i32) {
        self.attempt(|a| {
            let Some(s) = a.doc_mut() else { return Ok(()) };
            let p = s.page();
            s.rotate(&[p], degrees)
        });
        self.refresh(false);
    }
    pub fn move_page(&mut self, to: usize) -> Result<()> {
        let Some(s) = self.doc_mut().filter(|s| to < s.state.order.len()) else {
            return Ok(());
        };
        let from = s.index;
        s.edit(|state| {
            let p = state.order.remove(from);
            state.order.insert(to, p);
            Ok(())
        })?;
        s.index = to;
        self.refresh(false);
        Ok(())
    }
    pub fn delete_page(&mut self) -> Result<()> {
        let Some(s) = self.doc_mut() else {
            return Ok(());
        };
        ensure!(
            s.state.order.len() > 1,
            "A PDF must keep at least one page."
        );
        let i = s.index;
        s.edit(|state| {
            state.order.remove(i);
            Ok(())
        })?;
        self.refresh(false);
        Ok(())
    }

    pub fn open_text(&mut self, text: TextBox, target: TextTarget) -> Result<()> {
        ensure!(
            !FONTS.is_empty(),
            "Install Times New Roman or Arial with all four font styles."
        );
        let Some(s) = self.doc() else { return Ok(()) };
        self.dialog = Some(Dialog::text(text.clone(), target, s.box_page(&text)));
        Ok(())
    }
}
