//! Tools attached to the selected object, and editing its text in place.
use super::{
    App, Mode,
    design::Design,
    editor::{Editor, Outcome},
    native,
    prefs::Tab,
};
use crate::{
    edit::{
        blocks,
        layers::{self, Target},
        objects::{Change, Item, Kind, Replacement, editable_box, overlap},
        session::Session,
        text::{self, Anchor, TextBox},
    },
    pdf::{
        Rect,
        page::{self, Rgb},
    },
};
use anyhow::Result;
use eframe::egui::{
    self, Align2, Color32, Context, Frame, Id, Stroke, StrokeKind, Ui, Vec2, pos2, vec2,
};

pub struct Direct {
    pub page: usize,
    pub kind: Kind,
    /// Unrotated page coordinates.
    pub bounds: Rect,
    /// Position in the layer list.
    row: usize,
    target: Target,
    text: Option<TextBox>,
    background: Option<Item>,
    pub color: Rgb,
    /// A line of the source that was never edited, so its box may still grow.
    fresh: bool,
    pub editor: Option<Editor>,
    /// Screen areas from the last frame.
    bar: egui::Rect,
    field: egui::Rect,
}

#[derive(Clone, Copy)]
enum Action {
    Inline,
    Advanced,
    Recolor,
    ClearFill,
    SelectFill,
    Delete,
    DeleteBoth,
}

fn color_of(s: &Session, fill: &Item) -> Rgb {
    match s
        .state
        .changes
        .get(&fill.key())
        .and_then(|c| c.replacement.as_ref())
    {
        Some(Replacement::Color(c)) => *c,
        _ => page::parse_hex(&fill.label).unwrap_or([255; 3]),
    }
}

/// Smallest remaining background behind `r`.
fn background_of(s: &mut Session, p: usize, r: &Rect) -> Result<Option<Item>> {
    if s.state.hidden.contains(&(p, Kind::Fill)) {
        return Ok(None);
    }
    let mut best: Option<(f32, Item)> = None;
    for row in layers::rows(s, p, Kind::Fill)? {
        let Target::Item(item) = row.target else {
            continue;
        };
        let area = row.bounds.area();
        let deleted = s
            .state
            .changes
            .get(&item.key())
            .is_some_and(|c| c.replacement.is_none());
        let behind = overlap(&row.bounds, r) > 0.55 * r.area() && area < 5. * r.area();
        if behind && !deleted && best.as_ref().is_none_or(|b| area < b.0) {
            best = Some((area, *item));
        }
    }
    Ok(best.map(|b| b.1))
}

impl App {
    pub fn editing(&self) -> bool {
        self.direct.as_ref().is_some_and(|d| d.editor.is_some())
    }

    /// Attaches tools to the selected object, or a text field when `inline`.
    pub fn show_tools(&mut self, inline: bool) -> Result<()> {
        self.direct = None;
        let kind = self.layers.kind;
        let editable = matches!(kind, Kind::Text | Kind::Box | Kind::Fill);
        let Some(i) = self.layers.selected else {
            return Ok(());
        };
        let Some(row) = self.layers.rows.get(i).cloned() else {
            return Ok(());
        };
        let mode = self.mode;
        let Some(s) = self.doc_mut() else {
            return Ok(());
        };
        if mode != Mode::Select || !editable || s.original {
            return Ok(());
        }
        let p = s.page();
        let mut fresh = false;
        let text = match &row.target {
            Target::Box(i) => Some(s.state.boxes[*i].clone()),
            Target::Item(item) => {
                let change = s.state.changes.get(&item.key());
                match change.map(|c| c.replacement.as_ref()) {
                    Some(None) => return Ok(()),
                    Some(Some(Replacement::Text(text))) => Some(text.clone()),
                    _ if kind == Kind::Text => {
                        fresh = item.members.is_empty();
                        Some(editable_box(&page::load(&s.source, p)?, item)?)
                    }
                    _ => None,
                }
            }
            Target::Mark(_) => return Ok(()),
        };
        let background = match &row.target {
            Target::Item(item) if kind == Kind::Fill => Some((**item).clone()),
            _ => background_of(s, p, &row.bounds)?,
        };
        let color = background.as_ref().map_or([255; 3], |b| color_of(s, b));
        let editor = text
            .as_ref()
            .filter(|_| inline)
            .map(|t| Editor::new(t, Id::new(("inline", self.time.to_bits()))));
        self.direct = Some(Direct {
            page: p,
            kind,
            bounds: row.bounds,
            row: i,
            target: row.target,
            text,
            background,
            color,
            fresh,
            editor,
            bar: egui::Rect::NOTHING,
            field: egui::Rect::NOTHING,
        });
        Ok(())
    }

