//! One open PDF: its edits, undo history, preview and export.
//!
//! The source file is only ever read. Edits live in [`State`] and are replayed on a
//! fresh copy for the preview and for every export.
use super::{
    cleanup::{self, EdgeMode, Options, Region},
    objects::{self, Change, Key, Kind},
    text::{self, TextBox},
};
use crate::pdf::{
    PdfDocument, PdfPage, Rect,
    geom::{derotation_matrix, rotation_matrix},
    page::{self, Digest},
};
use anyhow::{Context, Result, ensure};
use indexmap::IndexMap;
use mupdf::Matrix;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    path::{Path, PathBuf},
    sync::Arc,
};

const HISTORY: usize = 50;

#[derive(Clone, Debug, PartialEq)]
pub enum MarkKind {
    Highlight,
    Note(String),
    Image(Arc<[u8]>),
    Frame,
}
/// `bounds` are in unrotated page coordinates.
#[derive(Clone, Debug, PartialEq)]
pub struct Mark {
    pub page: usize,
    pub kind: MarkKind,
    pub bounds: Rect,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    /// Source pages in their new order.
    pub order: Vec<usize>,
    pub rotation: BTreeMap<usize, i32>,
    pub changes: IndexMap<Key, Change>,
    pub hidden: BTreeSet<(usize, Kind)>,
    pub regions: Vec<Region>,
    pub logos: BTreeMap<usize, BTreeSet<i32>>,
    pub boxes: Vec<TextBox>,
    pub marks: Vec<Mark>,
    pub options: Options,
}

#[derive(Clone, Debug)]
struct Geometry {
    rotation: i32,
    /// Unrotated size.
    width: f32,
    height: f32,
}

pub struct Session {
    pub path: PathBuf,
    pub source: PdfDocument,
    pub state: State,
    /// Position in `state.order`.
    pub index: usize,
    /// Show the source without edits.
    pub original: bool,
    /// Join lines into paragraphs.
    pub text_blocks: bool,
    pub saved: Option<PathBuf>,
    /// Changes whenever the rendered pages may look different.
    pub revision: u64,
    saved_state: State,
    history: Vec<(State, usize)>,
    future: Vec<(State, usize)>,
    geometry: Vec<Geometry>,
    watermarks: Option<BTreeSet<i32>>,
    edges: Option<Vec<Vec<Rect>>>,
    digests: HashMap<i32, Digest>,
    preview: Option<PdfDocument>,
    ready: HashSet<usize>,
}

impl Session {
    pub fn open(path: &Path) -> Result<Self> {
        let path = std::path::absolute(path)?;
        let source = page::open(&path)?;
        let mut geometry = Vec::new();
        for p in 0..page::page_count(&source)? {
            let page = page::load(&source, p)?;
            let (w, h) = page::size(&page)?;
            let rotation = page::rotation(&page)?;
            let (width, height) = if rotation % 180 == 0 { (w, h) } else { (h, w) };
            geometry.push(Geometry {
                rotation,
                width,
                height,
            });
        }
        let state = State {
            order: (0..geometry.len()).collect(),
            ..Default::default()
        };
        Ok(Self {
            path,
            source,
            saved_state: state.clone(),
            state,
            index: 0,
            original: false,
            text_blocks: false,
            saved: None,
            revision: 0,
            history: Vec::new(),
            future: Vec::new(),
            geometry,
            watermarks: None,
            edges: None,
            digests: HashMap::new(),
            preview: None,
            ready: HashSet::new(),
        })
    }

    /// Sets the cleanup options a new document starts with. Not an edit.
    pub fn start_with(&mut self, options: Options) {
        self.state.options = options.clone();
        self.saved_state.options = options;
    }

    pub fn name(&self) -> String {
        self.path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    }
    pub fn dirty(&self) -> bool {
        self.state != self.saved_state
    }
    /// Source page number of the current page.
    pub fn page(&self) -> usize {
        self.state.order[self.index]
    }
    pub fn source_pages(&self) -> usize {
        self.geometry.len()
    }
    pub fn can_undo(&self) -> bool {
        !self.history.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.future.is_empty()
    }

