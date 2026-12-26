//! Modal dialogs drawn inside the window.
use super::{
    App,
    canvas::texture,
    chrome,
    design::{Design, Number},
    editor::{Editor, Outcome},
    prefs::{Density, Prefs, QUICK, QUICK_LIMIT, Tab},
};
use crate::{
    edit::{
        objects::{Item, Kind},
        session::{Logo, Mark, MarkKind},
        text::{self, Style, TextBox},
    },
    pdf::{Rect, page},
};
use anyhow::{Result, ensure};
use eframe::egui::{
    self, Align, Color32, Context, Frame, Id, Key, Layout, Modifiers, Stroke, StrokeKind,
    TextureHandle, Ui, Vec2, pos2,
    text::{CCursor, CCursorRange},
    vec2,
};
use std::path::PathBuf;

/// Images above this many pixels get no thumbnail.
const THUMB_LIMIT: u64 = 25_000_000;

pub enum Dialog {
    Preferences(Box<PrefsDraft>),
    Text(Box<TextDialog>),
    Logos {
        title: String,
        rows: Vec<LogoRow>,
    },
    Files(Vec<(PathBuf, bool)>),
    Note {
        page: usize,
        bounds: Rect,
        text: String,
    },
    Extract(String),
    Similar {
        item: Box<Item>,
        choice: usize,
    },
}

pub struct PrefsDraft {
    prefs: Prefs,
    pinned: Option<usize>,
    available: Option<usize>,
}
pub struct LogoRow {
    pub logo: Logo,
    pub label: String,
    pub was: bool,
    pub on: bool,
    pub texture: Option<TextureHandle>,
}

/// Where the text dialog stores its result.
pub enum TextTarget {
    Item(Box<Item>),
    /// An added box, or a new one.
    Box(Option<usize>),
}
pub struct TextDialog {
    editor: Editor,
    base: TextBox,
    target: TextTarget,
    page: (f32, f32),
    /// Left, top, width and height in points.
    place: [f32; 4],
    shown: Option<TextBox>,
    preview: Result<TextureHandle, String>,
}

#[derive(Clone, Copy)]
pub enum Similar {
    Text,
    Family,
    Size,
    Color,
    Formatting,
    Fill,
    Dimensions,
}
impl Similar {
    fn choices(kind: Kind) -> &'static [Self] {
        match kind {
            Kind::Text => &[
                Self::Text,
                Self::Family,
                Self::Size,
                Self::Color,
                Self::Formatting,
            ],
            Kind::Fill => &[Self::Fill],
            _ => &[Self::Dimensions],
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Text => "Text",
            Self::Family => "Font family",
            Self::Size => "Font size",
            Self::Color => "Text color",
            Self::Formatting => "Formatting",
            Self::Fill => "Fill color",
            Self::Dimensions => "Image dimensions",
        }
    }
    pub fn same(self, a: &Item, b: &Item) -> bool {
        let style = |i: &Item| i.runs.first().map(|r| r.0).unwrap_or_default();
        let (x, y): (Style, Style) = (style(a), style(b));
        match self {
            Self::Text => a.label.to_lowercase() == b.label.to_lowercase(),
            Self::Family => x.family == y.family,
            Self::Size => x.size == y.size,
            Self::Color => x.color == y.color,
            Self::Formatting => x == y,
            Self::Fill | Self::Dimensions => a.label == b.label,
        }
    }
}

impl Dialog {
    pub fn preferences(prefs: &Prefs) -> Self {
        let draft = PrefsDraft {
            prefs: prefs.clone(),
            pinned: None,
            available: None,
        };
        Self::Preferences(Box::new(draft))
    }
    pub fn text(text: TextBox, target: TextTarget, page: (f32, f32)) -> Self {
        let r = text.rect.scale(page.0, page.1);
        Self::Text(Box::new(TextDialog {
            editor: Editor::new(&text, Id::new("text-dialog")),
            place: [r.x0, r.y0, r.width(), r.height()],
            base: text,
            target,
            page,
            shown: None,
            preview: Err(String::new()),
        }))
    }

