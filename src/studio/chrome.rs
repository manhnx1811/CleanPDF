//! The frame around the page: title row, tabs, side panels, find bar, status bar and home.
use super::{
    App, Mode,
    design::{self, Design},
    dialogs::Dialog,
    file_name, files, native,
    prefs::{Panel, Tab},
};
use crate::{
    edit::{layers::Hit, session::Session},
    pdf::page,
};
use anyhow::Result;
use eframe::egui::{
    self, Align, Color32, Context, CornerRadius, FontId, Frame, Id, Layout, Margin, Pos2, RichText,
    Sense, Stroke, StrokeKind, TextureHandle, TopBottomPanel, Ui, Vec2, pos2, vec2,
};
use std::{
    collections::{HashMap, hash_map::Entry},
    path::PathBuf,
};

/// Quick action: name, icon, shortcut, command.
type Quick = (&'static str, &'static str, &'static str, fn(&mut App));
pub const QUICK: [Quick; 13] = [
    ("Open", "folder-open", "Ctrl+O", App::open_files),
    ("Save as", "save", "Ctrl+Shift+S", App::save_as),
    ("Undo", "undo-2", "Ctrl+Z", App::undo),
    ("Redo", "redo-2", "Ctrl+Y", App::redo),
    ("Find", "search", "Ctrl+F", App::toggle_find),
    ("Thumbnails", "panel-left", "F4", App::toggle_thumbnails),
    ("Open folder", "folder-plus", "", App::open_folder),
    ("Merge", "combine", "", App::merge),
    ("Add text", "type", "", |a| a.switch_tab(Tab::Edit)),
    ("Edit objects", "layers", "", |a| a.switch_tab(Tab::Layers)),
    ("Rotate", "rotate-cw", "", |a| a.rotate(90)),
    ("Export all", "save-all", "", |a| a.export_all(false)),
    ("Print", "printer", "Ctrl+P", App::print),
];

const THUMB: Vec2 = vec2(120., 135.);

/// Page thumbnails, valid for one state of one document.
#[derive(Default)]
pub struct Thumbs {
    key: Option<(PathBuf, u64, bool)>,
    images: HashMap<usize, TextureHandle>,
    shown: Option<usize>,
}

pub enum MenuItems {
    Hits(usize, Vec<Hit>),
    Recent,
}
pub struct Menu {
    pub at: Pos2,
    pub items: MenuItems,
    /// The press that opened the menu must not close it.
    pub fresh: bool,
}

fn bar(d: &Design) -> Frame {
    Frame::new().fill(d.theme.bg)
}
fn edge(ui: &Ui, d: &Design, y: f32) {
    let x = ui.max_rect().x_range();
    ui.painter().hline(x, y, Stroke::new(1_f32, d.theme.edge));
}

impl App {
    pub fn chrome(&mut self, ctx: &Context) {
        let d = self.design.clone();
        let panel = |id: &'static str, height: f32| {
            TopBottomPanel::top(id)
                .exact_height(height)
                .frame(bar(&d))
                .show_separator_line(false)
        };
        panel("top", 55.).show(ctx, |ui| self.top(ui, &d));
        panel("tabs", 38.).show(ctx, |ui| {
            self.tabs(ui, &d);
            edge(ui, &d, ui.max_rect().bottom() - 0.5);
        });
        if !self.folded {
            let side = d.theme.size + 16.;
            let height = if self.tab == Tab::Watermark {
                side * 2. + 24.
            } else {
                side + 20.
            };
            panel("tools", height.max(55.)).show(ctx, |ui| {
                egui::ScrollArea::horizontal()
                    .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                    .auto_shrink(false)
                    .show(ui, |ui| self.ribbon(ui, &d));
                edge(ui, &d, ui.max_rect().bottom() - 0.5);
            });
        }
        if self.find.open {
            panel("find", d.theme.size + 20.).show(ctx, |ui| self.find_bar(ui, &d));
        }
        if self.current.is_none() {
            let work = Frame::new().fill(home_color(&d));
            egui::CentralPanel::default()
                .frame(work)
                .show(ctx, |ui| self.home(ui, &d));
            return;
        }
        TopBottomPanel::bottom("status")
            .exact_height(46.)
            .frame(bar(&d))
            .show_separator_line(false)
            .show(ctx, |ui| self.footer(ui, &d));
        let side = |id: &'static str, width: f32| {
            egui::SidePanel::left(id)
                .exact_width(width)
                .resizable(false)
                .frame(bar(&d))
                .show_separator_line(false)
        };
        if self.panel_visible() {
            side("documents", 236.).show(ctx, |ui| self.documents(ui, &d));
        }
        if self.thumbs.is_some() {
            side("rail", 150.).show(ctx, |ui| self.rail(ui, &d));
        }
        egui::CentralPanel::default()
            .frame(Frame::new().fill(d.theme.canvas))
            .show(ctx, |ui| self.show_canvas(ui, &d));
    }

    fn top(&mut self, ui: &mut Ui, d: &Design) {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 5.;
            ui.add_space(5.);
            if d.tool(ui, "settings-2", "Customize workspace", false)
                .clicked()
            {
                self.open_preferences();
            }
            d.line(ui);
            ui.scope(|ui| {
                ui.spacing_mut().item_spacing.x = 1.;
                for name in self.prefs.quick.clone().iter().rev() {
                    self.quick(ui, d, name);
                }
            });
            ui.add_space(5.);
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.add_space(13.);
                let (logo, _) = ui.allocate_exact_size(Vec2::splat(30.), Sense::hover());
                d.icon(ui.painter(), "logo", logo.center(), 30., Color32::WHITE);
                ui.label(RichText::new("CleanPDF").font(FontId::new(17., design::bold())));
                ui.add_space(9.);
                d.line(ui);
                let visible = self.panel_visible();
                ui.add_enabled_ui(self.current.is_some(), |ui| {
                    let hint = "Open files sidebar  ·  F3";
                    if d.tool(ui, "files", hint, visible).clicked() {
                        self.toggle_documents();
                    }
                });
                if visible {
                    self.current_name(ui, d);
                } else {
                    self.document_tabs(ui, d);
                }
            });
        });
    }

    fn quick(&mut self, ui: &mut Ui, d: &Design, name: &str) {
        let Some((name, icon, keys, run)) = QUICK.into_iter().find(|q| q.0 == name) else {
            return;
        };
        let enabled = match (name, self.doc()) {
            ("Open" | "Open folder", _) => true,
            ("Undo", Some(s)) => s.can_undo(),
            ("Redo", Some(s)) => s.can_redo(),
            (_, doc) => doc.is_some(),
        };
        ui.add_enabled_ui(enabled, |ui| {
            if d.tool(ui, icon, format!("{name}  {keys}").trim(), false)
                .clicked()
            {
                run(self);
            }
        });
    }

    fn current_name(&self, ui: &mut Ui, d: &Design) {
        let Some(s) = self.doc() else { return };
        let name = design::short(&marked(s), (ui.available_width() / 8.).max(12.) as usize);
        ui.label(RichText::new(name).color(d.theme.fg))
            .on_hover_text(s.path.display().to_string());
    }

    fn document_tabs(&mut self, ui: &mut Ui, d: &Design) {
        let mut chosen = None;
        egui::ScrollArea::horizontal()
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
            .show(ui, |ui| {
                for (i, s) in self.docs.iter().enumerate() {
                    let on = self.current == Some(i);
                    let color = if on { d.theme.fg } else { d.theme.muted };
                    let text = design::short(&marked(s), 28);
                    let galley =
                        ui.painter()
                            .layout_no_wrap(text, FontId::proportional(13.), color);
                    let size = vec2(galley.size().x + 26., 32.);
                    let (rect, r) = ui.allocate_exact_size(size, Sense::click());
                    if on || r.hovered() {
                        ui.painter().rect_filled(rect, 6, d.theme.hover);
                    }
                    let at = rect.center() - galley.size() / 2.;
                    ui.painter().galley(at, galley, color);
                    if r.on_hover_text(s.path.display().to_string()).clicked() {
                        chosen = Some(i);
                    }
                }
            });
        if chosen.is_some() {
            self.activate(chosen);
        }
    }

    fn tabs(&mut self, ui: &mut Ui, d: &Design) {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.add_space(5.);
            let icon = if self.folded {
                "chevron-down"
            } else {
                "chevron-up"
            };
            if d.tool(ui, icon, "Collapse toolbar  ·  Ctrl+F1", false)
                .clicked()
            {
                self.folded = !self.folded;
            }
            ui.with_layout(Layout::left_to_right(Align::Min), |ui| {
                ui.spacing_mut().item_spacing.x = 1.;
                ui.add_space(7.);
                for tab in Tab::ALL {
                    let on = tab == self.tab;
                    let family = if on {
                        design::semibold()
                    } else {
                        egui::FontFamily::Proportional
                    };
                    let font = FontId::new(13., family);
                    let measure = |family| {
                        let font = FontId::new(13., family);
                        ui.painter()
                            .layout_no_wrap(tab.name().into(), font, d.theme.fg)
                            .size()
                            .x
                    };
                    let size = vec2(measure(design::semibold()) + 28., 37.);
                    let (rect, r) = ui.allocate_exact_size(size, Sense::click());
                    r.widget_info(|| {
                        egui::WidgetInfo::selected(egui::WidgetType::Button, true, on, tab.name())
                    });
                    let color = if on || r.hovered() {
                        d.theme.fg
                    } else {
                        d.theme.muted
                    };
                    design::centered_text(ui.painter(), rect, tab.name(), font, color);
                    if on {
                        let y = rect.bottom() - 1.;
                        ui.painter()
                            .hline(rect.x_range(), y, Stroke::new(2_f32, d.theme.fg));
                    }
                    if r.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        if on {
                            self.folded = !self.folded;
                        } else {
                            self.switch_tab(tab);
                        }
                    }
                }
            });
        });
    }

    fn find_bar(&mut self, ui: &mut Ui, d: &Design) {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.add_space(8.);
            if d.tool(ui, "x", "Close search", false).clicked() {
                self.toggle_find();
            }
            if d.tool(ui, "chevron-down", "Next", false).clicked() {
                self.attempt(|a| a.find_next(1));
            }
            if d.tool(ui, "chevron-up", "Previous", false).clicked() {
                self.attempt(|a| a.find_next(-1));
            }
            let id = Id::new("find-input");
            let hint = "Find in document";
            let (r, entered) = d.input(ui, id, &mut self.find.text, hint, 296., Align::Min);
            if entered {
                self.attempt(|a| a.find_next(1));
            }
            if entered || self.find.focus {
                r.request_focus();
                self.find.focus = false;
            }
        });
    }

    pub fn toggle_find(&mut self) {
        if self.current.is_none() {
            return;
        }
        self.find.open = !self.find.open;
        self.find.focus = self.find.open;
        if !self.find.open {
            self.focus = None;
        }
    }
    pub fn toggle_documents(&mut self) {
        if self.current.is_some() {
            self.prefs.panel = if self.panel_visible() {
                Panel::Hide
            } else {
                Panel::Show
            };
            self.thumbs = None;
        }
    }
    pub fn toggle_thumbnails(&mut self) {
        if self.current.is_some() {
            self.thumbs = if self.thumbs.is_some() {
                None
            } else {
                Some(Thumbs::default())
            };
        }
    }

    fn footer(&mut self, ui: &mut Ui, d: &Design) {
        let Some(s) = self.doc() else { return };
        let (index, count, original) = (s.index, s.state.order.len(), s.original);
        let status = match &self.status {
            Some((text, _)) => text.clone(),
            None if original => "Original".into(),
            None => self.mode.status().into(),
        };
        let area = ui.max_rect();
        let part = |ui: &mut Ui, x0: f32, x1: f32| {
            let rect = egui::Rect::from_x_y_ranges(x0..=x1, area.y_range());
            let layout = Layout::left_to_right(Align::Center);
            let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(layout));
            ui.spacing_mut().item_spacing.x = 3.;
            ui
        };
        let side = d.theme.size + 16.;

        let middle = side * 2. + 49. + 36.;
        let right = side * 4. + 49. + 30.;
        let center = (area.left() + area.right()) / 2.;
        let mut left_ui = part(ui, area.left() + 7., center - middle / 2. - 8.);
        let ui1 = &mut left_ui;
        if d.tool(ui1, "panel-left", "Page thumbnails  ·  F4", false)
            .clicked()
        {
            self.toggle_thumbnails();
        }
        d.line(ui1);
        if d.tool(ui1, "eye", "Show original / result", original)
            .clicked()
        {
            self.toggle_original();
        }
        if d.tool(
            ui1,
            "square-dashed",
            "Toggle edit outlines",
            self.canvas.frames,
        )
        .clicked()
        {
            self.canvas.frames = !self.canvas.frames;
        }
        ui1.add_space(8.);
        let width = ui1.available_width().min(355.);
        let (rect, r) = ui1.allocate_exact_size(vec2(width, 24.), Sense::hover());
        let font = FontId::proportional(12.);
        let mut job = egui::text::LayoutJob::simple_singleline(status.clone(), font, d.theme.muted);
        job.wrap = egui::text::TextWrapping::truncate_at_width(width.max(1.));
        let galley = ui1.painter().layout_job(job);
        if galley.elided {
            r.on_hover_text(status);
        }
        let at = pos2(rect.left(), rect.center().y - galley.size().y / 2.);
        ui1.painter().galley(at, galley, d.theme.muted);

        let ui2 = &mut part(ui, center - middle / 2., center + middle / 2.);
        if d.tool(ui2, "chevron-left", "Previous page", false)
            .clicked()
        {
            self.canvas.goto(index.saturating_sub(1), None);
        }
        let mut text = self
            .page_text
            .take()
            .unwrap_or_else(|| (index + 1).to_string());
        let id = Id::new("page-input");
        let (r, entered) = d.input(ui2, id, &mut text, "", 49., Align::Center);
        if entered {
            let page = text
                .trim()
                .parse::<usize>()
                .map_or(index, |n| n.saturating_sub(1));
            self.canvas.goto(page.min(count - 1), None);
        } else if r.has_focus() {
            self.page_text = Some(text);
        }
        d.muted(ui2, format!("/ {count}"));
        if d.tool(ui2, "chevron-right", "Next page", false).clicked() {
            self.canvas.goto((index + 1).min(count - 1), None);
        }

        let ui3 = &mut part(ui, area.right() - right, area.right());
        if d.tool(ui3, "minus", "Zoom out", false).clicked() {
            self.canvas.zoom_by(0.85);
        }
        let (rect, _) = ui3.allocate_exact_size(vec2(49., 24.), Sense::hover());
        let zoom = format!("{:.0}%", self.canvas.zoom * 100.);
        design::centered_text(
            ui3.painter(),
            rect,
            &zoom,
            FontId::proportional(13.),
            d.theme.fg,
        );
        if d.tool(ui3, "plus", "Zoom in", false).clicked() {
            self.canvas.zoom_by(1. / 0.85);
        }
        d.line(ui3);
        if d.tool(ui3, "maximize", "Fit page", false).clicked() {
            self.canvas.fit_page();
        }
        if d.tool(ui3, "expand", "Fit width", false).clicked() {
            self.canvas.fit_width();
        }
    }

    fn documents(&mut self, ui: &mut Ui, d: &Design) {
        ui.spacing_mut().item_spacing = Vec2::ZERO;
        ui.horizontal(|ui| {
            ui.set_height(d.theme.size + 16.);
            ui.add_space(9.);
            let title = format!("Open files   {}", self.docs.len());
            ui.label(RichText::new(title).font(FontId::new(13., design::semibold())));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(4.);
                if d.tool(ui, "file-plus-2", "Open PDFs · Ctrl+O", false)
                    .clicked()
                {
                    self.open_files();
                }
            });
        });
        edge(ui, d, ui.cursor().top());
        ui.add_space(1.);
        let (mut chosen, mut closed) = (None, None);
        let list = Frame::new().inner_margin(Margin::same(4));
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| {
                list.show(ui, |ui| {
                    for (i, s) in self.docs.iter().enumerate() {
                        let on = self.current == Some(i);
                        let (rect, r) =
                            ui.allocate_exact_size(vec2(ui.available_width(), 56.), Sense::click());
                        let fill = match () {
                            _ if on => d.theme.selected,
                            _ if r.hovered() => d.theme.hover,
                            _ => Color32::TRANSPARENT,
                        };
                        let painter = ui.painter();
                        painter.rect_filled(rect, 4, fill);
                        let mid = rect.center().y;
                        d.icon(
                            painter,
                            "file-text",
                            pos2(rect.left() + 17., mid),
                            18.,
                            d.theme.icon,
                        );
                        let text = egui::Rect::from_min_max(
                            pos2(rect.left() + 32., mid - 19.),
                            pos2(rect.right() - 34., mid + 1.),
                        );
                        design::elided(painter, text, &design::short(&s.name(), 24), d.theme.fg);
                        let edited = if s.dirty() { "  ·  Edited" } else { "" };
                        painter.text(
                            pos2(text.left(), mid + 10.),
                            egui::Align2::LEFT_CENTER,
                            format!("Page {} of {}{edited}", s.index + 1, s.state.order.len()),
                            FontId::proportional(12.),
                            d.theme.muted,
                        );
                        let corner = pos2(rect.right() - 30., mid - 13.);
                        let button = egui::Rect::from_min_size(corner, Vec2::splat(26.));
                        let mut child =
                            ui.new_child(egui::UiBuilder::new().max_rect(button).id_salt(i));
                        let hint = format!("Close {}", s.name());
                        if d.tool_sized(&mut child, "x", &hint, false, 15., 26.)
                            .clicked()
                        {
                            closed = Some(i);
                        }
                        if r.on_hover_text(s.path.display().to_string()).clicked() {
                            chosen = Some(i);
                        }
                    }
                });
            });
        if let Some(i) = closed {
            self.close(i);
        } else if chosen.is_some() && chosen != self.current {
            self.activate(chosen);
        }
    }

    fn rail(&mut self, ui: &mut Ui, d: &Design) {
        let Some(mut thumbs) = self.thumbs.take() else {
            return;
        };
        let Some(s) = self.current.and_then(|i| self.docs.get_mut(i)) else {
            return;
        };
        let key = (s.path.clone(), s.revision, s.original);
        if thumbs.key.as_ref() != Some(&key) {
            thumbs = Thumbs {
                key: Some(key),
                ..Default::default()
            };
        }
        let follow = thumbs.shown != Some(s.index);
        thumbs.shown = Some(s.index);
        let mut chosen = None;
        ui.spacing_mut().item_spacing = Vec2::ZERO;
        let area = egui::ScrollArea::vertical().auto_shrink(false);
        area.show_viewport(ui, |ui, view| {
            let order = s.state.order.clone();
            let size = vec2(ui.available_width(), THUMB.y * order.len() as f32);
            let (all, _) = ui.allocate_exact_size(size, Sense::hover());
            let slot = |i: usize| {
                let top = all.top() + THUMB.y * i as f32;
                egui::Rect::from_min_size(pos2(all.left(), top), vec2(size.x, THUMB.y)).shrink(3.)
            };
            if follow {
                ui.scroll_to_rect(slot(s.index), None);
            }
            let first = (view.top() / THUMB.y).max(0.) as usize;
            let last = ((view.bottom() / THUMB.y) as usize + 1).min(order.len());
            for (i, p) in order.iter().enumerate().take(last).skip(first) {
                let rect = slot(i);
                let r = ui.interact(rect, ui.id().with(i), Sense::click());
                let fill = match () {
                    _ if i == s.index => d.theme.selected,
                    _ if r.hovered() => d.theme.hover,
                    _ => Color32::TRANSPARENT,
                };
                ui.painter().rect_filled(rect, 4, fill);
                let image = match thumbs.images.entry(*p) {
                    Entry::Occupied(known) => Some(known.into_mut()),
                    Entry::Vacant(free) => thumbnail(ui.ctx(), s, *p)
                        .ok()
                        .map(|image| free.insert(image)),
                };
                if let Some(image) = image {
                    let size = image.size_vec2();
                    let size = size * (92. / size.x).min(118. / size.y);
                    let center = pos2(rect.left() + 56., rect.center().y);
                    let place = egui::Rect::from_center_size(center, size);
                    let full = egui::Rect::from_min_max(pos2(0., 0.), pos2(1., 1.));
                    ui.painter().image(image.id(), place, full, Color32::WHITE);
                    let line = Stroke::new(1_f32, d.theme.edge);
                    ui.painter()
                        .rect_stroke(place, CornerRadius::ZERO, line, StrokeKind::Outside);
                }
                let label =
                    egui::Rect::from_min_max(pos2(rect.left() + 106., rect.top()), rect.max);
                let font = FontId::proportional(13.);
                design::centered_text(ui.painter(), label, &(i + 1).to_string(), font, d.theme.fg);
                if r.clicked() {
                    chosen = Some(i);
                }
            }
        });
        self.thumbs = Some(thumbs);
        if let Some(i) = chosen {
            self.canvas.goto(i, None);
        }
    }

    fn home(&mut self, ui: &mut Ui, d: &Design) {
        let recent: Vec<PathBuf> = self
            .prefs
            .recent
            .iter()
            .filter(|p| p.is_file())
            .take(4)
            .cloned()
            .collect();
        let list = if recent.is_empty() {
            0.
        } else {
            40. + 31. * recent.len() as f32
        };
        let area = ui.max_rect();
        let size = vec2(440., 280. + list);
        let place = egui::Rect::from_center_size(area.center(), size);
        let card = egui::Rect::from_min_size(place.min, vec2(440., 280.));
        let line = Stroke::new(1_f32, d.theme.edge);
        ui.painter()
            .rect(card, 16, d.theme.bg, line, StrokeKind::Inside);
        let tint = if d.theme.dark {
            Color32::WHITE
        } else {
            Color32::from_gray(0x27)
        };
        let top = card.center_top();
        d.icon(ui.painter(), "file-plus-2", top + vec2(0., 65.), 51., tint);
        let title = FontId::new(25., design::semibold());
        let center = egui::Align2::CENTER_CENTER;
        ui.painter().text(
            top + vec2(0., 122.),
            center,
            "Open a document",
            title,
            d.theme.fg,
        );
        let hint = "Drop PDF files or folders here";
        let font = FontId::proportional(12.);
        ui.painter()
            .text(top + vec2(0., 152.), center, hint, font, d.theme.muted);
        let side = d.theme.size + 16.;
        // Two buttons with text and one square between them, centred together.
        let row =
            egui::Rect::from_center_size(top + vec2(0., 200.), vec2(128. + 18. + side + 57., 38.));
        let builder = egui::UiBuilder::new()
            .max_rect(row)
            .layout(Layout::left_to_right(Align::Center));
        ui.scope_builder(builder, |ui| {
            ui.spacing_mut().item_spacing.x = 9.;
            if d.primary(ui, "Open PDF", Some("folder-open")).clicked() {
                self.open_files();
            }
            let r = d.tool(ui, "folder-plus", "Add folder", false);
            let line = Stroke::new(1_f32, Color32::from_gray(0x96));
            ui.painter()
                .rect_stroke(r.rect, 7, line, StrokeKind::Inside);
            if r.clicked() {
                self.open_folder();
            }
            let hint = "Process files separately with Rust  ·  Ctrl+Shift+B";
            if d.push(ui, "Batch").on_hover_text(hint).clicked() {
                self.attempt(|_| files::open_batch());
            }
        });
        if recent.is_empty() {
            return;
        }
        let rows = egui::Rect::from_min_max(card.left_bottom() + vec2(0., 15.), place.max);
        ui.scope_builder(egui::UiBuilder::new().max_rect(rows), |ui| {
            ui.spacing_mut().item_spacing.y = 2.;
            d.muted(ui, "RECENT");
            for path in recent {
                let name = design::short(&file_name(&path), 42);
                let r = d.item(ui, &name, Some("file-text"), false, 29.);
                if r.on_hover_text(path.display().to_string()).clicked() {
                    self.open_paths(&[path]);
                }
            }
        });
    }

    pub fn show_menu(&mut self, ctx: &Context) {
        let Some(mut menu) = self.menu.take() else {
            return;
        };
        let d = self.design.clone();
        let mut hit = None;
        let mut path = None;
        let area = egui::Area::new(Id::new("menu"))
            .order(egui::Order::Foreground)
            .fixed_pos(menu.at)
            .constrain(true)
            .show(ctx, |ui| {
                Frame::menu(ui.style()).show(ui, |ui| {
                    ui.set_width(330.);
                    ui.spacing_mut().item_spacing.y = 0.;
                    match &menu.items {
                        MenuItems::Hits(_, hits) => {
                            for (i, h) in hits.iter().enumerate() {
                                let mut text = h.label.clone();
                                if h.title != h.label {
                                    let start: String = h.title.chars().take(42).collect();
                                    text = format!("{text}   {start}");
                                }
                                if d.item(ui, &text, Some(h.icon), false, 29.).clicked() {
                                    hit = Some(i);
                                }
                            }
                        }
                        MenuItems::Recent if self.prefs.recent.is_empty() => {
                            ui.add_enabled_ui(false, |ui| {
                                d.item(ui, "No recent files", None, false, 29.);
                            });
                        }
                        MenuItems::Recent => {
                            for p in &self.prefs.recent {
                                let name = file_name(p);
                                if d.item(ui, &name, Some("file-text"), false, 29.).clicked() {
                                    path = Some(p.clone());
                                }
                            }
                        }
                    }
                });
            });
        let outside = ctx.input(|i| {
            i.pointer.any_pressed()
                && i.pointer
                    .interact_pos()
                    .is_some_and(|p| !area.response.rect.contains(p))
                || i.key_pressed(egui::Key::Escape)
        });
        if let Some(path) = path {
            self.open_paths(&[path]);
        } else if let (Some(i), MenuItems::Hits(page, hits)) = (hit, &menu.items) {
            self.select_hit(*page, &hits[i]);
        } else if menu.fresh || !outside {
            menu.fresh = false;
            self.menu = Some(menu);
        }
    }

    pub fn open_preferences(&mut self) {
        self.dialog = Some(Dialog::preferences(&self.prefs));
    }
    pub fn toggle_original(&mut self) {
        let Some(s) = self.doc_mut() else { return };
        s.original = !s.original;
        self.refresh(true);
    }
    pub fn set_mode(&mut self, mode: Mode) {
        if mode == Mode::Region && !self.options.manual {
            self.set_option(|o| o.manual = true);
        }
        self.mode = mode;
        self.direct = None;
        self.leave_original();
    }
    /// Editing always happens on the result, never on the source view.
    pub fn leave_original(&mut self) {
        if let Some(s) = self.doc_mut()
            && s.original
        {
            s.original = false;
            self.canvas.rebind(true);
        }
    }
    pub fn switch_tab(&mut self, tab: Tab) {
        self.tab = tab;
        self.mode = match tab {
            Tab::Edit => Mode::Text,
            Tab::Layers => Mode::Select,
            Tab::Review => Mode::Highlight,
            _ => Mode::Hand,
        };
        self.folded = false;
        self.focus = None;
        self.direct = None;
        self.layers.key = None;
        if self.mode != Mode::Hand {
            self.leave_original();
        }
    }
    pub fn warn_all(title: &str, errors: &[String]) {
        if !errors.is_empty() {
            let shown: Vec<_> = errors.iter().take(8).map(String::as_str).collect();
            native::warn(title, &shown.join("\n"));
        }
    }
}

fn home_color(d: &Design) -> Color32 {
    if d.theme.dark {
        Color32::from_gray(0x14)
    } else {
        Color32::from_gray(0xed)
    }
}

fn marked(s: &Session) -> String {
    format!("{}{}", if s.dirty() { "* " } else { "" }, s.name())
}

fn thumbnail(ctx: &Context, s: &mut Session, p: usize) -> Result<TextureHandle> {
    let rendered = s.rendered(p)?;
    let (w, h) = page::size(&rendered)?;
    let zoom = 120. * ctx.pixels_per_point() / w.max(h).max(1.);
    let pixels = page::render(&rendered, zoom)?;
    Ok(super::canvas::texture(ctx, "thumbnail", &pixels))
}