    pub fn reset(&mut self) {
        self.preview = None;
        self.ready.clear();
        self.index = self.index.min(self.state.order.len().saturating_sub(1));
        self.original = false;
        self.revision += 1;
    }

    /// Runs one undoable edit. Everything is restored when it fails.
    pub fn edit<T>(&mut self, work: impl FnOnce(&mut State) -> Result<T>) -> Result<T> {
        let before = (self.state.clone(), self.index);
        let result = work(&mut self.state).and_then(|value| {
            ensure!(!self.state.order.is_empty(), "Keep at least one page.");
            Ok(value)
        });
        if result.is_err() {
            (self.state, self.index) = before;
        } else if before.0 != self.state {
            self.history.push(before);
            let extra = self.history.len().saturating_sub(HISTORY);
            self.history.drain(..extra);
            self.future.clear();
            self.reset();
        }
        result
    }

    /// Like [`Self::edit`], and also undone when one of `pages` can no longer be built.
    pub fn edit_checked<T>(
        &mut self,
        pages: &[usize],
        work: impl FnOnce(&mut State) -> Result<T>,
    ) -> Result<T> {
        let revision = self.revision;
        let future = std::mem::take(&mut self.future);
        let result = self.edit(work);
        if self.revision == revision {
            self.future = future;
            return result;
        }
        let value = result?;
        let built = pages.iter().try_for_each(|p| self.rendered(*p).map(drop));
        if let Err(e) = built {
            if let Some(before) = self.history.pop() {
                self.swap(before);
            }
            self.future = future;
            return Err(e);
        }
        Ok(value)
    }

    pub fn undo(&mut self) {
        if let Some(previous) = self.history.pop() {
            let current = self.swap(previous);
            self.future.push(current);
        }
    }
    pub fn redo(&mut self) {
        if let Some(next) = self.future.pop() {
            let current = self.swap(next);
            self.history.push(current);
        }
    }
    fn swap(&mut self, (state, index): (State, usize)) -> (State, usize) {
        let current = (std::mem::replace(&mut self.state, state), self.index);
        self.index = index;
        self.reset();
        current
    }

    /// Images removed automatically.
    pub fn watermarks(&mut self) -> Result<BTreeSet<i32>> {
        if !self.state.options.effective().watermark {
            return Ok(BTreeSet::new());
        }
        if self.watermarks.is_none() {
            self.watermarks = Some(cleanup::detect_watermarks(&self.source)?);
        }
        Ok(self.watermarks.clone().unwrap_or_default())
    }