    fn title(&self) -> &'static str {
        match self {
            Self::Preferences(_) => "Customize workspace",
            Self::Text(_) => "Edit text",
            Self::Logos { .. } => "Manual watermarks",
            Self::Files(_) => "Choose documents",
            Self::Note { .. } => "Add note",
            Self::Extract(_) => "Extract pages",
            Self::Similar { .. } => "Select similar",
        }
    }
    fn width(&self) -> f32 {
        match self {
            Self::Preferences(_) => 620.,
            Self::Text(_) => 750.,
            Self::Logos { .. } => 490.,
            Self::Files(_) => 430.,
            _ => 340.,
        }
    }

    fn body(&mut self, ui: &mut Ui, d: &Design) -> Option<Outcome> {
        match self {
            Self::Preferences(draft) => {
                draft.show(ui, d);
                None
            }
            Self::Text(dialog) => dialog.show(ui, d),
            Self::Logos { title, rows } => {
                logos(ui, d, title, rows);
                None
            }
            Self::Files(rows) => {
                list(ui, d, "files", 220., |ui| {
                    for (path, on) in rows {
                        let name = super::file_name(path);
                        if d.item(ui, &name, None, *on, 29.).clicked() {
                            *on = !*on;
                        }
                    }
                });
                None
            }
            Self::Note { text, .. } => {
                ui.label("Comment");
                let r = ui.add(
                    egui::TextEdit::multiline(text)
                        .desired_rows(6)
                        .desired_width(f32::INFINITY),
                );
                focus_once(ui, &r);
                None
            }
            Self::Extract(text) => {
                ui.label("Pages (e.g. 1, 3-5)");
                let id = Id::new("extract");
                let width = ui.available_width();
                let (r, entered) = d.input(ui, id, text, "", width, Align::Min);
                if focus_once(ui, &r) {
                    // Typing replaces the suggested page.
                    let mut state = egui::TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
                    let end = CCursor::new(text.chars().count());
                    state
                        .cursor
                        .set_char_range(Some(CCursorRange::two(CCursor::new(0), end)));
                    state.store(ui.ctx(), id);
                }
                entered.then_some(Outcome::Apply)
            }
            Self::Similar { item, choice } => {
                let names: Vec<_> = Similar::choices(item.kind)
                    .iter()
                    .map(|c| c.name())
                    .collect();
                ui.label("Match by");
                let width = ui.available_width();
                if let Some(i) = d.combo(ui, "similar", "", names[*choice], &names, width) {
                    *choice = i;
                }
                None
            }
        }
    }

    fn footer(&mut self, ui: &mut Ui, d: &Design) -> Option<Outcome> {
        let mut outcome = None;
        ui.add_space(4.);
        ui.horizontal(|ui| {
            match self {
                Self::Preferences(draft) => {
                    if d.push(ui, "Reset toolbar").clicked() {
                        draft.prefs.quick = QUICK.map(String::from).to_vec();
                        (draft.pinned, draft.available) = (None, None);
                    }
                }
                Self::Text(dialog) => {
                    let text = match &dialog.preview {
                        Err(e) if !e.is_empty() => e.as_str(),
                        _ => "PDF preview   /   Ctrl+Enter to apply",
                    };
                    ui.add(egui::Label::new(text).truncate());
                }
                _ => (),
            }
            let ready = match self {
                Self::Text(dialog) => dialog.preview.is_ok() && !dialog.editor.is_blank(),
                Self::Note { text, .. } => !text.trim().is_empty(),
                _ => true,
            };
            let primary = matches!(self, Self::Text(_));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_enabled_ui(ready, |ui| {
                    let r = if primary {
                        d.primary(ui, "Apply", None)
                    } else {
                        d.push(ui, "Apply")
                    };
                    if r.clicked() {
                        outcome = Some(Outcome::Apply);
                    }
                });
                if d.push(ui, "Cancel").clicked() {
                    outcome = Some(Outcome::Cancel);
                }
            });
        });
        outcome
    }
}

