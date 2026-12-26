//! Colours, fonts and the small set of widgets every part of Studio shares.
use super::icons::Icons;
use crate::edit::text::Face;
use eframe::egui::{
    self, Align2, Color32, Context, CornerRadius, FontData, FontDefinitions, FontFamily, FontId,
    Id, Pos2, Rect, Response, Sense, Stroke, StrokeKind, Ui, Vec2, epaint::text::FontInsert, pos2,
    vec2,
};
use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, PartialEq)]
pub struct Theme {
    pub dark: bool,
    pub bg: Color32,
    pub fg: Color32,
    pub muted: Color32,
    pub edge: Color32,
    pub hover: Color32,
    pub selected: Color32,
    pub canvas: Color32,
    pub icon: Color32,
    pub icon_off: Color32,
    pub icon_hot: Color32,
    /// Side of a toolbar icon.
    pub size: f32,
}

const fn grey(v: u8) -> Color32 {
    Color32::from_gray(v)
}

impl Theme {
    pub fn new(dark: bool, size: f32) -> Self {
        if dark {
            Self {
                dark,
                bg: grey(0x22),
                fg: grey(0xf2),
                muted: grey(0xb7),
                edge: grey(0x41),
                hover: grey(0x36),
                selected: grey(0x50),
                canvas: grey(0x15),
                icon: grey(0xee),
                icon_off: grey(0x85),
                icon_hot: grey(0xff),
                size,
            }
        } else {
            Self {
                dark,
                bg: grey(0xff),
                fg: grey(0x21),
                muted: grey(0x66),
                edge: grey(0xe2),
                hover: grey(0xf2),
                selected: grey(0xe3),
                canvas: grey(0xe7),
                icon: grey(0x25),
                icon_off: grey(0xb3),
                icon_hot: grey(0x11),
                size,
            }
        }
    }

    pub fn apply(&self, ctx: &Context) {
        let mut v = if self.dark {
            egui::Visuals::dark()
        } else {
            egui::Visuals::light()
        };
        v.override_text_color = Some(self.fg);
        v.panel_fill = self.bg;
        v.window_fill = self.bg;
        v.window_stroke = Stroke::new(1_f32, self.edge);
        v.window_corner_radius = CornerRadius::same(10);
        v.menu_corner_radius = CornerRadius::same(6);
        v.extreme_bg_color = self.bg;
        v.selection.bg_fill = self.selected;
        v.selection.stroke = Stroke::new(1_f32, self.muted);
        v.text_cursor.stroke = Stroke::new(1.2_f32, self.fg);
        for (w, fill, edge) in [
            (&mut v.widgets.noninteractive, self.bg, self.edge),
            (&mut v.widgets.inactive, self.bg, self.edge),
            (&mut v.widgets.hovered, self.hover, self.edge),
            (&mut v.widgets.active, self.selected, self.muted),
            (&mut v.widgets.open, self.hover, self.muted),
        ] {
            w.bg_fill = fill;
            w.weak_bg_fill = fill;
            w.bg_stroke = Stroke::new(1_f32, edge);
            // Only scroll bars use this. Text has its own colour.
            w.fg_stroke = Stroke::new(1_f32, self.muted);
            w.corner_radius = CornerRadius::same(6);
            w.expansion = 0.;
        }
        let scroll = egui::style::ScrollStyle {
            bar_width: 6.,
            floating: false,
            bar_inner_margin: 3.,
            bar_outer_margin: 3.,
            foreground_color: true,
            ..egui::style::ScrollStyle::solid()
        };
        ctx.all_styles_mut(|s| {
            s.visuals = v.clone();
            s.spacing.item_spacing = vec2(5., 5.);
            s.spacing.button_padding = vec2(10., 6.);
            s.spacing.interact_size.y = 30.;
            s.spacing.scroll = scroll;
            s.interaction.selectable_labels = false;
            s.interaction.tooltip_delay = 0.5;
            for (style, font) in &mut s.text_styles {
                font.size = if *style == egui::TextStyle::Small {
                    12.
                } else {
                    13.
                };
                font.family = FontFamily::Proportional;
            }
        });
    }
}

pub fn semibold() -> FontFamily {
    FontFamily::Name("semibold".into())
}
pub fn bold() -> FontFamily {
    FontFamily::Name("bold".into())
}

