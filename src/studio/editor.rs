//! Rich text editing: a styled buffer kept in step with egui's plain text widget,
//! and the two rows of formatting controls.
use super::{
    design::{Design, Number, document_font},
    native,
};
use crate::edit::text::{Align, Anchor, FONTS, Runs, Style, TextBox, to_runs};
use eframe::egui::{
    self, Color32, FontId, Galley, Id, Key, Modifiers, Rect, Stroke, Ui, text::LayoutJob, vec2,
};
use std::{ops::Range, sync::Arc};

const UNDO: usize = 200;
/// Typing pauses longer than this start a new undo step, in seconds.
const PAUSE: f64 = 1.;

#[derive(Clone, PartialEq)]
struct Content {
    chars: Vec<(char, Style)>,
    align: Align,
    anchor: Anchor,
    spacing: f32,
}

impl Content {
    fn text(&self) -> String {
        self.chars.iter().map(|c| c.0).collect()
    }

    /// Follows an edit made to the plain text. New characters take `style`.
    fn sync(&mut self, text: &str, style: Style) {
        let new: Vec<char> = text.chars().collect();
        let old = &self.chars;
        let same = |(a, b): &(&(char, Style), &char)| a.0 == **b;
        let start = old.iter().zip(&new).take_while(same).count();
        let end = old[start..]
            .iter()
            .rev()
            .zip(new[start..].iter().rev())
            .take_while(same)
            .count();
        let added = new[start..new.len() - end].iter().map(|c| (*c, style));
        self.chars.splice(start..old.len() - end, added);
    }
}

/// What to do after the formatting rows were shown.
#[derive(Clone, Copy, PartialEq)]
pub enum Outcome {
    Apply,
    Cancel,
}

pub struct Editor {
    content: Content,
    original: Content,
    /// Style for the next typed character when it differs from its neighbour.
    typing: Option<Style>,
    selection: Range<usize>,
    undo: Vec<Content>,
    redo: Vec<Content>,
    last_edit: f64,
    last_length: usize,
    focus: bool,
    id: Id,
}

impl Editor {
    pub fn new(text: &TextBox, id: Id) -> Self {
        let chars = text
            .runs
            .iter()
            .flat_map(|(s, t)| t.chars().map(|c| (c, *s)))
            .collect();
        let content = Content {
            chars,
            align: text.align,
            anchor: text.anchor,
            spacing: text.spacing,
        };
        Self {
            selection: 0..content.chars.len(),
            last_length: content.chars.len(),
            original: content.clone(),
            content,
            typing: None,
            undo: Vec::new(),
            redo: Vec::new(),
            last_edit: f64::NEG_INFINITY,
            focus: true,
            id,
        }
    }

    pub fn is_blank(&self) -> bool {
        self.content.chars.iter().all(|c| c.0.is_whitespace())
    }
    pub fn modified(&self) -> bool {
        self.content != self.original
    }
    pub fn runs(&self) -> Runs {
        to_runs(self.content.chars.iter().copied())
    }
    /// `text` with the edited content and paragraph settings.
    pub fn apply_to(&self, text: &TextBox) -> TextBox {
        TextBox {
            runs: self.runs(),
            align: self.content.align,
            anchor: self.content.anchor,
            spacing: self.content.spacing,
            ..text.clone()
        }
    }

    fn current(&self) -> Style {
        let at = if self.selection.is_empty() {
            self.selection.start.saturating_sub(1)
        } else {
            self.selection.start
        };
        let chars = &self.content.chars;
        self.typing
            .or_else(|| chars.get(at).or(chars.last()).map(|c| c.1))
            .unwrap_or_default()
    }

