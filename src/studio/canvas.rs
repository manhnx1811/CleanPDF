//! The scrolling page view: rendering, outlines, hover, drawing, dragging and zoom.
use super::{
    App, Mode,
    chrome::{Menu, MenuItems},
    design::Design,
    prefs::Tab,
};
use crate::{
    edit::{
        layers::{Hit, LayerMap},
        objects::Kind,
        session::Session,
    },
    pdf::{Rect, geom::apply, page},
};
use anyhow::Result;
use eframe::egui::{
    self, Color32, ColorImage, Context, CursorIcon, FontId, Id, Key, Painter, Pos2, Sense, Shape,
    Stroke, StrokeKind, TextureHandle, TextureOptions, Ui, Vec2, pos2, vec2,
};
use std::collections::{HashMap, hash_map::Entry};

/// Pages kept rendered beyond the visible ones.
const SPARE: usize = 4;
/// Largest side of a rendered page, in pixels.
const MAX_SIDE: f32 = 3800.;
const SCROLL_BAR: f32 = 12.;
/// Pointer travel that turns a click into a drag.
const DRAG: f32 = 6.;
/// The pointer must rest this long before an unknown page is analysed, in seconds.
const REST: f32 = 0.045;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Fit {
    #[default]
    Page,
    Width,
    None,
}

#[derive(Clone, Copy)]
enum Gesture {
    /// Content point held under the pointer.
    Pan(Pos2),
    /// Page and two corners, in content coordinates.
    Draw(usize, Pos2, Pos2),
    /// The selected object: start and current place on screen.
    Move {
        resize: bool,
        base: egui::Rect,
        now: egui::Rect,
    },
}

struct Rendered {
    scale: f32,
    image: Result<TextureHandle, String>,
    used: u64,
}

#[derive(PartialEq)]
struct LayoutKey {
    sizes: Vec<(f32, f32)>,
    area: Vec2,
    fit: Fit,
    zoom: f32,
}

pub struct Canvas {
    pub zoom: f32,
    pub frames: bool,
    /// Ignore the press that just closed a text field.
    pub swallow: bool,
    fit: Fit,
    /// Page places in content coordinates.
    pages: Vec<egui::Rect>,
    content: Vec2,
    offset: Vec2,
    view: egui::Rect,
    layout: Option<LayoutKey>,
    /// Set by [`Self::rebind`]: whether to keep the place on the page.
    rebound: Option<bool>,
    pending: Option<(usize, Option<Rect>)>,
    images: HashMap<usize, Rendered>,
    maps: HashMap<usize, LayerMap>,
    hover: Option<(usize, Vec<Hit>)>,
    gesture: Option<Gesture>,
    origin: Pos2,
    moved: bool,
    scrolled_at: f64,
}
impl Default for Canvas {
    fn default() -> Self {
        Self {
            zoom: 1.,
            frames: true,
            swallow: false,
            fit: Fit::Page,
            pages: Vec::new(),
            content: Vec2::ZERO,
            offset: Vec2::ZERO,
            view: egui::Rect::NOTHING,
            layout: None,
            rebound: Some(false),
            pending: None,
            images: HashMap::new(),
            maps: HashMap::new(),
            hover: None,
            gesture: None,
            origin: Pos2::ZERO,
            moved: false,
            scrolled_at: 0.,
        }
    }
}

pub fn texture(ctx: &Context, name: &str, pixels: &mupdf::Pixmap) -> TextureHandle {
    let (w, h) = (pixels.width() as usize, pixels.height() as usize);
    let rows = pixels.samples().chunks(pixels.stride() as usize);
    let image = ColorImage {
        size: [w, h],
        pixels: rows
            .take(h)
            .flat_map(|row| row[..w * 3].as_chunks::<3>().0)
            .map(|[r, g, b]| Color32::from_rgb(*r, *g, *b))
            .collect(),
    };
    ctx.load_texture(name, image, TextureOptions::LINEAR)
}

fn full() -> egui::Rect {
    egui::Rect::from_min_max(pos2(0., 0.), pos2(1., 1.))
}