/// Segoe UI for the interface, with egui's own fonts behind it for missing symbols.
pub fn install_fonts(ctx: &Context) {
    let mut fonts = FontDefinitions::default();
    let fallback = fonts.families[&FontFamily::Proportional].clone();
    let folder =
        std::env::var_os("WINDIR").map_or_else(|| "C:/Windows".into(), std::path::PathBuf::from);
    for (family, file) in [
        (FontFamily::Proportional, "segoeui.ttf"),
        (semibold(), "seguisb.ttf"),
        (bold(), "segoeuib.ttf"),
    ] {
        let mut names = fallback.clone();
        if let Ok(data) = std::fs::read(folder.join("Fonts").join(file)) {
            fonts
                .font_data
                .insert(file.into(), FontData::from_owned(data).into());
            names.insert(0, file.into());
        }
        fonts.families.insert(family, names);
    }
    ctx.set_fonts(fonts);
}

/// Document font for the text editor. Falls back to the interface font for one frame
/// while a face is being loaded.
pub fn document_font(ctx: &Context, face: Face) -> FontFamily {
    let name: Arc<str> = format!(
        "{}{}{}",
        face.family,
        if face.bold { " bold" } else { "" },
        if face.italic { " italic" } else { "" }
    )
    .into();
    let family = FontFamily::Name(name.clone());
    if ctx.fonts(|f| f.families().contains(&family)) {
        return family;
    }
    if let Ok(data) = face.data() {
        ctx.add_font(FontInsert {
            name: name.to_string(),
            data: FontData::from_owned(data.to_vec()),
            families: vec![egui::epaint::text::InsertFontFamily {
                family,
                priority: egui::epaint::text::FontPriority::Highest,
            }],
        });
        ctx.request_repaint();
    }
    FontFamily::Proportional
}

/// Theme and icon cache, passed to everything that draws.
#[derive(Clone)]
pub struct Design {
    pub theme: Theme,
    icons: Arc<Mutex<Icons>>,
}

impl Design {
    pub fn new(theme: Theme) -> Self {
        Self {
            theme,
            icons: Arc::default(),
        }
    }

    /// Paints an icon centred on `at`.
    pub fn icon(&self, ui: &egui::Painter, name: &'static str, at: Pos2, size: f32, tint: Color32) {
        let mut icons = self.icons.lock().unwrap_or_else(|e| e.into_inner());
        let texture = icons.get(ui.ctx(), name, size);
        let step = ui.ctx().pixels_per_point();
        let corner = ((at - Vec2::splat(size / 2.)).to_vec2() * step).round() / step;
        ui.image(
            texture.id(),
            Rect::from_min_size(corner.to_pos2(), Vec2::splat(size)),
            Rect::from_min_max(pos2(0., 0.), pos2(1., 1.)),
            tint,
        );
    }

    fn tint(&self, r: &Response) -> Color32 {
        match () {
            _ if !r.enabled() => self.theme.icon_off,
            _ if r.hovered() => self.theme.icon_hot,
            _ => self.theme.icon,
        }
    }

    /// Icon button. `on` draws it pressed.
    pub fn tool(&self, ui: &mut Ui, icon: &'static str, hint: &str, on: bool) -> Response {
        self.tool_sized(ui, icon, hint, on, self.theme.size, self.theme.size + 16.)
    }
    pub fn tool_sized(
        &self,
        ui: &mut Ui,
        icon: &'static str,
        hint: &str,
        on: bool,
        size: f32,
        side: f32,
    ) -> Response {
        let (rect, r) = ui.allocate_exact_size(Vec2::splat(side), Sense::click());
        r.widget_info(|| {
            egui::WidgetInfo::selected(egui::WidgetType::Button, ui.is_enabled(), on, hint)
        });
        self.back(ui, rect, &r, on, 7);
        self.icon(ui.painter(), icon, rect.center(), size, self.tint(&r));
        finish(r, hint)
    }

    fn back(&self, ui: &Ui, rect: Rect, r: &Response, on: bool, radius: u8) {
        let t = &self.theme;
        let fill = match () {
            _ if on || r.is_pointer_button_down_on() => t.selected,
            _ if r.hovered() && r.enabled() => t.hover,
            _ => Color32::TRANSPARENT,
        };
        let edge = if r.has_focus() {
            Stroke::new(1_f32, t.muted)
        } else {
            Stroke::NONE
        };
        ui.painter()
            .rect(rect, radius, fill, edge, StrokeKind::Inside);
    }

