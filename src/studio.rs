//! CleanPDF Studio: the interactive editor window.
mod canvas;
mod chrome;
mod commands;
mod design;
mod dialogs;
mod direct;
mod editor;
mod files;
mod icons;
mod native;
mod prefs;
mod ribbon;

use crate::{
    edit::{
        cleanup::Options,
        layers::{self, Row},
        objects::{Item, Kind},
        repeats::Match,
        session::Session,
    },
    pdf::Rect,
};
use anyhow::Result;
use canvas::Canvas;
use design::{Design, Theme};
use dialogs::Dialog;
use direct::Direct;
use eframe::egui::{self, Context, Key, Modifiers, ViewportCommand};
use files::Job;
use prefs::{Panel, Prefs, Tab};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

/// How long a notice stays in the status bar, in seconds.
const NOTICE: f64 = 3.5;

/// What the pointer does on the page.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Mode {
    Hand,
    Select,
    Region,
    Text,
    Frame,
    Highlight,
    Note,
    Image,
}
impl Mode {
    fn status(self) -> &'static str {
        match self {
            Self::Hand => "Preview",
            Self::Select => "Select object",
            Self::Region => "Drag to redact",
            Self::Text => "Click or drag to add text",
            Self::Frame => "Draw rectangle",
            Self::Highlight => "Drag to highlight",
            Self::Note => "Click to add a note",
            Self::Image => "Drag to place an image",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum PageScope {
    Current,
    All,
    Odd,
    Even,
    Range,
}
impl PageScope {
    const ALL: [Self; 5] = [Self::Current, Self::All, Self::Odd, Self::Even, Self::Range];
    const NAMES: [&'static str; 5] = [
        "Current page",
        "All pages",
        "Odd pages",
        "Even pages",
        "Range",
    ];
    fn name(self) -> &'static str {
        Self::NAMES[self as usize]
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum FileScope {
    This,
    All,
    Selected,
}
impl FileScope {
    const ALL: [Self; 3] = [Self::This, Self::All, Self::Selected];
    const NAMES: [&'static str; 3] = ["This file", "All files", "Selected files"];
    fn name(self) -> &'static str {
        Self::NAMES[self as usize]
    }
}

struct Repeats {
    query: String,
    mode: Match,
    with_background: bool,
    groups: Vec<Vec<Item>>,
    group: usize,
    hit: usize,
    /// The groups came from "Select similar", not from a text search.
    similar: bool,
}
impl Repeats {
    fn current(&self) -> &[Item] {
        self.groups.get(self.group).map_or(&[], Vec::as_slice)
    }
    fn clear(&mut self) {
        self.groups.clear();
        (self.group, self.hit) = (0, 0);
    }
}

#[derive(Clone, PartialEq)]
struct RowsKey {
    page: usize,
    kind: Kind,
    revision: u64,
    original: bool,
    blocks: bool,
}
struct Layers {
    kind: Kind,
    rows: Vec<Row>,
    selected: Option<usize>,
    key: Option<RowsKey>,
}

#[derive(Default)]
struct Find {
    open: bool,
    focus: bool,
    text: String,
    key: Option<(String, u64, bool)>,
    hits: Vec<(usize, Rect)>,
    at: Option<usize>,
}

struct App {
    design: Design,
    prefs: Prefs,
    docs: Vec<Session>,
    current: Option<usize>,
    /// Folder of the last export.
    output: Option<PathBuf>,
    options: Options,
    tab: Tab,
    mode: Mode,
    scope: PageScope,
    file_scope: FileScope,
    picked: HashSet<PathBuf>,
    ranges: String,
    repeats: Repeats,
    layers: Layers,
    /// Selected drawn area.
    region: Option<usize>,
    find: Find,
    /// Highlighted object: source page and unrotated bounds.
    focus: Option<(usize, Rect)>,
    canvas: Canvas,
    direct: Option<Direct>,
    dialog: Option<Dialog>,
    menu: Option<chrome::Menu>,
    job: Option<Job>,
    status: Option<(String, f64)>,
    folded: bool,
    thumbs: Option<chrome::Thumbs>,
    page_text: Option<String>,
    title: String,
    time: f64,
    closing: bool,
}

type Shortcut = (Modifiers, Key, fn(&mut App));

pub fn run(files: &[PathBuf]) -> Result<()> {
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("CleanPDF")
        .with_inner_size([1340., 850.])
        .with_min_inner_size([990., 640.]);
    if let Some(icon) = icons::window_icon() {
        viewport = viewport.with_icon(icon);
    }
    let options = eframe::NativeOptions {
        viewport,
        centered: true,
        ..Default::default()
    };
    let start = move |cc: &eframe::CreationContext<'_>| {
        let mut app = App::new(&cc.egui_ctx);
        if !files.is_empty() {
            app.open_paths(files);
        }
        Ok(Box::new(app) as Box<dyn eframe::App>)
    };
    eframe::run_native("CleanPDF", options, Box::new(start)).map_err(|e| anyhow::anyhow!("{e}"))
}

impl App {
    fn new(ctx: &Context) -> Self {
        let prefs = Prefs::load();
        design::install_fonts(ctx);
        ctx.options_mut(|o| o.zoom_with_keyboard = false);
        let theme = Theme::new(prefs.dark, prefs.density.icon());
        theme.apply(ctx);
        let mut app = Self {
            design: Design::new(theme),
            docs: Vec::new(),
            current: None,
            output: None,
            options: Options::default(),
            tab: prefs.start,
            mode: Mode::Hand,
            scope: PageScope::Current,
            file_scope: FileScope::This,
            picked: HashSet::new(),
            ranges: String::new(),
            repeats: Repeats {
                query: "Đáp số".into(),
                mode: Match::Smart,
                with_background: true,
                groups: Vec::new(),
                group: 0,
                hit: 0,
                similar: false,
            },
            layers: Layers {
                kind: Kind::Text,
                rows: Vec::new(),
                selected: None,
                key: None,
            },
            region: None,
            find: Find::default(),
            focus: None,
            canvas: Canvas::default(),
            direct: None,
            dialog: None,
            menu: None,
            job: None,
            status: None,
            folded: false,
            thumbs: None,
            page_text: None,
            title: String::new(),
            time: 0.,
            closing: false,
            prefs,
        };
        app.switch_tab(app.tab);
        app
    }

    fn doc(&self) -> Option<&Session> {
        self.docs.get(self.current?)
    }
    fn doc_mut(&mut self) -> Option<&mut Session> {
        self.docs.get_mut(self.current?)
    }

    fn notice(&mut self, text: impl Into<String>) {
        let text = text.into();
        if self.current.is_some() {
            self.status = Some((text, self.time + NOTICE));
        } else {
            native::inform(&text);
        }
    }
    /// Shows a failure instead of passing it on.
    fn attempt(&mut self, work: impl FnOnce(&mut Self) -> Result<()>) {
        if let Err(e) = work(self) {
            native::warn("CleanPDF", &format!("{e:#}"));
        }
    }

    fn save_prefs(&mut self) {
        let saved = self.prefs.save();
        self.attempt(|_| Ok(saved?));
    }
    fn apply_theme(&mut self, ctx: &Context) {
        let theme = Theme::new(self.prefs.dark, self.prefs.density.icon());
        theme.apply(ctx);
        self.design.theme = theme;
    }

    /// Brings everything in step with an edited or newly selected document.
    fn refresh(&mut self, stay: bool) {
        let manual = self.doc().is_none_or(|s| s.state.options.manual);
        if !manual && self.mode == Mode::Region {
            self.mode = Mode::Hand;
        }
        self.repeats.clear();
        self.find.key = None;
        if self.current.is_none() {
            self.find.open = false;
        }
        self.direct = None;
        self.layers.key = None;
        self.canvas.rebind(stay);
    }

    /// Rebuilds the layer list when the page, the kind or the document changed.
    fn update_rows(&mut self) -> Result<()> {
        let kind = self.layers.kind;
        let Some(s) = self.current.and_then(|i| self.docs.get_mut(i)) else {
            self.layers.rows.clear();
            (self.layers.selected, self.layers.key) = (None, None);
            return Ok(());
        };
        let key = RowsKey {
            page: s.page(),
            kind,
            revision: s.revision,
            original: s.original,
            blocks: s.text_blocks,
        };
        if self.layers.key.as_ref() == Some(&key) {
            return Ok(());
        }
        self.direct = None;
        self.layers.selected = None;
        self.layers.rows.clear();
        self.layers.key = Some(key);
        self.layers.rows = layers::rows(s, s.page(), kind)?;
        Ok(())
    }

    fn shortcuts(&mut self, ctx: &Context) {
        const CTRL: Modifiers = Modifiers::CTRL;
        let both = Modifiers::CTRL | Modifiers::SHIFT;
        let typing = ctx.wants_keyboard_input();
        let pressed = |m: Modifiers, k: Key| ctx.input_mut(|i| i.consume_key(m, k));
        let actions: [Shortcut; 18] = [
            (both, Key::O, Self::open_folder),
            (both, Key::B, |a| a.attempt(|_| files::open_batch())),
            (both, Key::S, Self::save_as),
            (CTRL, Key::O, Self::open_files),
            (CTRL, Key::S, Self::save_as),
            (CTRL, Key::F, Self::toggle_find),
            (CTRL, Key::P, Self::print),
            (CTRL, Key::W, Self::close_current),
            (CTRL, Key::F1, |a| a.folded = !a.folded),
            (CTRL, Key::Comma, Self::open_preferences),
            (CTRL, Key::Num0, |a| a.canvas.fit_page()),
            (CTRL, Key::Num1, |a| a.canvas.fit_width()),
            (Modifiers::NONE, Key::F4, Self::toggle_thumbnails),
            (Modifiers::NONE, Key::F3, Self::toggle_documents),
            (Modifiers::NONE, Key::Escape, Self::escape),
            (CTRL, Key::Z, Self::undo),
            (CTRL, Key::Y, Self::redo),
            (Modifiers::NONE, Key::Delete, |a| a.edit_layer(true)),
        ];
        for (modifiers, key, action) in actions {
            // These belong to the text field while one is being used.
            let field = matches!(key, Key::Z | Key::Y | Key::Delete);
            if field && typing || key == Key::Delete && self.direct.is_none() {
                continue;
            }
            if pressed(modifiers, key) && self.commit_inline() {
                action(self);
            }
        }
        if !typing && self.direct.is_some() && pressed(Modifiers::NONE, Key::Enter) {
            self.activate_direct();
        }
    }

    fn escape(&mut self) {
        if self.find.open {
            self.toggle_find();
        } else if self.current.is_some() {
            self.focus = None;
            self.set_mode(Mode::Hand);
        }
    }

    fn undo(&mut self) {
        self.history(false);
    }
    fn redo(&mut self) {
        self.history(true);
    }
    fn history(&mut self, redo: bool) {
        let Some(s) = self.doc_mut() else { return };
        if redo {
            s.redo()
        } else {
            s.undo()
        }
        self.options = s.state.options.clone();
        self.refresh(true);
        if self.tab == Tab::Repeats && !self.repeats.similar {
            self.attempt(Self::scan);
        }
    }

    fn close_requested(&mut self, ctx: &Context) {
        if self.closing || !ctx.input(|i| i.viewport().close_requested()) {
            return;
        }
        let ready = self.job.is_none() && self.commit_inline();
        let dirty = self.docs.iter().any(Session::dirty);
        if ready && (!dirty || native::confirm("Close without exporting unsaved edits?")) {
            self.closing = true;
            self.save_prefs();
        } else {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
        }
    }

    fn update_title(&mut self, ctx: &Context) {
        let title = match self.doc() {
            Some(s) => format!("{}  —  CleanPDF", s.name()),
            None => "CleanPDF".into(),
        };
        if title != self.title {
            ctx.send_viewport_cmd(ViewportCommand::Title(title.clone()));
            self.title = title;
        }
    }

    fn panel_visible(&self) -> bool {
        let wanted = match self.prefs.panel {
            Panel::Auto => self.docs.len() > 1,
            Panel::Show => true,
            Panel::Hide => false,
        };
        self.current.is_some() && self.thumbs.is_none() && wanted
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        self.time = ctx.input(|i| i.time);
        if let Some((_, until)) = self.status {
            if self.time >= until {
                self.status = None;
            } else {
                ctx.request_repaint_after_secs((until - self.time) as f32);
            }
        }
        self.close_requested(ctx);
        let blocked = self.job.is_some() || self.dialog.is_some();
        if !blocked {
            let dropped: Vec<PathBuf> = ctx.input(|i| {
                i.raw
                    .dropped_files
                    .iter()
                    .filter_map(|f| f.path.clone())
                    .collect()
            });
            if !dropped.is_empty() && self.commit_inline() {
                self.open_paths(&dropped);
            }
            self.inline_keys(ctx);
            self.shortcuts(ctx);
        }
        if self.tab == Tab::Layers {
            self.attempt(Self::update_rows);
        }
        self.chrome(ctx);
        self.show_menu(ctx);
        self.show_dialog(ctx);
        self.advance_job(ctx);
        self.update_title(ctx);
    }
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}