impl Canvas {
    pub fn with_frames(frames: bool) -> Self {
        Self {
            frames,
            ..Default::default()
        }
    }
    pub fn fit_page(&mut self) {
        self.fit = Fit::Page;
    }
    pub fn fit_width(&mut self) {
        self.fit = Fit::Width;
    }
    pub fn zoom_by(&mut self, factor: f32) {
        self.fit = Fit::None;
        self.zoom = (self.zoom * factor).clamp(0.1, 5.);
    }
    /// Shows a page. `focus` is an area on it, in displayed page coordinates.
    pub fn goto(&mut self, index: usize, focus: Option<Rect>) {
        self.pending = Some((index, focus));
    }
    /// Forgets everything drawn from the document. `stay` keeps the scroll position.
    pub fn rebind(&mut self, stay: bool) {
        self.images.clear();
        self.forget_layers();
        self.gesture = None;
        self.rebound = Some(stay && self.rebound.unwrap_or(true));
    }
    pub fn forget_layers(&mut self) {
        self.maps.clear();
        self.hover = None;
    }

    fn arrange(&mut self, s: &mut Session, area: Vec2) {
        let sizes: Vec<_> = s.state.order.iter().map(|p| s.page_size(*p)).collect();
        let w = area.x - SCROLL_BAR;
        let widest = sizes.iter().map(|p| p.0).fold(1., f32::max);
        let tallest = sizes.iter().map(|p| p.1).fold(1., f32::max);
        if self.fit != Fit::None {
            let mut zoom = (w - 60.) / widest;
            if self.fit == Fit::Page {
                zoom = zoom.min((area.y - 42.) / tallest);
            }
            self.zoom = zoom.clamp(0.1, 5.);
        }
        let zoom = self.zoom;
        let key = LayoutKey {
            sizes,
            area,
            fit: self.fit,
            zoom,
        };
        let rebound = self.rebound.take();
        if rebound.is_some() || self.layout.as_ref() != Some(&key) {
            let stay = rebound.unwrap_or(true);
            let old = self.pages.get(s.index).filter(|_| stay);
            let fraction = old.map(|r| (self.offset.y - r.top()) / r.height().max(1.));
            let middle = (self.offset.x + w / 2.) / self.content.x.max(1.);
            let width = w.max(widest * zoom + 40.);
            let mut y = 20.;
            self.pages.clear();
            for (pw, ph) in &key.sizes {
                let size = vec2(pw * zoom, ph * zoom);
                let left = (width - size.x) / 2.;
                self.pages
                    .push(egui::Rect::from_min_size(pos2(left, y), size));
                y += size.y + 20.;
            }
            self.content = vec2(width, y);
            let r = self.pages[s.index];
            self.offset.y = match fraction {
                Some(f) => r.top() + f * r.height(),
                None => r.top() - 20.,
            };
            self.offset.x = middle * width - w / 2.;
            self.layout = Some(key);
        }
        if let Some((i, focus)) = self.pending.take() {
            let i = i.min(self.pages.len() - 1);
            s.index = i;
            let r = self.pages[i];
            self.offset.y = r.top() - 20.;
            if let Some(f) = focus {
                let center = r.top() + (f.y0 + f.y1) / 2. * zoom;
                let y = self.offset.y.max(center - area.y * 0.46);
                self.offset.y = y.min(r.bottom() - area.y * 0.68).max(r.top() - 20.);
                self.offset.x = r.left() + f.x0 * zoom - w * 0.25;
            }
        }
        let below = if self.content.x > w {
            area.y - SCROLL_BAR
        } else {
            area.y
        };
        let limit = (self.content - vec2(w, below)).max(Vec2::ZERO);
        self.offset = self.offset.clamp(Vec2::ZERO, limit);
    }

    fn to_content(&self, at: Pos2) -> Pos2 {
        at - self.view.min.to_vec2() + self.offset
    }
    fn page_on_screen(&self, i: usize) -> egui::Rect {
        self.pages[i].translate(self.view.min.to_vec2() - self.offset)
    }
    fn on_screen(&self, i: usize, r: &Rect) -> egui::Rect {
        let origin = self.page_on_screen(i).min.to_vec2();
        let r = r.scale(self.zoom, self.zoom);
        egui::Rect::from_min_max(pos2(r.x0, r.y0), pos2(r.x1, r.y1)).translate(origin)
    }
    fn page_under(&self, at: Pos2) -> Option<usize> {
        let at = self.to_content(at);
        self.pages.iter().position(|r| r.contains(at))
    }
    /// Screen point to displayed page coordinates.
    fn on_page(&self, i: usize, at: Pos2) -> (f32, f32) {
        let p = (at - self.page_on_screen(i).min) / self.zoom;
        (p.x, p.y)
    }

