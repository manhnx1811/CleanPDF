//! Opening, closing, exporting, merging and printing documents.
use super::{App, canvas::Canvas, dialogs::Dialog, file_name, native};
use crate::{
    batch,
    edit::{
        cleanup::parse_ranges,
        session::{Export, Session, same_file},
    },
    pdf::{PdfDocument, page},
};
use anyhow::{Context as _, Result, ensure};
use eframe::egui::{self, Context, Id};
use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

/// Export work done per frame before the window is drawn again.
const SLICE: Duration = Duration::from_millis(30);

/// Exports still to run. The window shows progress and stays responsive.
pub struct Job {
    title: &'static str,
    queue: VecDeque<Task>,
    active: Option<(usize, Export)>,
    /// Pages finished in completed tasks.
    done: usize,
    total: usize,
    /// Number of documents, or `None` for a single "Save as".
    batch: Option<usize>,
    errors: Vec<String>,
    /// Name of the last finished file.
    saved: String,
}
struct Task {
    doc: usize,
    only: Option<Vec<usize>>,
    pages: usize,
    to: Destination,
}
enum Destination {
    File(PathBuf),
    /// A numbered name in this folder.
    Folder(PathBuf),
}

pub fn open_batch() -> Result<()> {
    Command::new(std::env::current_exe()?)
        .arg("--batch-ui")
        .spawn()?;
    Ok(())
}

fn free_name(folder: &Path, stem: &str) -> PathBuf {
    let mut path = folder.join(format!("{stem}_clean.pdf"));
    let mut n = 2;
    while path.exists() {
        path = folder.join(format!("{stem}_clean ({n}).pdf"));
        n += 1;
    }
    path
}

fn stem(s: &Session) -> String {
    s.path
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

fn pdfs_in(folder: &Path) -> Vec<PathBuf> {
    let mut found: Vec<_> = walkdir::WalkDir::new(folder)
        .into_iter()
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_file())
        .map(walkdir::DirEntry::into_path)
        .filter(|p| is_pdf(p) && !batch::generated(p))
        .collect();
    found.sort();
    found
}
fn is_pdf(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("pdf"))
}

impl App {
    pub fn open_files(&mut self) {
        let dialog = native::file_dialog("Open PDF")
            .set_directory(&self.prefs.folder)
            .add_filter("PDF documents", &["pdf"]);
        if let Some(files) = dialog.pick_files() {
            self.open_paths(&files);
        }
    }
    pub fn open_folder(&mut self) {
        let dialog = native::file_dialog("Add PDFs from folder").set_directory(&self.prefs.folder);
        if let Some(folder) = dialog.pick_folder() {
            self.open_paths(&[folder]);
        }
    }

    pub fn open_paths(&mut self, paths: &[PathBuf]) {
        let mut files = Vec::new();
        for path in paths {
            let path = std::path::absolute(path).unwrap_or_else(|_| path.clone());
            if path.is_dir() {
                files.extend(pdfs_in(&path));
            } else if is_pdf(&path) {
                files.push(path);
            }
        }
        if files.is_empty() {
            self.notice("No PDF files found.");
            return;
        }
        let (mut errors, mut first) = (Vec::new(), None);
        for path in files {
            match self.open_one(&path) {
                Ok(i) => {
                    first.get_or_insert(i);
                    self.prefs.remember(&path);
                }
                Err(e) => errors.push(format!("{} · {e:#}", file_name(&path))),
            }
        }
        if first.is_some() {
            self.activate(first);
        }
        self.save_prefs();
        Self::warn_all("Could not open", &errors);
    }
    fn open_one(&mut self, path: &Path) -> Result<usize> {
        ensure!(path.is_file(), "File unavailable");
        if let Some(i) = self.docs.iter().position(|s| same_file(&s.path, path)) {
            return Ok(i);
        }
        let mut session = Session::open(path)?;
        session.start_with(self.options.clone());
        self.docs.push(session);
        Ok(self.docs.len() - 1)
    }

    pub fn activate(&mut self, i: Option<usize>) {
        self.current = i.filter(|i| *i < self.docs.len());
        self.region = None;
        self.focus = None;
        self.page_text = None;
        self.canvas = Canvas::with_frames(self.canvas.frames);
        match self.doc().map(|s| s.state.options.clone()) {
            Some(options) => self.options = options,
            None => self.thumbs = None,
        }
        self.refresh(false);
    }