/// Gives a dialog's field the keyboard when the dialog opens. Returns whether it did.
fn focus_once(ui: &Ui, r: &egui::Response) -> bool {
    if ui.is_sizing_pass() {
        return false;
    }
    let key = r.id.with("shown");
    let pass = ui.ctx().cumulative_pass_nr();
    let last: Option<u64> = ui.data(|m| m.get_temp(key));
    ui.data_mut(|m| m.insert_temp(key, pass));
    let opened = last.is_none_or(|n| n + 1 < pass);
    if opened {
        r.request_focus();
    }
    opened
}

fn list(ui: &mut Ui, d: &Design, id: &str, height: f32, add: impl FnOnce(&mut Ui)) {
    let line = Stroke::new(1_f32, d.theme.edge);
    Frame::new()
        .stroke(line)
        .corner_radius(6)
        .inner_margin(5)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 0.;
            egui::ScrollArea::vertical()
                .id_salt(id)
                .max_height(height)
                .min_scrolled_height(height)
                .auto_shrink(false)
                .show(ui, add);
        });
}

fn logos(ui: &mut Ui, d: &Design, title: &str, rows: &mut [LogoRow]) {
    ui.label(title);
    ui.label("Check images to remove. Uncheck to restore manual removals. Automatic removal still applies when enabled.");
    list(ui, d, "logos", 290., |ui| {
        for row in rows {
            let size = vec2(ui.available_width(), 84.);
            let (rect, r) = ui.allocate_exact_size(size, egui::Sense::click());
            if r.hovered() {
                ui.painter().rect_filled(rect, 4, d.theme.hover);
            }
            d.check_mark(ui, pos2(rect.left() + 14., rect.center().y), row.on);
            let small = u64::from(row.logo.width) * u64::from(row.logo.height) <= THUMB_LIMIT;
            if row.texture.is_none() && small {
                let area = vec2(100., 72.) * ui.ctx().pixels_per_point();
                row.texture = page::image_preview(&row.logo.image, area.x, area.y)
                    .ok()
                    .map(|p| texture(ui.ctx(), "logo", &p));
            }
            let place = egui::Rect::from_min_size(
                pos2(rect.left() + 32., rect.top() + 6.),
                vec2(100., 72.),
            );
            if let Some(image) = &row.texture {
                let full = egui::Rect::from_min_max(pos2(0., 0.), pos2(1., 1.));
                ui.painter().image(image.id(), place, full, Color32::WHITE);
            }
            let line = Stroke::new(1_f32, d.theme.edge);
            ui.painter()
                .rect_stroke(place, 0, line, StrokeKind::Outside);
            let text = rect.with_min_x(place.right() + 12.);
            super::design::elided(ui.painter(), text, &row.label, d.theme.fg);
            if r.clicked() {
                row.on = !row.on;
            }
        }
    });
}