    fn remember(&mut self) {
        self.undo.push(self.content.clone());
        if self.undo.len() > UNDO {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.last_edit = f64::NEG_INFINITY;
    }
    fn step(&mut self, back: bool) {
        let (from, to) = if back {
            (&mut self.undo, &mut self.redo)
        } else {
            (&mut self.redo, &mut self.undo)
        };
        if let Some(content) = from.pop() {
            to.push(std::mem::replace(&mut self.content, content));
            let end = self.content.chars.len();
            self.selection = self.selection.start.min(end)..self.selection.end.min(end);
            self.last_length = end;
            self.last_edit = f64::NEG_INFINITY;
            self.typing = None;
        }
        self.focus = true;
    }

    /// Changes the style of the selection, or of everything when nothing is selected.
    fn restyle(&mut self, change: impl Fn(&mut Style)) {
        self.focus = true;
        if self.content.chars.is_empty() {
            let mut style = self.current();
            change(&mut style);
            self.typing = Some(style);
            return;
        }
        self.remember();
        let range = self.target();
        for (_, style) in &mut self.content.chars[range] {
            change(style);
        }
        self.typing = None;
    }
    fn target(&self) -> Range<usize> {
        if self.selection.is_empty() {
            0..self.content.chars.len()
        } else {
            self.selection.clone()
        }
    }
    fn recase(&mut self, upper: bool) {
        self.focus = true;
        self.remember();
        let range = self.target();
        let changed: Vec<_> = self.content.chars[range.clone()]
            .iter()
            .flat_map(|(c, s)| {
                let text: String = if upper {
                    c.to_uppercase().collect()
                } else {
                    c.to_lowercase().collect()
                };
                text.chars().map(|c| (c, *s)).collect::<Vec<_>>()
            })
            .collect();
        if !self.selection.is_empty() {
            self.selection.end = range.start + changed.len();
        }
        self.content.chars.splice(range, changed);
        self.last_length = self.content.chars.len();
    }
    fn paragraph(&mut self, change: impl FnOnce(&mut Content)) {
        self.remember();
        change(&mut self.content);
        self.focus = true;
    }

    /// Shortcuts that must win over the text widget. Call before `show`.
    pub fn shortcuts(&mut self, ctx: &egui::Context) -> Option<Outcome> {
        let pressed = |m: Modifiers, k: Key| ctx.input_mut(|i| i.consume_key(m, k));
        if pressed(Modifiers::CTRL | Modifiers::SHIFT, Key::Z) || pressed(Modifiers::CTRL, Key::Y) {
            self.step(false);
        }
        if pressed(Modifiers::CTRL, Key::Z) {
            self.step(true);
        }
        let style = self.current();
        if pressed(Modifiers::CTRL, Key::B) {
            self.restyle(|s| s.bold = !style.bold);
        }
        if pressed(Modifiers::CTRL, Key::I) {
            self.restyle(|s| s.italic = !style.italic);
        }
        if pressed(Modifiers::CTRL, Key::U) {
            self.restyle(|s| s.underline = !style.underline);
        }
        if pressed(Modifiers::CTRL, Key::Enter) {
            return Some(Outcome::Apply);
        }
        pressed(Modifiers::NONE, Key::Escape).then_some(Outcome::Cancel)
    }

    /// Height of the text on screen.
    pub fn height(&self, ctx: &egui::Context, zoom: f32, width: f32, wrap: bool) -> f32 {
        let limit = if wrap { width } else { f32::INFINITY };
        layout(ctx, &self.content, zoom, limit, width).size().y
    }

    /// The text area itself.
    pub fn show(&mut self, ui: &mut Ui, zoom: f32, width: f32, wrap: bool) {
        // The text lies on paper in both themes.
        let visuals = ui.visuals_mut();
        visuals.selection.bg_fill = Color32::from_gray(0xc4);
        visuals.text_cursor.stroke = egui::Stroke::new(1.2_f32, Color32::BLACK);
        let ctx = ui.ctx().clone();
        let style = self.current();
        // A sizing pass is thrown away together with the focus requested in it.
        if self.focus && !ui.is_sizing_pass() {
            let mut state = egui::TextEdit::load_state(&ctx, self.id).unwrap_or_default();
            let cursor = |i| egui::text::CCursor::new(i);
            state
                .cursor
                .set_char_range(Some(egui::text::CCursorRange::two(
                    cursor(self.selection.start),
                    cursor(self.selection.end),
                )));
            state.store(&ctx, self.id);
            ctx.memory_mut(|m| m.request_focus(self.id));
            self.focus = false;
        }
        let before = self.content.clone();
        let mut text = before.text();
        let limit = if wrap { width } else { f32::INFINITY };
        let mut layouter = |ui: &Ui, text: &str, _: f32| {
            let mut content = before.clone();
            content.sync(text, style);
            layout(ui.ctx(), &content, zoom, limit, width)
        };
        let output = egui::TextEdit::multiline(&mut text)
            .id(self.id)
            .frame(false)
            .margin(0)
            .desired_width(width)
            .desired_rows(1)
            .clip_text(false)
            .lock_focus(true)
            .layouter(&mut layouter)
            .show(ui);
        if output.response.changed() {
            self.content.sync(&text, style);
            let now = ui.input(|i| i.time);
            let length = self.content.chars.len();
            if now - self.last_edit > PAUSE || length.abs_diff(self.last_length) > 1 {
                self.undo.push(before);
                self.redo.clear();
            }
            (self.last_edit, self.last_length) = (now, length);
        }
        if let Some(range) = output.cursor_range {
            let (a, b) = (range.primary.ccursor.index, range.secondary.ccursor.index);
            let selection = a.min(b)..a.max(b);
            if selection != self.selection {
                // Keep a chosen typing style while characters are being typed with it.
                if !output.response.changed() {
                    self.typing = None;
                }
                self.selection = selection;
            }
        }
    }

    /// Both rows of formatting controls. `extra` adds the apply and cancel buttons.
    pub fn controls(&mut self, ui: &mut Ui, d: &Design, extra: bool) -> Option<Outcome> {
        let mut outcome = None;
        let style = self.current();
        ui.spacing_mut().item_spacing.x = 2.;
        ui.horizontal(|ui| {
            let families: Vec<_> = FONTS.iter().map(|f| f.0).collect();
            let id = self.id.with("family");
            if let Some(i) = d.combo(ui, id, "Font family", style.family, &families, 156.) {
                self.restyle(|s| s.family = families[i]);
            }
            let spec = Number {
                min: 1.,
                max: 500.,
                decimals: 1,
                suffix: "",
                width: 52.,
            };
            if let Some(v) = d.number(ui, self.id.with("size"), "Font size (pt)", style.size, spec)
                && (v - style.size).abs() > 0.05
            {
                self.restyle(|s| s.size = v);
            }
            d.line(ui);
            if d.tool(ui, "bold", "Bold", style.bold).clicked() {
                self.restyle(|s| s.bold = !style.bold);
            }
            if d.tool(ui, "italic", "Italic", style.italic).clicked() {
                self.restyle(|s| s.italic = !style.italic);
            }
            if d.tool(ui, "underline", "Underline", style.underline)
                .clicked()
            {
                self.restyle(|s| s.underline = !style.underline);
            }
            if d.tool(ui, "strikethrough", "Strikethrough", style.strike)
                .clicked()
            {
                self.restyle(|s| s.strike = !style.strike);
            }
            for (icon, hint, script) in [
                ("superscript", "Superscript", 1),
                ("subscript", "Subscript", -1),
            ] {
                if d.tool(ui, icon, hint, style.script == script).clicked() {
                    self.restyle(|s| s.script = if style.script == script { 0 } else { script });
                }
            }
            d.line(ui);
            if d.tool(ui, "baseline", "Font color", false).clicked()
                && let Some(c) = native::pick_color(style.color)
            {
                self.restyle(|s| s.color = c);
            }
            if d.tool(ui, "font-marker", "Highlight color", false)
                .clicked()
                && let Some(c) = native::pick_color(style.highlight.unwrap_or([255, 255, 0]))
            {
                self.restyle(|s| s.highlight = Some(c));
            }
            if d.tool(ui, "font-eraser", "Clear highlight", false)
                .clicked()
            {
                self.restyle(|s| s.highlight = None);
            }
            if d.tool(ui, "font-reset", "Reset formatting", false)
                .clicked()
            {
                self.restyle(|s| *s = Style::default());
            }
        });
        ui.horizontal(|ui| {
            for (icon, hint, align) in [
                ("align-left", "Left", Align::Left),
                ("align-center", "Center", Align::Center),
                ("align-right", "Right", Align::Right),
                ("align-justify", "Justify", Align::Justify),
            ] {
                if d.tool(ui, icon, hint, self.content.align == align)
                    .clicked()
                {
                    self.paragraph(|c| c.align = align);
                }
            }
            d.line(ui);
            for (icon, hint, anchor) in [
                ("align-vertical-justify-start", "Top", Anchor::Top),
                ("align-vertical-justify-center", "Middle", Anchor::Middle),
                ("align-vertical-justify-end", "Bottom", Anchor::Bottom),
            ] {
                if d.tool(ui, icon, hint, self.content.anchor == anchor)
                    .clicked()
                {
                    self.paragraph(|c| c.anchor = anchor);
                }
            }
            d.line(ui);
            if d.tool(ui, "case-upper", "Uppercase", false).clicked() {
                self.recase(true);
            }
            if d.tool(ui, "case-lower", "Lowercase", false).clicked() {
                self.recase(false);
            }
            d.line(ui);
            let (icon, _) = ui.allocate_exact_size(vec2(26., 30.), egui::Sense::hover());
            d.icon(
                ui.painter(),
                "line-spacing",
                icon.center(),
                d.theme.size,
                d.theme.icon,
            );
            let values = [1., 1.15, 1.5, 2.];
            let names = ["1.0", "1.15", "1.5", "2.0"];
            let id = self.id.with("spacing");
            let now = format!("{:?}", self.content.spacing);
            if let Some(i) = d.combo(ui, id, "Line spacing", &now, &names, 76.) {
                self.paragraph(|c| c.spacing = values[i]);
            }
            ui.add_enabled_ui(!self.undo.is_empty(), |ui| {
                if d.tool(ui, "font-undo", "Undo", false).clicked() {
                    self.step(true);
                }
            });
            ui.add_enabled_ui(!self.redo.is_empty(), |ui| {
                if d.tool(ui, "font-redo", "Redo", false).clicked() {
                    self.step(false);
                }
            });
            if extra {
                d.line(ui);
                if d.tool(ui, "check", "Apply · Ctrl+Enter", false).clicked() {
                    outcome = Some(Outcome::Apply);
                }
                if d.tool(ui, "x", "Cancel · Esc", false).clicked() {
                    outcome = Some(Outcome::Cancel);
                }
            }
        });
        outcome
    }

    pub fn anchor(&self) -> Anchor {
        self.content.anchor
    }
}

fn color(c: [u8; 3]) -> Color32 {
    Color32::from_rgb(c[0], c[1], c[2])
}

/// `wrap` limits line length, `width` is the area used for centring and right alignment.
fn layout(ctx: &egui::Context, content: &Content, zoom: f32, wrap: f32, width: f32) -> Arc<Galley> {
    let mut job = LayoutJob::default();
    job.wrap.max_width = wrap;
    job.justify = content.align == Align::Justify && wrap.is_finite();
    job.break_on_newline = true;
    for (style, text) in to_runs(content.chars.iter().copied()) {
        let points = style.points() * zoom;
        let ink = color(style.color);
        let line = |on| {
            if on {
                Stroke::new((points / 18.).max(1.), ink)
            } else {
                Stroke::NONE
            }
        };
        let height = style.face().line_height().unwrap_or(1.15) * style.size * zoom;
        let format = egui::TextFormat {
            font_id: FontId::new(points, document_font(ctx, style.face())),
            color: ink,
            background: style.highlight.map_or(Color32::TRANSPARENT, color),
            underline: line(style.underline),
            strikethrough: line(style.strike),
            valign: if style.script > 0 {
                egui::Align::TOP
            } else {
                egui::Align::BOTTOM
            },
            line_height: Some(height * content.spacing),
            ..Default::default()
        };
        job.append(&text, 0., format);
    }
    let galley = ctx.fonts(|f| f.layout_job(job));
    let share = match content.align {
        Align::Left | Align::Justify => return galley,
        Align::Center => 0.5,
        Align::Right => 1.,
    };
    // egui's text widget only supports text that starts at zero, so rows are moved here.
    let mut galley = Arc::unwrap_or_clone(galley);
    let mut bounds = Rect::NOTHING;
    for row in &mut galley.rows {
        let shift = vec2(((width - row.rect.width()) * share).max(0.), 0.);
        row.rect = row.rect.translate(shift);
        row.visuals.mesh_bounds = row.visuals.mesh_bounds.translate(shift);
        for glyph in &mut row.glyphs {
            glyph.pos += shift;
        }
        for vertex in &mut row.visuals.mesh.vertices {
            vertex.pos += shift;
        }
        bounds = bounds.union(row.visuals.mesh_bounds);
    }
    galley.rect.max.x = galley.rect.max.x.max(width);
    galley.mesh_bounds = bounds;
    Arc::new(galley)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdf;

    fn editor(text: &str) -> Editor {
        let runs = vec![(Style::default(), text.to_owned())];
        let area = pdf::Rect::new(0., 0., 1., 1.);
        Editor::new(&TextBox::new(0, area, runs), Id::new("test"))
    }

    #[test]
    fn typing_keeps_the_styles_around_it() {
        let mut e = editor("abcd");
        e.selection = 1..3;
        e.restyle(|s| s.bold = true);
        let red = Style {
            color: [255, 0, 0],
            ..Default::default()
        };
        e.content.sync("abXcd", red);
        let bold: Vec<_> = e.content.chars.iter().map(|c| c.1.bold).collect();
        assert_eq!(bold, [false, true, false, true, false]);
        assert_eq!(e.content.chars[2], ('X', red));
        e.content.sync("ad", red);
        assert_eq!(e.runs().len(), 1);
        assert_eq!(e.content.text(), "ad");
        e.content.sync("aa", red);
        assert_eq!(e.content.text(), "aa");
    }

    #[test]
    fn undo_restores_text_style_and_paragraph() {
        let mut e = editor("một hai");
        e.selection = 0..3;
        e.recase(true);
        e.paragraph(|c| c.align = Align::Center);
        assert_eq!(e.content.text(), "MỘT hai");
        assert!(e.modified());
        e.step(true);
        e.step(true);
        assert!(!e.modified());
        e.step(false);
        assert_eq!(e.content.text(), "MỘT hai");
        assert!(e.content.align == Align::Left);
    }
}