    fn hit_test(&mut self, s: &mut Session, at: Pos2) -> Option<(usize, Vec<Hit>)> {
        let i = self.page_under(at)?;
        let p = s.state.order[i];
        let (x, y) = self.on_page(i, at);
        let map = match self.maps.entry(p) {
            Entry::Occupied(known) => known.into_mut(),
            Entry::Vacant(free) => free.insert(LayerMap::new(s, p).ok()?),
        };
        let hits: Vec<Hit> = map.at(x, y, self.zoom).cloned().collect();
        (!hits.is_empty()).then_some((i, hits))
    }

    fn paint_page(&mut self, painter: &Painter, s: &mut Session, i: usize, frame: u64) {
        let ctx = painter.ctx();
        let p = s.state.order[i];
        let rect = self.page_on_screen(i);
        let (w, h) = s.page_size(p);
        let scale = (self.zoom * ctx.pixels_per_point()).min(MAX_SIDE / w.max(h));
        let known = self.images.get(&p).is_some_and(|r| r.scale == scale);
        if !known {
            let image = s
                .rendered(p)
                .and_then(|page| page::render(&page, scale))
                .map(|pixels| texture(ctx, "page", &pixels))
                .map_err(|e| format!("{e:#}"));
            self.images.insert(
                p,
                Rendered {
                    scale,
                    image,
                    used: frame,
                },
            );
        }
        let shadow = egui::Rect::from_min_max(rect.min - vec2(1., 0.), rect.max + vec2(1., 2.));
        painter.rect_filled(shadow, 0, Color32::from_black_alpha(38));
        let Some(rendered) = self.images.get_mut(&p) else {
            return;
        };
        rendered.used = frame;
        match &rendered.image {
            Ok(image) => _ = painter.image(image.id(), rect, full(), Color32::WHITE),
            Err(e) => {
                painter.rect_filled(rect, 0, Color32::WHITE);
                let font = FontId::proportional(13.);
                let text = painter.layout(e.clone(), font, Color32::BLACK, rect.width() - 20.);
                painter.galley(rect.center() - text.size() / 2., text, Color32::BLACK);
            }
        }
    }
}

fn dashed(painter: &Painter, r: egui::Rect, stroke: Stroke) {
    let corners = [
        r.left_top(),
        r.right_top(),
        r.right_bottom(),
        r.left_bottom(),
        r.left_top(),
    ];
    painter.extend(Shape::dashed_line(
        &corners,
        stroke,
        4. * stroke.width,
        2. * stroke.width,
    ));
}
fn outline(painter: &Painter, r: egui::Rect, active: bool) {
    painter.rect_stroke(r, 0, Stroke::new(3_f32, Color32::WHITE), StrokeKind::Middle);
    if active {
        painter.rect_stroke(r, 0, Stroke::new(2_f32, Color32::BLACK), StrokeKind::Middle);
    } else {
        dashed(painter, r, Stroke::new(1_f32, Color32::BLACK));
    }
}