    fn prepare(&mut self, doc: &mut PdfDocument, p: usize) -> Result<()> {
        let options = self.state.options.effective();
        let mut watermarks = self.watermarks()?;
        if options.mode == EdgeMode::Auto && self.edges.is_none() {
            self.edges = Some(cleanup::detect_edges(&self.source)?);
        }
        let state = &self.state;
        let mut target = page::load(doc, p)?;

        let manual = state
            .logos
            .get(&p)
            .filter(|_| options.manual)
            .cloned()
            .unwrap_or_default();
        let targets: BTreeSet<i32> = watermarks.union(&manual).copied().collect();
        if !targets.is_empty() {
            let removed = page::detach_images(doc, &target, &targets)?;
            ensure!(
                manual.is_subset(&removed),
                "Could not isolate this image on the selected page."
            );
            watermarks.retain(|x| !removed.contains(x));
            target = page::load(doc, p)?;
        }

        let (w, h) = page::size(&target)?;
        let found = self.edges.as_ref().map(|e| e[p].as_slice());
        let mut areas = cleanup::edge_areas(w, h, found, &options);
        if options.manual {
            let drawn = state.regions.iter().filter(|r| r.pages.contains(&p));
            areas.extend(drawn.map(|r| r.rect.scale(w, h)));
        }
        cleanup::cover(doc, &mut target, &areas, &options)?;
        cleanup::remove_nested_images(&mut target, &watermarks)?;

        let hidden: BTreeSet<Kind> = state
            .hidden
            .iter()
            .filter(|(n, _)| *n == p)
            .map(|(_, k)| *k)
            .collect();
        let changes: Vec<_> = state
            .changes
            .values()
            .filter(|c| c.item.page == p)
            .collect();
        objects::apply(doc, &mut target, &changes, &hidden)?;
        if !hidden.contains(&Kind::Box) {
            for text in state.boxes.iter().filter(|b| b.page == p) {
                text::draw(doc, &mut target, text)?;
            }
        }
        let turn = state.rotation.get(&p).copied().unwrap_or(0);
        if turn != 0 {
            target.set_rotation((page::rotation(&target)? + turn).rem_euclid(360))?;
        }
        if hidden.contains(&Kind::Markup) {
            return Ok(());
        }
        for mark in state.marks.iter().filter(|m| m.page == p) {
            let r = mark.bounds;
            match &mark.kind {
                MarkKind::Highlight => page::highlight(&mut target, r)?,
                MarkKind::Note(text) => page::note(&mut target, r.x0, r.y0, text)?,
                MarkKind::Image(data) => page::place_image(doc, &mut target, r, data, true)?,
                MarkKind::Frame => page::draw(doc, &mut target, |shape| {
                    page::stroke_rect(shape, &r, [0.; 3], 1.2)
                })?,
            }
        }
        Ok(())
    }

    /// The page as it will be exported, or the source page while comparing.
    pub fn rendered(&mut self, p: usize) -> Result<PdfPage> {
        if self.original {
            return page::load(&self.source, p);
        }
        let mut doc = match self.preview.take() {
            Some(doc) => doc,
            None => page::open(&self.path)?,
        };
        if !self.ready.contains(&p) {
            if let Err(e) = self.prepare(&mut doc, p) {
                // The scratch copy is half edited. Start again from the file.
                self.ready.clear();
                return Err(e);
            }
            self.ready.insert(p);
        }
        let page = page::load(&doc, p);
        self.preview = Some(doc);
        page
    }

    fn turned(&self, p: usize) -> i32 {
        let extra = self.state.rotation.get(&p).copied().unwrap_or(0);
        self.geometry[p].rotation + if self.original { 0 } else { extra }
    }
    fn displayed(&self, p: usize, degrees: i32) -> (f32, f32) {
        let g = &self.geometry[p];
        if degrees % 180 == 0 {
            (g.width, g.height)
        } else {
            (g.height, g.width)
        }
    }
    /// Size of the page on screen.
    pub fn page_size(&self, p: usize) -> (f32, f32) {
        self.displayed(p, self.turned(p))
    }
    /// Unrotated page to screen page.
    pub fn view(&self, p: usize) -> Matrix {
        let g = &self.geometry[p];
        rotation_matrix(self.turned(p), g.width, g.height)
    }
    pub fn unview(&self, p: usize) -> Matrix {
        let g = &self.geometry[p];
        derotation_matrix(self.turned(p), g.width, g.height)
    }
    /// Size of the page as stored, before the user rotated it.
    pub fn source_size(&self, p: usize) -> (f32, f32) {
        self.displayed(p, self.geometry[p].rotation)
    }
    pub fn source_unview(&self, p: usize) -> Matrix {
        let g = &self.geometry[p];
        derotation_matrix(g.rotation, g.width, g.height)
    }
    pub fn source_view(&self, p: usize) -> Matrix {
        let g = &self.geometry[p];
        rotation_matrix(g.rotation, g.width, g.height)
    }

    /// Page size a text box was laid out against.
    pub fn box_page(&self, text: &TextBox) -> (f32, f32) {
        self.displayed(text.page, self.geometry[text.page].rotation + text.turn)
    }
    /// Text box in unrotated page coordinates.
    pub fn box_bounds(&self, text: &TextBox) -> Rect {
        let (w, h) = self.box_page(text);
        let g = &self.geometry[text.page];
        let back = derotation_matrix(g.rotation + text.turn, g.width, g.height);
        text.rect.scale(w, h).transform(&back)
    }