impl PrefsDraft {
    fn show(&mut self, ui: &mut Ui, d: &Design) {
        let p = &mut self.prefs;
        ui.horizontal(|ui| {
            ui.label("Theme");
            let now = if p.dark { "Dark" } else { "Light" };
            if let Some(i) = d.combo(ui, "theme", "", now, &["Light", "Dark"], 90.) {
                p.dark = i == 1;
            }
            ui.add_space(10.);
            ui.label("Icons");
            let names = Density::ALL.map(Density::name);
            if let Some(i) = d.combo(ui, "density", "", p.density.name(), &names, 110.) {
                p.density = Density::ALL[i];
            }
            ui.add_space(10.);
            ui.label("Start tab");
            let names = Tab::ALL.map(Tab::name);
            if let Some(i) = d.combo(ui, "start", "", p.start.name(), &names, 120.) {
                p.start = Tab::ALL[i];
            }
        });
        ui.label("Quick actions");
        let icon = |name: &str| chrome::QUICK.iter().find(|q| q.0 == name).map(|q| q.1);
        let mut rest: Vec<&str> = chrome::QUICK.iter().map(|q| q.0).collect();
        rest.retain(|n| !p.quick.iter().any(|q| q == n));
        let side = d.theme.size + 16.;
        let width = (ui.available_width() - side - 20.) / 2.;
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(width);
                ui.label(format!("Pinned · up to {QUICK_LIMIT}"));
                list(ui, d, "pinned", 200., |ui| {
                    for (i, name) in p.quick.iter().enumerate() {
                        if d.item(ui, name, icon(name), self.pinned == Some(i), 29.)
                            .clicked()
                        {
                            self.pinned = Some(i);
                        }
                    }
                });
            });
            ui.vertical(|ui| {
                ui.set_width(side);
                ui.add_space(40.);
                if d.tool(ui, "arrow-left", "Add", false).clicked()
                    && p.quick.len() < QUICK_LIMIT
                    && let Some(name) = self.available.take().and_then(|i| rest.get(i))
                {
                    p.quick.push((*name).into());
                }
                let pinned = self.pinned.filter(|i| *i < p.quick.len());
                if d.tool(ui, "arrow-right", "Remove", false).clicked()
                    && let Some(i) = pinned
                {
                    p.quick.remove(i);
                    self.pinned = None;
                }
                if d.tool(ui, "arrow-up", "Move up", false).clicked()
                    && let Some(i) = pinned.filter(|i| *i > 0)
                {
                    p.quick.swap(i, i - 1);
                    self.pinned = Some(i - 1);
                }
                if d.tool(ui, "arrow-down", "Move down", false).clicked()
                    && let Some(i) = pinned.filter(|i| i + 1 < p.quick.len())
                {
                    p.quick.swap(i, i + 1);
                    self.pinned = Some(i + 1);
                }
            });
            ui.vertical(|ui| {
                ui.set_width(width);
                ui.label("Available");
                list(ui, d, "available", 200., |ui| {
                    for (i, name) in rest.iter().enumerate() {
                        let on = self.available == Some(i);
                        if d.item(ui, name, icon(name), on, 29.).clicked() {
                            self.available = Some(i);
                        }
                    }
                });
            });
        });
    }
}

impl TextDialog {
    fn show(&mut self, ui: &mut Ui, d: &Design) -> Option<Outcome> {
        let outcome = self.editor.shortcuts(ui.ctx());
        self.editor.controls(ui, d, false);
        ui.separator();
        ui.horizontal(|ui| {
            let limit = [self.page.0, self.page.1, self.page.0, self.page.1];
            for (i, name) in ["X", "Y", "Width", "Height"].into_iter().enumerate() {
                if i == 2 {
                    ui.add_space(15.);
                }
                ui.label(name);
                let spec = Number {
                    min: 0.,
                    max: limit[i],
                    decimals: 3,
                    suffix: "",
                    width: 80.,
                };
                let id = Id::new(("text-place", i));
                if let Some(v) = d.number(ui, id, name, self.place[i], spec) {
                    self.place[i] = v;
                }
            }
            ui.label("pt");
        });
        let line = Stroke::new(1_f32, d.theme.edge);
        let sheet = Frame::new()
            .fill(Color32::WHITE)
            .stroke(line)
            .corner_radius(6)
            .inner_margin(7);
        sheet.show(ui, |ui| {
            ui.set_width(ui.available_width());
            egui::ScrollArea::vertical()
                .id_salt("text-area")
                .max_height(150.)
                .min_scrolled_height(150.)
                .auto_shrink(false)
                .show(ui, |ui| {
                    let width = ui.available_width();
                    self.editor.show(ui, 96. / 72., width, true);
                });
        });
        let text = self.value();
        if self.shown.as_ref() != Some(&text) {
            self.preview = self.render(ui.ctx(), &text).map_err(|e| format!("{e:#}"));
            self.shown = Some(text);
        }
        let (area, _) =
            ui.allocate_exact_size(vec2(ui.available_width(), 130.), egui::Sense::hover());
        ui.painter().rect_filled(area, 0, d.theme.canvas);
        if let Ok(image) = &self.preview {
            let size: Vec2 = image.size_vec2() / ui.ctx().pixels_per_point();
            let place = egui::Rect::from_center_size(area.center(), size);
            let full = egui::Rect::from_min_max(pos2(0., 0.), pos2(1., 1.));
            ui.painter().image(image.id(), place, full, Color32::WHITE);
        }
        outcome.filter(|o| *o == Outcome::Cancel || self.preview.is_ok() && !self.editor.is_blank())
    }