    /// Text button.
    pub fn push(&self, ui: &mut Ui, text: &str) -> Response {
        self.button(ui, text, None, false)
    }
    /// Filled button for the main action.
    pub fn primary(&self, ui: &mut Ui, text: &str, icon: Option<&'static str>) -> Response {
        self.button(ui, text, icon, true)
    }
    fn button(
        &self,
        ui: &mut Ui,
        text: &str,
        icon: Option<&'static str>,
        primary: bool,
    ) -> Response {
        let t = &self.theme;
        let font = FontId::new(13., semibold());
        let color = match () {
            _ if !ui.is_enabled() => t.icon_off,
            _ if primary => t.bg,
            _ => t.fg,
        };
        let galley = ui.painter().layout_no_wrap(text.into(), font, color);
        let lead = if icon.is_some() { 23. } else { 0. };
        let pad = if primary {
            vec2(18., 8.)
        } else {
            vec2(10., 6.)
        };
        let (rect, r) =
            ui.allocate_exact_size(galley.size() + vec2(lead, 0.) + pad * 2., Sense::click());
        r.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), text)
        });
        if primary {
            let fill = match () {
                _ if !r.enabled() => t.selected,
                _ if r.hovered() => t.muted,
                _ => t.fg,
            };
            ui.painter().rect_filled(rect, 7, fill);
        } else {
            self.back(ui, rect, &r, false, 7);
        }
        if let Some(name) = icon {
            let at = pos2(rect.left() + pad.x + 8.5, rect.center().y);
            self.icon(ui.painter(), name, at, 17., color);
        }
        ui.painter()
            .galley(rect.min + pad + vec2(lead, 0.), galley, color);
        finish(r, "")
    }

    /// Short vertical separator between toolbar groups.
    pub fn line(&self, ui: &mut Ui) {
        let (rect, _) = ui.allocate_exact_size(vec2(1., 23.), Sense::hover());
        ui.painter().rect_filled(rect, 0, self.theme.edge);
    }

    pub fn muted(&self, ui: &mut Ui, text: impl Into<String>) -> Response {
        ui.label(egui::RichText::new(text).size(12.).color(self.theme.muted))
    }

    pub fn checkbox(
        &self,
        ui: &mut Ui,
        on: bool,
        text: &str,
        strong: bool,
        width: f32,
    ) -> Response {
        let t = &self.theme;
        let family = if strong {
            semibold()
        } else {
            FontFamily::Proportional
        };
        let color = if ui.is_enabled() { t.fg } else { t.icon_off };
        let galley = ui
            .painter()
            .layout_no_wrap(text.into(), FontId::new(13., family), color);
        let size = vec2((galley.size().x + 22.).max(width), 24.);
        let (rect, r) = ui.allocate_exact_size(size, Sense::click());
        r.widget_info(|| {
            egui::WidgetInfo::selected(egui::WidgetType::Checkbox, ui.is_enabled(), on, text)
        });
        self.check_mark(ui, pos2(rect.left() + 8., rect.center().y), on);
        let at = pos2(rect.left() + 22., rect.center().y - galley.size().y / 2.);
        ui.painter().galley(at, galley, color);
        finish(r, "")
    }
    pub fn check_mark(&self, ui: &Ui, center: Pos2, on: bool) {
        let t = &self.theme;
        let area = Rect::from_center_size(center, Vec2::splat(16.));
        let fill = if on { grey(0x32) } else { t.bg };
        ui.painter().rect(
            area,
            3,
            fill,
            Stroke::new(1_f32, t.muted),
            StrokeKind::Inside,
        );
        if on {
            self.icon(ui.painter(), "tick", center, 13., Color32::WHITE);
        }
    }

    /// Drop-down list. Returns the row that was picked.
    pub fn combo<T: AsRef<str>>(
        &self,
        ui: &mut Ui,
        id: impl std::hash::Hash,
        hint: &str,
        current: &str,
        items: &[T],
        width: f32,
    ) -> Option<usize> {
        let t = self.theme;
        let popup = ui.make_persistent_id(id);
        let (rect, r) = ui.allocate_exact_size(vec2(width, 31.), Sense::click());
        r.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, ui.is_enabled(), current)
        });
        let edge = if r.has_focus() { t.muted } else { t.edge };
        ui.painter()
            .rect(rect, 6, t.bg, Stroke::new(1_f32, edge), StrokeKind::Inside);
        let color = if ui.is_enabled() { t.fg } else { t.icon_off };
        elided(
            ui.painter(),
            rect.shrink2(vec2(7., 0.)).with_max_x(rect.right() - 21.),
            current,
            color,
        );
        let arrow = pos2(rect.right() - 12., rect.center().y);
        self.icon(ui.painter(), "chevron-down", arrow, 13., color);
        if r.clicked() {
            ui.memory_mut(|m| m.toggle_popup(popup));
        }
        let r = finish(r, hint);
        let mut picked = None;
        egui::popup_below_widget(
            ui,
            popup,
            &r,
            egui::PopupCloseBehavior::CloseOnClick,
            |ui| {
                ui.set_width(width.max(rect.width()) - 12.);
                ui.spacing_mut().item_spacing.y = 0.;
                egui::ScrollArea::vertical().max_height(330.).show_rows(
                    ui,
                    28.,
                    items.len(),
                    |ui, rows| {
                        for i in rows {
                            let text = items[i].as_ref();
                            if self.item(ui, text, None, text == current, 28.).clicked() {
                                picked = Some(i);
                            }
                        }
                    },
                );
            },
        );
        picked
    }

    /// Full-width list or menu row.
    pub fn item(
        &self,
        ui: &mut Ui,
        text: &str,
        icon: Option<&'static str>,
        on: bool,
        height: f32,
    ) -> Response {
        let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
        r.widget_info(|| {
            egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, ui.is_enabled(), on, text)
        });
        self.back(ui, rect, &r, on, 4);
        let color = if ui.is_enabled() {
            self.theme.fg
        } else {
            self.theme.icon_off
        };
        let mut left = rect.left() + 7.;
        if let Some(name) = icon {
            self.icon(
                ui.painter(),
                name,
                pos2(left + 8., rect.center().y),
                16.,
                color,
            );
            left += 25.;
        }
        elided(
            ui.painter(),
            rect.with_min_x(left).with_max_x(rect.right() - 5.),
            text,
            color,
        );
        finish(r, "")
    }

    /// Single-line text input. Returns the response and whether Enter was pressed.
    pub fn input(
        &self,
        ui: &mut Ui,
        id: Id,
        value: &mut String,
        hint: &str,
        width: f32,
        align: egui::Align,
    ) -> (Response, bool) {
        let r = ui.add_sized(
            [width, 31.],
            egui::TextEdit::singleline(value)
                .id(id)
                .hint_text(egui::RichText::new(hint).color(self.theme.icon_off))
                .margin(egui::Margin::symmetric(7, 0))
                .horizontal_align(align)
                .vertical_align(egui::Align::Center),
        );
        let entered = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        (r, entered)
    }

    /// Number input that reports a value once editing ends.
    pub fn number(&self, ui: &mut Ui, id: Id, hint: &str, value: f32, spec: Number) -> Option<f32> {
        let mut text = ui
            .data(|d| d.get_temp::<String>(id))
            .unwrap_or_else(|| format!("{value:.*}{}", spec.decimals, spec.suffix));
        let (r, _) = self.input(ui, id, &mut text, "", spec.width, egui::Align::Min);
        let mut result = None;
        if r.has_focus() {
            ui.data_mut(|d| d.insert_temp(id, text));
        } else if r.lost_focus() {
            ui.data_mut(|d| d.remove::<String>(id));
            result = text
                .trim_end_matches(|c: char| !c.is_ascii_digit())
                .trim()
                .replace(',', ".")
                .parse::<f32>()
                .ok()
                .map(|v| v.clamp(spec.min, spec.max));
        }
        finish(r, hint);
        result
    }
}