    /// Drawn areas on this page: position in `state.regions` and unrotated bounds.
    pub fn active_regions(&self, p: usize) -> Vec<(usize, Rect)> {
        if !self.state.options.manual {
            return Vec::new();
        }
        let (w, h) = self.source_size(p);
        let back = self.source_unview(p);
        let regions = self.state.regions.iter().enumerate();
        regions
            .filter(|(_, r)| r.pages.contains(&p))
            .map(|(i, r)| (i, r.rect.scale(w, h).transform(&back)))
            .collect()
    }

    /// Header and footer areas removed from this page, in unrotated coordinates.
    pub fn edge_regions(&self, p: usize) -> Vec<Rect> {
        let (w, h) = self.source_size(p);
        let back = self.source_unview(p);
        let found = self.edges.as_ref().map(|e| e[p].as_slice());
        let options = self.state.options.effective();
        let areas = cleanup::edge_areas(w, h, found, &options);
        areas.iter().map(|r| r.transform(&back)).collect()
    }

    /// Images the user can remove by hand, once per image, keyed by xref.
    pub fn logo_candidates(&mut self, p: usize) -> Result<BTreeMap<i32, Logo>> {
        let mut page = page::load(&self.source, p)?;
        let allowed: BTreeSet<i32> = page::direct_images(&page)?.into_values().collect();
        let mut out = BTreeMap::new();
        for placed in page::identified_images(&mut page)? {
            let Some(xref) = placed.xref.filter(|x| allowed.contains(x)) else {
                continue;
            };
            let digest = match self.digests.get(&xref) {
                Some(d) => *d,
                None => *self
                    .digests
                    .entry(xref)
                    .or_insert(page::digest(&placed.image)?),
            };
            let logo = Logo {
                width: placed.width,
                height: placed.height,
                digest,
                image: placed.image,
            };
            out.insert(xref, logo);
        }
        Ok(out)
    }

    pub fn rotate(&mut self, pages: &[usize], degrees: i32) -> Result<()> {
        self.edit(|state| {
            for p in pages {
                let turn = state.rotation.entry(*p).or_default();
                *turn = (*turn + degrees).rem_euclid(360);
            }
            state.rotation.retain(|_, turn| *turn != 0);
            Ok(())
        })
    }

    /// Starts an export. `only` picks source pages; `None` exports the whole document.
    pub fn export(&self, path: &Path, only: Option<Vec<usize>>) -> Result<Export> {
        let path = std::path::absolute(path)?;
        ensure!(
            !same_file(&path, &self.path),
            "Save a separate copy to preserve the source PDF."
        );
        let whole = only.is_none();
        let order = only.unwrap_or_else(|| self.state.order.clone());
        ensure!(!order.is_empty(), "No pages selected.");
        Ok(Export {
            doc: page::open(&self.path)?,
            path,
            order,
            whole,
            done: 0,
        })
    }

    /// The whole edited document, ready to be merged into another.
    pub fn prepared(&mut self) -> Result<PdfDocument> {
        let mut doc = page::open(&self.path)?;
        for p in self.state.order.clone() {
            self.prepare(&mut doc, p)
                .with_context(|| format!("Page {}", p + 1))?;
        }
        page::reorder(&mut doc, &self.state.order)?;
        Ok(doc)
    }

    #[cfg(test)]
    pub fn export_now(&mut self, path: &Path, only: Option<Vec<usize>>) -> Result<()> {
        let mut export = self.export(path, only)?;
        while !export.step(self)? {}
        Ok(())
    }
}

/// True for the same existing file, whatever its spelling.
pub fn same_file(a: &Path, b: &Path) -> bool {
    a == b
        || a.canonicalize()
            .ok()
            .zip(b.canonicalize().ok())
            .is_some_and(|(a, b)| a == b)
}

pub struct Logo {
    pub width: u32,
    pub height: u32,
    pub digest: Digest,
    pub image: mupdf::Image,
}