impl App {
    pub fn show_canvas(&mut self, ui: &mut Ui, d: &Design) {
        let Some(current) = self.current else { return };
        let editing = self.editing();
        let c = &mut self.canvas;
        c.arrange(&mut self.docs[current], ui.available_size());
        let before = c.offset;
        let content = c.content;
        let whole = ui.available_rect_before_wrap();
        let side = whole.with_min_x(whole.right() - SCROLL_BAR);
        ui.painter().rect_filled(side, 0, d.theme.bg);
        if content.x > whole.width() - SCROLL_BAR {
            let below = whole.with_min_y(whole.bottom() - SCROLL_BAR);
            ui.painter().rect_filled(below, 0, d.theme.bg);
        }
        let area = egui::ScrollArea::both()
            .id_salt("pages")
            .auto_shrink(false)
            .drag_to_scroll(false)
            .scroll_offset(c.offset)
            .show(ui, |ui| ui.allocate_space(content));
        c.view = area.inner_rect;
        c.offset = area.state.offset;
        if (c.offset - before).length() > 0.5 {
            c.scrolled_at = self.time;
            if !editing {
                let y = c.offset.y + c.view.height() * 0.36;
                let i = c.pages.iter().position(|r| r.bottom() > y);
                self.docs[current].index = i.unwrap_or(c.pages.len() - 1);
            }
        }
        let view = c.view;
        let r = ui.interact(view, Id::new("page-view"), Sense::click_and_drag());
        let painter = ui.painter().with_clip_rect(view);

        let visible: Vec<usize> = (0..c.pages.len())
            .filter(|i| c.page_on_screen(*i).intersects(view))
            .collect();
        let frame = ui.ctx().cumulative_pass_nr();
        for i in &visible {
            c.paint_page(&painter, &mut self.docs[current], *i, frame);
        }
        while c.images.len() > visible.len() + SPARE {
            let oldest = c.images.iter().min_by_key(|(_, r)| r.used).map(|(p, _)| *p);
            oldest.and_then(|p| c.images.remove(&p));
        }
        for i in visible {
            self.paint_overlay(&painter, i);
        }

        if r.hovered() {
            self.wheel_zoom(ui.ctx());
        }
        self.scroll_keys(ui.ctx());
        self.pointer(ui.ctx(), &r);
        if self.canvas.gesture.is_none() {
            self.paint_hover(&painter, d);
        }
        self.paint_gesture(&painter);
        if let Some(place) = self.direct_on_screen() {
            self.show_direct(ui, d, place, view);
        }
        self.canvas.swallow = false;
    }

    /// The selected object's place, while its page is the current one.
    fn direct_on_screen(&self) -> Option<egui::Rect> {
        let (direct, s) = (self.direct.as_ref()?, self.doc()?);
        if s.page() != direct.page {
            return None;
        }
        let shown = direct.bounds.transform(&s.view(direct.page));
        Some(self.canvas.on_screen(s.index, &shown))
    }

    fn paint_overlay(&self, painter: &Painter, i: usize) {
        let Some(s) = self.doc() else { return };
        let p = s.state.order[i];
        let view = s.view(p);
        let draw = |r: &Rect, active| {
            outline(
                painter,
                self.canvas.on_screen(i, &r.transform(&view)),
                active,
            );
        };
        if self.canvas.frames {
            s.active_regions(p).iter().for_each(|(_, r)| draw(r, false));
            s.edge_regions(p).iter().for_each(|r| draw(r, false));
            if !s.original && !s.state.hidden.contains(&(p, Kind::Box)) {
                let boxes = s.state.boxes.iter().filter(|b| b.page == p);
                boxes.for_each(|b| draw(&s.box_bounds(b), false));
            }
        }
        if self.tab == Tab::Repeats {
            let group = self.repeats.current().iter().filter(|o| o.page == p);
            group.for_each(|o| draw(&o.bounds, false));
        }
        if let Some((_, r)) = self.focus.filter(|f| f.0 == p && !self.editing()) {
            draw(&r, true);
        }
    }

    fn wheel_zoom(&mut self, ctx: &Context) {
        ctx.input(|i| {
            for event in &i.events {
                if let egui::Event::MouseWheel {
                    delta, modifiers, ..
                } = event
                    && modifiers.ctrl
                    && delta.y != 0.
                {
                    self.canvas
                        .zoom_by(if delta.y > 0. { 1.15 } else { 1. / 1.15 });
                }
            }
        });
    }
    fn scroll_keys(&mut self, ctx: &Context) {
        if ctx.wants_keyboard_input() || self.dialog.is_some() || self.job.is_some() {
            return;
        }
        let page = self.canvas.view.height();
        for (key, by) in [
            (Key::PageDown, vec2(0., page)),
            (Key::PageUp, vec2(0., -page)),
            (Key::ArrowDown, vec2(0., 45.)),
            (Key::ArrowUp, vec2(0., -45.)),
            (Key::ArrowRight, vec2(45., 0.)),
            (Key::ArrowLeft, vec2(-45., 0.)),
        ] {
            if ctx.input(|i| i.key_pressed(key)) {
                self.scroll_to(self.canvas.offset + by);
                ctx.request_repaint();
            }
        }
    }
    fn scroll_to(&mut self, offset: Vec2) {
        let c = &mut self.canvas;
        let limit = (c.content - c.view.size()).max(Vec2::ZERO);
        c.offset = offset.clamp(Vec2::ZERO, limit);
        let y = c.offset.y + c.view.height() * 0.36;
        let i = c
            .pages
            .iter()
            .position(|r| r.bottom() > y)
            .unwrap_or(c.pages.len() - 1);
        c.scrolled_at = self.time;
        if let Some(s) = self.doc_mut() {
            s.index = i;
        }
    }