    /// Edits the selected text in place, or in the dialog when the page was turned since.
    pub fn inline(&mut self) {
        let Some(turn) = self
            .direct
            .as_ref()
            .and_then(|d| d.text.as_ref())
            .map(|t| t.turn)
        else {
            return;
        };
        let now = self
            .doc()
            .and_then(|s| s.state.rotation.get(&s.page()).copied());
        if now.unwrap_or(0) == turn {
            self.attempt(|a| a.show_tools(true));
        } else {
            self.edit_layer(false);
        }
    }
    /// Main action of the selected object.
    pub fn activate_direct(&mut self) {
        match &self.direct {
            Some(d) if d.text.is_some() => self.inline(),
            Some(_) => self.recolor(),
            None => (),
        }
    }
    fn recolor(&mut self) {
        let Some(now) = self.direct.as_ref().map(|d| d.color) else {
            return;
        };
        if let Some(color) = native::pick_color(now).filter(|c| *c != now) {
            self.attempt(|a| a.fill(Some(color), false));
        }
    }

    /// Recolours or removes the background, optionally together with the text.
    fn fill(&mut self, color: Option<Rgb>, both: bool) -> Result<()> {
        let Some(d) = self.direct.take() else {
            return Ok(());
        };
        let Some(item) = d.background else {
            return Ok(());
        };
        let Some(s) = self.doc_mut() else {
            return Ok(());
        };
        s.edit_checked(&[d.page], |state| {
            let bounds = state.changes.get(&item.key()).and_then(|c| c.bounds);
            let replacement = color.map(Replacement::Color);
            let change = Change {
                bounds,
                ..Change::new(item.clone(), replacement)
            };
            state.changes.insert(item.key(), change);
            match &d.target {
                _ if !both => (),
                Target::Box(i) => _ = state.boxes.remove(*i),
                Target::Item(text) => blocks::write(state, text, None),
                Target::Mark(_) => (),
            }
            Ok(())
        })?;
        self.refresh(true);
        if !both && (d.kind != Kind::Fill || color.is_some()) {
            self.reselect(d.page, d.row);
        }
        Ok(())
    }
    fn reselect(&mut self, p: usize, row: usize) {
        if self.tab == Tab::Layers && self.doc().is_some_and(|s| s.page() == p) {
            self.pick_layer(row, false);
        }
    }

    fn store(&mut self, d: &Direct, text: Option<TextBox>, bounds: Rect) -> Result<()> {
        let Some(s) = self.doc_mut() else {
            return Ok(());
        };
        s.edit_checked(&[d.page], |state| {
            match (&d.target, text) {
                (Target::Box(i), Some(text)) => state.boxes[*i] = text,
                (Target::Item(item), Some(text)) => blocks::write(state, item, Some(text)),
                (Target::Item(item), None) => {
                    let color = Some(Replacement::Color(d.color));
                    let mut change = Change::new((**item).clone(), color);
                    change.bounds = Some(bounds);
                    state.changes.insert(item.key(), change);
                }
                _ => (),
            }
            Ok(())
        })?;
        self.refresh(true);
        self.reselect(d.page, d.row);
        Ok(())
    }

    /// Moves or resizes the selected object. `r` is in displayed page coordinates.
    pub fn transform_direct(&mut self, r: Rect, resize: bool) -> Result<()> {
        let Some(d) = self.direct.take() else {
            return Ok(());
        };
        let Some(s) = self.doc() else { return Ok(()) };
        let raw = r.transform(&s.unview(d.page));
        let text = d
            .text
            .as_ref()
            .filter(|_| d.kind != Kind::Fill)
            .map(|text| {
                let (w, h) = s.source_size(d.page);
                let mut r = raw.transform(&s.source_view(d.page)).scale(1. / w, 1. / h);
                for _ in 0..text.turn.rem_euclid(360) / 90 {
                    r = Rect::new(1. - r.y1, r.x0, 1. - r.y0, r.x1);
                }
                if !resize {
                    let old = text.rect;
                    r.x1 = (r.x0 + old.x1 - old.x0).min(1.);
                    r.y1 = (r.y0 + old.y1 - old.y0).min(1.);
                }
                TextBox {
                    rect: r,
                    ..text.clone()
                }
            });
        let result = self.store(&d, text, raw);
        if result.is_err() {
            self.focus = Some((d.page, d.bounds));
            self.direct = Some(d);
        }
        result
    }