/// An export that advances one page at a time, so the window stays responsive.
pub struct Export {
    doc: PdfDocument,
    pub path: PathBuf,
    pub order: Vec<usize>,
    whole: bool,
    pub done: usize,
}

impl Export {
    /// Returns true once the file is in place. Dropping it earlier leaves no file behind.
    pub fn step(&mut self, session: &mut Session) -> Result<bool> {
        if let Some(p) = self.order.get(self.done) {
            session
                .prepare(&mut self.doc, *p)
                .with_context(|| format!("Page {}", p + 1))?;
            self.done += 1;
            return Ok(false);
        }
        if !self.order.iter().copied().eq(0..session.source_pages()) {
            page::reorder(&mut self.doc, &self.order)?;
        }
        page::write(&self.doc, &self.path, 4)?;
        if self.whole {
            session.saved = Some(self.path.clone());
            session.saved_state = session.state.clone();
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edit::objects::{Replacement, editable_box, items};
    use tempfile::tempdir;

    /// Three pages of text, written to a temporary file.
    fn sample(folder: &Path) -> PathBuf {
        let path = folder.join("sample.pdf");
        let mut doc = PdfDocument::new();
        for p in 0..3 {
            let mut sheet = doc.new_page(mupdf::Size::new(400., 600.)).unwrap();
            let runs = vec![(text::Style::default(), format!("Fructose {p}"))];
            let place = Rect::new(0.1, 0.4, 0.9, 0.6);
            text::draw(&mut doc, &mut sheet, &TextBox::new(p, place, runs)).unwrap();
        }
        page::write(&doc, &path, 0).unwrap();
        path
    }

    fn words(doc: &PdfDocument, p: usize) -> String {
        let lines = page::lines(&mut page::load(doc, p).unwrap()).unwrap();
        let spans = lines.iter().flat_map(|l| &l.spans);
        spans.map(|s| s.text.as_str()).collect()
    }

    #[test]
    fn edits_reach_the_export_and_can_be_undone() {
        let folder = tempdir().unwrap();
        let to = folder.path().join("out.pdf");
        let from = sample(folder.path());
        let source = std::fs::read(&from).unwrap();
        let mut s = Session::open(&from).unwrap();
        let item = items(&mut page::load(&s.source, 0).unwrap(), 0, Kind::Text)
            .unwrap()
            .into_iter()
            .find(|i| i.label.contains("Fructose"))
            .unwrap();
        let mut text = editable_box(&page::load(&s.source, 0).unwrap(), &item).unwrap();
        text.runs = vec![(text.runs[0].0, "Đã sửa".into())];
        s.edit_checked(&[0], |state| {
            let change = Change::new(item.clone(), Some(Replacement::Text(text)));
            state.changes.insert(item.key(), change);
            state.order.truncate(2);
            Ok(())
        })
        .unwrap();
        assert!(s.dirty());
        s.export_now(&to, None).unwrap();
        assert!(!s.dirty());

        let saved = page::open(&to).unwrap();
        assert_eq!(saved.page_count().unwrap(), 2);
        let after = words(&saved, 0);
        assert!(after.contains("Đã sửa") && !after.contains("Fructose"));
        assert_eq!(std::fs::read(&from).unwrap(), source);

        s.undo();
        assert!(s.state.changes.is_empty() && s.state.order.len() == 3);
        s.redo();
        assert_eq!(s.state.changes.len(), 1);
    }

    #[test]
    fn an_edit_that_cannot_be_drawn_is_rolled_back() {
        let folder = tempdir().unwrap();
        let mut s = Session::open(&sample(folder.path())).unwrap();
        let result = s.edit_checked(&[0], |state| {
            let kind = MarkKind::Image(Arc::from(&b"not an image"[..]));
            let bounds = Rect::new(10., 10., 90., 90.);
            state.marks.push(Mark {
                page: 0,
                kind,
                bounds,
            });
            Ok(())
        });
        assert!(result.is_err());
        assert!(s.state.marks.is_empty() && !s.dirty());
    }
}