    fn cursor(&self) -> CursorIcon {
        match self.mode {
            _ if self.doc().is_some_and(|s| s.original) => CursorIcon::Grab,
            Mode::Hand => CursorIcon::Grab,
            Mode::Select => CursorIcon::PointingHand,
            _ => CursorIcon::Crosshair,
        }
    }

    fn pointer(&mut self, ctx: &Context, r: &egui::Response) {
        let (at, pressed, released, second) = ctx.input(|i| {
            let p = &i.pointer;
            (
                p.interact_pos(),
                p.primary_pressed(),
                p.primary_released(),
                p.secondary_pressed(),
            )
        });
        let Some(at) = at else {
            self.canvas.hover = None;
            return;
        };
        if self.canvas.swallow {
            return;
        }
        if second && r.contains_pointer() {
            self.open_menu(at);
            return;
        }
        if pressed && r.contains_pointer() && self.canvas.view.contains(at) {
            self.press(at);
        }
        if self.canvas.gesture.is_some() {
            self.drag(at);
            let icon = match self.canvas.gesture {
                Some(Gesture::Pan(_)) => CursorIcon::Grabbing,
                Some(Gesture::Move { resize: true, .. }) => CursorIcon::ResizeNwSe,
                Some(Gesture::Move { .. }) => CursorIcon::Move,
                _ => self.cursor(),
            };
            ctx.set_cursor_icon(icon);
            if released {
                self.attempt(|a| a.release(at));
            }
            return;
        }
        if r.contains_pointer() {
            self.track(ctx, at);
        } else {
            self.canvas.hover = None;
        }
    }

    /// Whether the point is on the selected object, and on its resize handle.
    fn on_direct(&self, at: Pos2) -> Option<bool> {
        let place = self.direct_on_screen()?;
        let from = (place.right_bottom() - at).abs();
        let resize = from.x + from.y < 11.;
        (resize || place.contains(at)).then_some(resize)
    }

    fn track(&mut self, ctx: &Context, at: Pos2) {
        if self.editing() {
            self.canvas.hover = None;
            return;
        }
        if let Some(resize) = self.on_direct(at) {
            self.canvas.hover = None;
            let icon = if resize {
                CursorIcon::ResizeNwSe
            } else {
                CursorIcon::Move
            };
            ctx.set_cursor_icon(icon);
            return;
        }
        let Some(current) = self.current else { return };
        let s = &mut self.docs[current];
        let known = self.canvas.page_under(at).map(|i| s.state.order[i]);
        let known = known.is_none_or(|p| self.canvas.maps.contains_key(&p));
        let still = ctx.input(|i| i.pointer.time_since_last_movement());
        let still = still.min((self.time - self.canvas.scrolled_at) as f32);
        if known || still >= REST {
            self.canvas.hover = self.canvas.hit_test(s, at);
        } else {
            self.canvas.hover = None;
            ctx.request_repaint_after_secs(REST);
        }
        let pick = self.canvas.hover.is_some()
            && !s.original
            && matches!(self.mode, Mode::Hand | Mode::Select);
        ctx.set_cursor_icon(if pick {
            CursorIcon::PointingHand
        } else {
            self.cursor()
        });
    }

    fn open_menu(&mut self, at: Pos2) {
        let Some(current) = self.current else { return };
        let s = &mut self.docs[current];
        if s.original {
            return;
        }
        if let Some((i, hits)) = self.canvas.hit_test(s, at) {
            self.menu = Some(Menu {
                at,
                items: MenuItems::Hits(i, hits),
                fresh: true,
            });
        }
    }