    pub fn close_current(&mut self) {
        if let Some(i) = self.current {
            self.close(i);
        }
    }
    pub fn close(&mut self, i: usize) {
        let s = &self.docs[i];
        if s.dirty() && !native::confirm(&format!("Discard unsaved edits to {}?", s.name())) {
            return;
        }
        self.docs.remove(i);
        let next = match self.current {
            Some(c) if c > i => Some(c - 1),
            Some(c) if c < i => Some(c),
            _ => Some(i.min(self.docs.len().saturating_sub(1))),
        };
        self.activate(next);
    }
    pub fn close_all(&mut self) {
        let dirty = self.docs.iter().any(Session::dirty);
        if !dirty || native::confirm("Discard all unsaved edits?") {
            self.docs.clear();
            self.activate(None);
        }
    }

    pub fn pick_files(&mut self) {
        let rows = self
            .docs
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let on = self.current == Some(i) || self.picked.contains(&s.path);
                (s.path.clone(), on)
            })
            .collect();
        self.dialog = Some(Dialog::Files(rows));
    }

    /// Asks for an export path that is not one of the open source files.
    fn destination(&self, name: &str) -> Result<Option<PathBuf>> {
        let Some(s) = self.doc() else { return Ok(None) };
        let mut dialog = native::file_dialog("Export PDF")
            .set_file_name(name)
            .add_filter("PDF documents", &["pdf"]);
        if let Some(folder) = s.path.parent() {
            dialog = dialog.set_directory(folder);
        }
        let Some(mut path) = dialog.save_file() else {
            return Ok(None);
        };
        if !is_pdf(&path) {
            path.as_mut_os_string().push(".pdf");
        }
        ensure!(
            !self.docs.iter().any(|d| same_file(&d.path, &path)),
            "Choose a name different from any open source PDF."
        );
        Ok(Some(path))
    }

    pub fn save_as(&mut self) {
        self.attempt(|a| {
            let Some(s) = a.doc() else { return Ok(()) };
            if let Some(path) = a.destination(&format!("{}_clean.pdf", stem(s)))? {
                a.save_to(path, None);
            }
            Ok(())
        });
    }
    fn save_to(&mut self, path: PathBuf, only: Option<Vec<usize>>) {
        let (Some(doc), Some(s)) = (self.current, self.doc()) else {
            return;
        };
        let pages = only.as_ref().map_or(s.state.order.len(), Vec::len);
        let task = Task {
            doc,
            only,
            pages,
            to: Destination::File(path),
        };
        self.start_job("Exporting PDF", vec![task], None);
    }
    pub fn export_all(&mut self, beside: bool) {
        if self.docs.is_empty() {
            return;
        }
        let mut folder = None;
        if !beside {
            let dialog =
                native::file_dialog("Export all documents").set_directory(&self.prefs.folder);
            folder = dialog.pick_folder();
            if folder.is_none() {
                return;
            }
        }
        let tasks: Vec<_> = self
            .docs
            .iter()
            .enumerate()
            .map(|(doc, s)| {
                let own = || s.path.parent().unwrap_or(Path::new("")).to_owned();
                Task {
                    doc,
                    only: None,
                    pages: s.state.order.len(),
                    to: Destination::Folder(folder.clone().unwrap_or_else(own)),
                }
            })
            .collect();
        let count = tasks.len();
        self.start_job("Exporting documents", tasks, Some(count));
    }

    fn start_job(&mut self, title: &'static str, tasks: Vec<Task>, batch: Option<usize>) {
        self.job = Some(Job {
            title,
            total: tasks.iter().map(|t| t.pages).sum(),
            queue: tasks.into(),
            active: None,
            done: 0,
            batch,
            errors: Vec::new(),
            saved: String::new(),
        });
    }

    pub fn advance_job(&mut self, ctx: &Context) {
        let Some(mut job) = self.job.take() else {
            return;
        };
        let d = self.design.clone();
        let done = job.done + job.active.as_ref().map_or(0, |(_, e)| e.done);
        let cancel = egui::Modal::new(Id::new("progress"))
            .show(ctx, |ui| {
                ui.set_width(350.);
                ui.label(job.title);
                let part = done as f32 / job.total.max(1) as f32;
                ui.add(
                    egui::ProgressBar::new(part)
                        .fill(d.theme.muted)
                        .text(format!("{done} / {}", job.total)),
                );
                d.push(ui, "Cancel").clicked()
            })
            .inner;
        if cancel {
            self.notice("Canceled");
            return;
        }
        ctx.request_repaint();
        let start = Instant::now();
        while start.elapsed() < SLICE {
            match self.job_step(&mut job) {
                Ok(true) => (),
                Ok(false) => return self.finish_job(&job),
                Err(e) => {
                    let name = job.active.take().map(|(i, _)| self.docs[i].name());
                    job.errors
                        .push(format!("{} · {e:#}", name.unwrap_or_default()));
                }
            }
        }
        self.job = Some(job);
    }
    /// Returns false when nothing is left to do.
    fn job_step(&mut self, job: &mut Job) -> Result<bool> {
        if let Some((doc, export)) = &mut job.active {
            if export.step(&mut self.docs[*doc])? {
                self.output = export.path.parent().map(Path::to_owned);
                job.done += export.done;
                job.saved = file_name(&export.path);
                job.active = None;
            }
            return Ok(true);
        }
        let Some(task) = job.queue.pop_front() else {
            return Ok(false);
        };
        let s = &self.docs[task.doc];
        let path = match task.to {
            Destination::File(path) => path,
            Destination::Folder(folder) => free_name(&folder, &stem(s)),
        };
        let export = s.export(&path, task.only).with_context(|| s.name())?;
        job.active = Some((task.doc, export));
        Ok(true)
    }
    fn finish_job(&mut self, job: &Job) {
        match job.batch {
            Some(count) => {
                self.notice(format!("Exported {} documents", count - job.errors.len()));
                Self::warn_all("Export errors", &job.errors);
            }
            None if job.errors.is_empty() => self.notice(format!("Saved {}", job.saved)),
            None => Self::warn_all("CleanPDF", &job.errors),
        }
    }

    pub fn open_extract(&mut self) {
        if let Some(s) = self.doc() {
            self.dialog = Some(Dialog::Extract((s.index + 1).to_string()));
        }
    }
    pub fn extract(&mut self, pages: &str) -> Result<()> {
        let Some(s) = self.doc() else { return Ok(()) };
        let order: Vec<_> = parse_ranges(pages, s.state.order.len())?
            .into_iter()
            .map(|i| s.state.order[i])
            .collect();
        ensure!(!order.is_empty(), "Select at least one page.");
        if let Some(path) = self.destination(&format!("{}_extract.pdf", stem(s)))? {
            self.save_to(path, Some(order));
        }
        Ok(())
    }

    pub fn merge(&mut self) {
        self.attempt(Self::merge_to_file);
    }
    fn merge_to_file(&mut self) -> Result<()> {
        if self.current.is_none() {
            return Ok(());
        }
        if self.docs.len() < 2 {
            self.notice("Open two or more files to merge.");
            return Ok(());
        }
        let Some(path) = self.destination("Merged.pdf")? else {
            return Ok(());
        };
        let mut merged = PdfDocument::new();
        for s in &mut self.docs {
            let part = s.prepared().with_context(|| s.name())?;
            page::append(&mut merged, &part)?;
        }
        page::write(&merged, &path, 4)?;
        self.output = path.parent().map(Path::to_owned);
        self.notice(format!("Merged {} files", self.docs.len()));
        Ok(())
    }

    pub fn show_output(&mut self) {
        match self.output.clone() {
            Some(folder) => self.attempt(|_| {
                Command::new("explorer.exe").arg(folder).spawn()?;
                Ok(())
            }),
            None => self.notice("No export yet."),
        }
    }

    pub fn print(&mut self) {
        self.attempt(|a| {
            let Some(s) = a.doc_mut() else { return Ok(()) };
            let order = s.state.order.clone();
            let Some(mut printer) = native::Printer::choose(&s.name(), order.len())? else {
                return Ok(());
            };
            let (first, last) = printer.pages;
            for p in &order[first - 1..last] {
                let rendered = s.rendered(*p)?;
                let (w, h) = page::size(&rendered)?;
                let zoom = (4000. / w.max(h)).min(3.);
                printer.page(&page::render(&rendered, zoom)?)?;
            }
            printer.finish()
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_taken_names() {
        let folder = tempfile::tempdir().unwrap();
        assert!(free_name(folder.path(), "Đề").ends_with("Đề_clean.pdf"));
        std::fs::write(folder.path().join("Đề_clean.pdf"), "").unwrap();
        assert!(free_name(folder.path(), "Đề").ends_with("Đề_clean (2).pdf"));
        std::fs::write(folder.path().join("B.PDF"), "").unwrap();
        assert_eq!(pdfs_in(folder.path()), [folder.path().join("B.PDF")]);
    }
}