    /// Saves the text field, if one is open. Returns false when it must stay open.
    pub fn commit_inline(&mut self) -> bool {
        match self.commit_editor() {
            Ok(()) => true,
            Err(e) => {
                self.notice(format!("{e:#}"));
                false
            }
        }
    }
    fn commit_editor(&mut self) -> Result<()> {
        let Some(d) = &self.direct else { return Ok(()) };
        let (Some(editor), Some(old), Some(s)) = (&d.editor, &d.text, self.doc()) else {
            return Ok(());
        };
        if !editor.modified() {
            return self.show_tools(false);
        }
        if editor.is_blank() {
            self.edit_layer(true);
            return Ok(());
        }
        let mut text = editor.apply_to(old);
        let (w, h) = s.box_page(&text);
        let mut r = text.rect;
        if d.fresh {
            r.x1 =
                r.x1.max(r.x0 + text::natural_width(&text)? / w + 0.005)
                    .min(1.);
        }
        let width = (r.x1 - r.x0) * w;
        text::layout(&text, width, (1. - r.y0) * h)?;
        r.y1 =
            r.y1.max(r.y0 + text::needed_height(&text, width)? / h)
                .min(1.);
        text.rect = r;
        let Some(d) = self.direct.take() else {
            return Ok(());
        };
        let result = self.store(&d, Some(text), d.bounds);
        if result.is_err() {
            self.direct = Some(d);
        }
        result
    }

    /// Keyboard and outside clicks while a text field is open. Runs before other input.
    pub fn inline_keys(&mut self, ctx: &Context) {
        let Some(d) = &mut self.direct else { return };
        let Some(editor) = &mut d.editor else { return };
        let outcome = editor.shortcuts(ctx);
        let outside = ctx.input(|i| {
            i.pointer.any_pressed()
                && i.pointer
                    .interact_pos()
                    .is_some_and(|p| !d.bar.contains(p) && !d.field.contains(p))
        });
        match outcome {
            Some(Outcome::Apply) => _ = self.commit_inline(),
            Some(Outcome::Cancel) => self.attempt(|a| a.show_tools(false)),
            None if outside && !ctx.memory(|m| m.any_popup_open()) => {
                self.commit_inline();
                // This click only closes the field.
                self.canvas.swallow = true;
            }
            None => (),
        }
    }