    fn press(&mut self, at: Pos2) {
        self.canvas.origin = at;
        self.canvas.moved = false;
        if let Some((resize, base)) = self.on_direct(at).zip(self.direct_on_screen()) {
            self.canvas.gesture = Some(Gesture::Move {
                resize,
                base,
                now: base,
            });
            return;
        }
        let Some(i) = self.canvas.page_under(at) else {
            return;
        };
        let grab = self.canvas.to_content(at);
        let Some(s) = self.doc_mut() else { return };
        s.index = i;
        let original = s.original;
        self.canvas.gesture = Some(if self.mode == Mode::Hand || original {
            Gesture::Pan(grab)
        } else {
            Gesture::Draw(i, grab, grab)
        });
    }

    fn drag(&mut self, at: Pos2) {
        let from = at - self.canvas.origin;
        if from.length() >= DRAG {
            self.canvas.moved = true;
        }
        if !self.canvas.moved {
            return;
        }
        let point = self.canvas.to_content(at);
        match self.canvas.gesture {
            Some(Gesture::Pan(grab)) => self.scroll_to(self.canvas.offset + (grab - point)),
            Some(Gesture::Draw(i, a, _)) => {
                let b = self.canvas.pages[i].clamp(point);
                self.canvas.gesture = Some(Gesture::Draw(i, a, b));
            }
            Some(Gesture::Move { resize, base, .. }) => {
                let Some(i) = self.doc().map(|s| s.index) else {
                    return;
                };
                let page = self.canvas.page_on_screen(i);
                let mut now = base;
                if resize {
                    now.max = (base.max + from)
                        .max(base.min + Vec2::splat(5.))
                        .min(page.max);
                } else {
                    let room = (page.max - base.size()).max(page.min);
                    now = egui::Rect::from_min_size(
                        (base.min + from).clamp(page.min, room),
                        base.size(),
                    );
                }
                self.canvas.gesture = Some(Gesture::Move { resize, base, now });
            }
            None => (),
        }
    }

    fn release(&mut self, at: Pos2) -> Result<()> {
        let moved = self.canvas.moved;
        let Some(gesture) = self.canvas.gesture.take() else {
            return Ok(());
        };
        let Some(current) = self.current else {
            return Ok(());
        };
        let zoom = self.canvas.zoom;
        if let Gesture::Move { resize, now, .. } = gesture {
            if moved {
                let page = self.canvas.page_on_screen(self.docs[current].index);
                let r = now.translate(-page.min.to_vec2());
                let r = Rect::new(r.min.x, r.min.y, r.max.x, r.max.y);
                return self.transform_direct(r.scale(1. / zoom, 1. / zoom), resize);
            }
            if !resize {
                self.activate_direct();
            }
            return Ok(());
        }
        let s = &mut self.docs[current];
        if matches!(self.mode, Mode::Hand | Mode::Select) && !s.original {
            if moved {
                return Ok(());
            }
            if self.tab == Tab::Repeats {
                let (x, y) = self.canvas.on_page(s.index, at);
                let (x, y) = apply(&s.unview(s.page()), x, y);
                return self.repeat_at(x, y);
            }
            match self.canvas.hit_test(s, at) {
                Some((i, hits)) => self.select_hit(i, &hits[0]),
                None => {
                    self.direct = None;
                    self.focus = None;
                    self.layers.selected = None;
                }
            }
            return Ok(());
        }
        let Gesture::Draw(i, a, b) = gesture else {
            return Ok(());
        };
        if self.mode == Mode::Text && !moved {
            let found = self.canvas.hit_test(s, at);
            let text = found.and_then(|(_, h)| {
                h.into_iter()
                    .find(|h| matches!(h.kind, Kind::Box | Kind::Text))
            });
            if let Some(hit) = text {
                self.select_hit(i, &hit);
                self.inline();
                return Ok(());
            }
        }
        let r = egui::Rect::from_two_pos(a, b).translate(-self.canvas.pages[i].min.to_vec2());
        let r = Rect::new(r.min.x, r.min.y, r.max.x, r.max.y);
        self.draw_shape(i, r.scale(1. / zoom, 1. / zoom))
    }