#[derive(Clone, Copy)]
pub struct Number {
    pub min: f32,
    pub max: f32,
    pub decimals: usize,
    pub suffix: &'static str,
    pub width: f32,
}

fn finish(r: Response, hint: &str) -> Response {
    let r = r.on_hover_cursor(egui::CursorIcon::PointingHand);
    if hint.is_empty() {
        r
    } else {
        r.on_hover_text(hint)
    }
}

/// One line of text cut with an ellipsis, centred vertically.
pub fn elided(painter: &egui::Painter, rect: Rect, text: &str, color: Color32) {
    let line = text.replace(['\n', '\r'], " ");
    let mut job = egui::text::LayoutJob::simple_singleline(line, FontId::proportional(13.), color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(rect.width().max(1.));
    let galley = painter.layout_job(job);
    painter.galley(
        pos2(rect.left(), rect.center().y - galley.size().y / 2.),
        galley,
        color,
    );
}

/// Keeps the start and the end of a long file name.
pub fn short(name: &str, limit: usize) -> String {
    let count = name.chars().count();
    if count <= limit {
        return name.into();
    }
    let start: String = name.chars().take(limit - 10).collect();
    let end: String = name.chars().skip(count - 9).collect();
    format!("{start}…{end}")
}

pub fn centered_text(
    painter: &egui::Painter,
    rect: Rect,
    text: &str,
    font: FontId,
    color: Color32,
) {
    painter.text(rect.center(), Align2::CENTER_CENTER, text, font, color);
}

#[cfg(test)]
mod tests {
    #[test]
    fn long_names_keep_both_ends() {
        assert_eq!(super::short("ngắn.pdf", 26), "ngắn.pdf");
        let name = super::short("ĐỀ THI THỬ TNTHPT MÔN HÓA 18-ĐỀ.pdf", 26);
        assert_eq!(name, "ĐỀ THI THỬ TNTHP…18-ĐỀ.pdf");
        assert_eq!(name.chars().count(), 26);
    }
}