    fn value(&self) -> TextBox {
        let [x, y, w, h] = self.place;
        let mut text = self.editor.apply_to(&self.base);
        text.rect = Rect::new(x, y, x + w, y + h).scale(1. / self.page.0, 1. / self.page.1);
        text
    }
    fn render(&self, ctx: &Context, text: &TextBox) -> Result<TextureHandle> {
        let [x, y, w, h] = self.place;
        let (pw, ph) = self.page;
        ensure!(
            w >= 1. && h >= 1. && x + w <= pw + 0.002 && y + h <= ph + 0.002,
            "Keep the box inside the page."
        );
        let zoom = 3_f32.min(690. / w).min(120. / h) * ctx.pixels_per_point();
        Ok(texture(
            ctx,
            "text-preview",
            &text::preview(text, w, h, zoom)?,
        ))
    }
}

impl App {
    pub fn show_dialog(&mut self, ctx: &Context) {
        let Some(mut dialog) = self.dialog.take() else {
            return;
        };
        let d = self.design.clone();
        let frame = Frame::window(&ctx.style()).inner_margin(16);
        let outcome = egui::Modal::new(Id::new("dialog"))
            .frame(frame)
            .show(ctx, |ui| {
                ui.set_width(dialog.width().min(ctx.screen_rect().width() - 60.));
                ui.label(
                    egui::RichText::new(dialog.title())
                        .font(egui::FontId::new(15., super::design::semibold())),
                );
                ui.add_space(4.);
                let first = dialog.body(ui, &d);
                dialog.footer(ui, &d).or(first)
            })
            .inner;
        let popup = ctx.memory(|m| m.any_popup_open());
        let escape = !popup && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
        match outcome {
            Some(Outcome::Apply) => self.apply_dialog(ctx, dialog),
            Some(Outcome::Cancel) => (),
            None if escape => (),
            None => self.dialog = Some(dialog),
        }
    }

    fn apply_dialog(&mut self, ctx: &Context, dialog: Dialog) {
        match dialog {
            Dialog::Preferences(draft) => {
                self.prefs = draft.prefs;
                self.apply_theme(ctx);
                self.save_prefs();
            }
            Dialog::Text(dialog) => {
                let text = dialog.value();
                self.attempt(|a| a.save_text(text, &dialog.target));
            }
            Dialog::Logos { rows, .. } => self.attempt(|a| a.apply_logos(&rows)),
            Dialog::Files(rows) => {
                self.picked = rows.into_iter().filter(|r| r.1).map(|r| r.0).collect();
            }
            Dialog::Note { page, bounds, text } => {
                let kind = MarkKind::Note(text);
                self.attempt(|a| a.add_mark(Mark { page, kind, bounds }));
            }
            Dialog::Extract(pages) => self.attempt(|a| a.extract(&pages)),
            Dialog::Similar { item, choice } => {
                let by = Similar::choices(item.kind)[choice];
                self.attempt(|a| a.select_similar(&item, by));
            }
        }
    }
}