    fn paint_gesture(&self, painter: &Painter) {
        let c = &self.canvas;
        if let Some(Gesture::Draw(_, a, b)) = c.gesture {
            if c.moved {
                let move_by = c.view.min.to_vec2() - c.offset;
                let r = egui::Rect::from_two_pos(a, b).translate(move_by);
                painter.rect_filled(r, 0, Color32::from_black_alpha(28));
                dashed(painter, r, Stroke::new(1.6_f32, Color32::BLACK));
            }
            return;
        }
        let Some(place) = self.direct_on_screen().filter(|_| !self.editing()) else {
            return;
        };
        let line = Stroke::new(1.5_f32, Color32::BLACK);
        painter.circle(place.right_bottom(), 4.5, Color32::WHITE, line);
        let (Some(Gesture::Move { base, now, .. }), true) = (c.gesture, c.moved) else {
            return;
        };
        let (Some(d), Some(s)) = (&self.direct, self.doc()) else {
            return;
        };
        if d.kind == Kind::Fill {
            let [r, g, b] = d.color;
            painter.rect_filled(now, 0, Color32::from_rgba_unmultiplied(r, g, b, 191));
        } else if let Some(Ok(image)) = c.images.get(&d.page).map(|r| &r.image) {
            // A copy of the page under the object follows the pointer.
            let page = c.page_on_screen(s.index);
            let part = |p: Pos2| ((p - page.min) / page.size()).to_pos2();
            let from = egui::Rect::from_min_max(part(base.min), part(base.max));
            let to = egui::Rect::from_min_size(now.min, base.size());
            let clip = painter.clip_rect().intersect(now);
            painter.with_clip_rect(clip).image(
                image.id(),
                to,
                from,
                Color32::from_white_alpha(191),
            );
        }
        painter.rect_stroke(now, 0, line, StrokeKind::Middle);
    }

    fn paint_hover(&self, painter: &Painter, d: &Design) {
        let Some((i, hits)) = &self.canvas.hover else {
            return;
        };
        let place = |h: &Hit| self.canvas.on_screen(*i, &h.bounds);
        for (n, hit) in hits.iter().enumerate().rev() {
            let r = place(hit);
            let (white, black) = if n == 0 {
                (3_f32, 1.6_f32)
            } else {
                (2_f32, 1_f32)
            };
            let light = Color32::from_white_alpha(215);
            painter.rect_stroke(r, 0, Stroke::new(white, light), StrokeKind::Middle);
            let ink = Stroke::new(black, Color32::from_gray(0x18));
            if n == 0 {
                painter.rect_stroke(r, 0, ink, StrokeKind::Middle);
            } else {
                dashed(painter, r, ink);
            }
        }
        let mut names: Vec<(&str, usize)> = Vec::new();
        for hit in hits {
            match names.iter_mut().find(|n| n.0 == hit.label) {
                Some(n) => n.1 += 1,
                None => names.push((&hit.label, 1)),
            }
        }
        let names: Vec<_> = names
            .into_iter()
            .map(|(name, n)| {
                if n == 1 {
                    name.into()
                } else {
                    format!("{name} ×{n}")
                }
            })
            .collect();
        let area = self.canvas.view;
        let mut job = egui::text::LayoutJob::simple_singleline(
            names.join("  ·  "),
            FontId::proportional(13.),
            Color32::WHITE,
        );
        job.wrap = egui::text::TextWrapping::truncate_at_width(area.width() - 54.);
        let text = painter.layout_job(job);
        let size = text.size() + vec2(37., 8.);
        let r = place(&hits[0]);
        let mut at = pos2(r.left(), r.top() - size.y - 4.);
        at.x = at.x.min(area.right() - size.x - 5.).max(area.left() + 5.);
        if at.y < area.top() + 5. {
            let below = r.bottom() + size.y + 8. < area.bottom();
            at.y = if below {
                r.bottom() + 4.
            } else {
                area.top() + 7.
            };
        }
        if r.height() < size.y * 1.6 && r.right() + size.x + 12. < area.right() {
            let y = (r.center().y - size.y / 2.).min(area.bottom() - size.y - 4.);
            at = pos2(r.right() + 7., y.max(area.top() + 4.));
        }
        let badge = egui::Rect::from_min_size(at, size);
        let line = Stroke::new(1_f32, Color32::WHITE);
        painter.rect(badge, 5, Color32::from_gray(0x1a), line, StrokeKind::Middle);
        let icon = pos2(at.x + 14.5, badge.center().y);
        d.icon(painter, hits[0].icon, icon, 15., Color32::WHITE);
        painter.galley(at + vec2(28., 4.), text, Color32::WHITE);
    }
}