    /// Draws the text field and the tool bar. `r` is the object on screen.
    pub fn show_direct(&mut self, ui: &mut Ui, design: &Design, r: egui::Rect, view: egui::Rect) {
        let zoom = self.canvas.zoom;
        let Some(d) = &mut self.direct else { return };
        let mut target = r;
        if let (Some(editor), Some(text)) = (&mut d.editor, &d.text) {
            let wrap = !d.fresh;
            // Small text is enlarged while typing. Paragraphs keep their real width.
            let scale = if wrap { zoom } else { zoom.max(1.15) };
            let mut width = r.width();
            if !wrap {
                let natural = text::natural_width(&editor.apply_to(text)).unwrap_or(0.) * scale;
                width = (r.width() + 4.).max(natural + 6.).max(112.);
            }
            let height = editor.height(ui.ctx(), scale, width, wrap);
            let field = egui::Rect::from_min_size(
                r.min - vec2(4., 4.),
                vec2(width + 8., (height + 8.).max(r.height() + 8.).max(30.)),
            );
            let spare = field.height() - 8. - height;
            let top = match editor.anchor() {
                Anchor::Top => 0.,
                Anchor::Middle => spare / 2.,
                Anchor::Bottom => spare,
            };
            let mut child = ui.new_child(
                egui::UiBuilder::new()
                    .id_salt("inline-field")
                    .max_rect(field.shrink(4.).with_min_y(field.top() + 4. + top)),
            );
            child.set_clip_rect(view);
            let [red, green, blue] = d.color;
            child.painter().rect(
                field,
                3,
                Color32::from_rgb(red, green, blue),
                Stroke::new(1_f32, Color32::from_gray(0x20)),
                StrokeKind::Inside,
            );
            editor.show(&mut child, scale, width, wrap);
            d.field = field.intersect(view);
            target = field;
        }

        if !r.intersects(view) {
            d.bar = egui::Rect::NOTHING;
            return;
        }
        let size = if d.bar.is_positive() {
            d.bar.size()
        } else {
            Vec2::ZERO
        };
        let mut at = pos2(target.center().x - size.x / 2., target.top() - size.y - 9.);
        at.x = at.x.min(view.right() - size.x - 4.);
        if at.y < view.top() + 3. {
            at.y = target.bottom() + 9.;
            if target.right() + size.x + 18. < view.right() {
                at = pos2(target.right() + 12., target.center().y - size.y / 2.);
            }
        }
        at.x = at.x.max(view.left() + 3.);
        at.y = at.y.min(view.bottom() - size.y - 3.).max(view.top() + 3.);
        let mut action = None;
        let mut outcome = None;
        let edge = if design.theme.dark { 0x65 } else { 0xbd };
        let frame = Frame::new()
            .fill(design.theme.bg)
            .stroke(Stroke::new(1_f32, Color32::from_gray(edge)))
            .corner_radius(10)
            .inner_margin(5);
        let (has_text, has_fill) = (d.text.is_some(), d.background.is_some());
        let area = egui::Area::new(Id::new("direct-bar"))
            .order(egui::Order::Middle)
            .pivot(Align2::LEFT_TOP)
            .fixed_pos(at)
            .constrain(false)
            .show(ui.ctx(), |ui| {
                frame.show(ui, |ui| match &mut d.editor {
                    Some(editor) => {
                        ui.spacing_mut().item_spacing.y = 2.;
                        outcome = editor.controls(ui, design, true);
                    }
                    None => action = actions(ui, design, has_text, has_fill),
                });
            });
        if d.bar.size() != area.response.rect.size() {
            ui.ctx().request_repaint();
        }
        d.bar = area.response.rect;
        match outcome {
            Some(Outcome::Apply) => _ = self.commit_inline(),
            Some(Outcome::Cancel) => self.attempt(|a| a.show_tools(false)),
            None => (),
        }
        if let Some(action) = action {
            self.run_action(action);
        }
    }

    fn run_action(&mut self, action: Action) {
        match action {
            Action::Inline => self.inline(),
            Action::Advanced => self.edit_layer(false),
            Action::Recolor => self.recolor(),
            Action::ClearFill => self.attempt(|a| a.fill(None, false)),
            Action::DeleteBoth => self.attempt(|a| a.fill(None, true)),
            Action::Delete => self.edit_layer(true),
            Action::SelectFill => {
                let fill = self.direct.take().and_then(|d| d.background);
                let Some(fill) = fill else { return };
                self.layers.kind = Kind::Fill;
                self.attempt(Self::update_rows);
                let same = |t: &Target| matches!(t, Target::Item(i) if i.key() == fill.key());
                if let Some(i) = self.layers.rows.iter().position(|r| same(&r.target)) {
                    self.pick_layer(i, false);
                }
            }
        }
    }
}

fn actions(ui: &mut Ui, d: &Design, text: bool, fill: bool) -> Option<Action> {
    let mut chosen = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 1.;
        let mut add = |ui: &mut Ui, icon, hint, action| {
            if d.tool(ui, icon, hint, false).clicked() {
                chosen = Some(action);
            }
        };
        if text {
            add(ui, "type", "Edit in place · Enter", Action::Inline);
            add(ui, "settings-2", "Advanced text layout", Action::Advanced);
        }
        if text && fill {
            d.line(ui);
        }
        if fill {
            add(ui, "paint-bucket", "Change background", Action::Recolor);
            add(ui, "eraser", "Remove background only", Action::ClearFill);
        }
        if text && fill {
            add(ui, "layers", "Select background", Action::SelectFill);
        }
        if text {
            d.line(ui);
            add(ui, "trash-2", "Delete text only · Delete", Action::Delete);
        }
        if text && fill {
            add(
                ui,
                "remove-stack",
                "Remove text and background",
                Action::DeleteBoth,
            );
        }
    });
    chosen
}
