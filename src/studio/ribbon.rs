//! The tool row under the tabs. One function per tab.
use super::{
    App, FileScope, Mode, PageScope,
    chrome::{Menu, MenuItems},
    design::{Design, Number},
    files,
    prefs::Tab,
};
use crate::edit::{cleanup::EdgeMode, objects::Kind, repeats::Match, session::Session};
use eframe::egui::{self, Align, Id, Layout, Ui, Vec2, vec2};

/// The layer picker. Text appears twice because it can be edited by line or by paragraph.
const KINDS: [&str; 6] = [
    "Text lines",
    "Text blocks",
    "Images",
    "Backgrounds",
    "Text boxes",
    "Markup",
];

fn gap(ui: &mut Ui, d: &Design) {
    ui.add_space(5.);
    d.line(ui);
    ui.add_space(5.);
}

impl App {
    pub fn ribbon(&mut self, ui: &mut Ui, d: &Design) {
        if self.tab == Tab::Watermark {
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            let height = d.theme.size + 28.;
            self.strip(ui, d, height, "Automatic", Self::automatic_tools);
            let x = ui.max_rect().x_range();
            let line = egui::Stroke::new(1_f32, d.theme.edge);
            ui.painter().hline(x, ui.cursor().top() - 0.5, line);
            self.strip(ui, d, height, "Manual", Self::manual_tools);
            return;
        }
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 4.;
            ui.add_space(11.);
            let ready = self.current.is_some();
            if self.tab == Tab::Files {
                self.file_tools(ui, d, ready);
                return;
            }
            ui.add_enabled_ui(ready, |ui| match self.tab {
                Tab::Edit => self.edit_tools(ui, d),
                Tab::Repeats => self.repeat_tools(ui, d),
                Tab::Layers => self.layer_tools(ui, d),
                Tab::Pages => self.page_tools(ui, d),
                Tab::Review => self.review_tools(ui, d),
                Tab::Watermark | Tab::Files => (),
            });
        });
    }

    fn mode_tool(&mut self, ui: &mut Ui, d: &Design, icon: &'static str, hint: &str, mode: Mode) {
        if d.tool(ui, icon, hint, self.mode == mode).clicked() {
            self.set_mode(mode);
        }
    }

    fn strip(
        &mut self,
        ui: &mut Ui,
        d: &Design,
        height: f32,
        title: &'static str,
        tools: fn(&mut Self, &mut Ui, &Design),
    ) {
        let layout = Layout::left_to_right(Align::Center);
        ui.allocate_ui_with_layout(vec2(ui.available_width(), height), layout, |ui| {
            ui.set_min_height(height);
            ui.spacing_mut().item_spacing.x = 3.;
            ui.add_space(11.);
            let automatic = title == "Automatic";
            let on = if automatic {
                self.options.automatic
            } else {
                self.options.manual
            };
            let hint = format!(
                "Include {} cleanup in preview and export",
                title.to_lowercase()
            );
            if d.checkbox(ui, on, title, true, 106.)
                .on_hover_text(hint)
                .clicked()
            {
                self.set_option(|o| {
                    *(if automatic {
                        &mut o.automatic
                    } else {
                        &mut o.manual
                    }) = !on;
                });
            }
            d.line(ui);
            ui.add_space(4.);
            ui.add_enabled_ui(self.current.is_some(), |ui| tools(self, ui, d));
        });
    }

    fn automatic_tools(&mut self, ui: &mut Ui, d: &Design) {
        let o = self.options.clone();
        ui.add_enabled_ui(o.automatic, |ui| {
            let hint = "Automatically remove recurring image watermarks";
            if d.tool(ui, "droplet", hint, o.watermark).clicked() {
                self.set_option(|n| n.watermark = !o.watermark);
            }
            let auto = o.mode == EdgeMode::Auto;
            let hint = "Automatically remove repeated headers and footers";
            if d.tool(ui, "scan", hint, auto).clicked() {
                self.set_option(|n| n.mode = if auto { EdgeMode::Off } else { EdgeMode::Auto });
            }
        });
        if let Some(s) = self.doc_mut() {
            let count = s.watermarks().map_or(0, |w| w.len());
            ui.label(if o.automatic {
                format!("{count} detected")
            } else {
                "Off".into()
            });
        }
        gap(ui, d);
        ui.add_enabled_ui(o.manual, |ui| {
            let hint = "Manual top and bottom margins, in addition to automatic detection";
            let r = d.checkbox(ui, o.custom_margins, "Custom margins", false, 0.);
            if r.on_hover_text(hint).clicked() {
                self.set_option(|n| n.custom_margins = !o.custom_margins);
            }
            for (icon, hint, value) in [
                ("arrow-up-to-line", "Header height", o.header),
                ("arrow-down-to-line", "Footer height", o.footer),
            ] {
                if d.tool(ui, icon, "Enable custom margins", false).clicked() {
                    self.set_option(|n| n.custom_margins = true);
                }
                let spec = Number {
                    min: 0.,
                    max: 30.,
                    decimals: 1,
                    suffix: " %",
                    width: 65.,
                };
                if let Some(v) = d.number(ui, Id::new(hint), hint, value, spec)
                    && (v - value).abs() > 0.001
                {
                    self.set_option(|n| {
                        *(if icon == "arrow-up-to-line" {
                            &mut n.header
                        } else {
                            &mut n.footer
                        }) = v;
                        n.custom_margins = true;
                    });
                }
            }
        });
        gap(ui, d);
        if d.tool(ui, "paint-bucket", "Fill with white", !o.paper_fill)
            .clicked()
        {
            self.set_option(|n| n.paper_fill = false);
        }
        if d.tool(ui, "palette", "Sample paper color", o.paper_fill)
            .clicked()
        {
            self.set_option(|n| n.paper_fill = true);
        }
    }

    fn manual_tools(&mut self, ui: &mut Ui, d: &Design) {
        self.mode_tool(ui, d, "hand", "Pan", Mode::Hand);
        let o = self.options.clone();
        let chosen = self
            .doc()
            .is_some_and(|s| s.state.logos.contains_key(&s.page()));
        ui.add_enabled_ui(o.manual, |ui| {
            let hint = "Choose watermark images · Keep text";
            if d.tool(ui, "images", hint, chosen).clicked() {
                self.attempt(Self::choose_logos);
            }
            self.mode_tool(
                ui,
                d,
                "square-dashed",
                "Draw redaction rectangle",
                Mode::Region,
            );
            if d.tool(ui, "image-off", "Erase image pixels", o.erase_pixels)
                .clicked()
            {
                self.set_option(|n| n.erase_pixels = !o.erase_pixels);
            }
        });
        gap(ui, d);
        let now = self.scope.name();
        if let Some(i) = d.combo(ui, "scope", "Pages", now, &PageScope::NAMES, 137.) {
            self.scope = PageScope::ALL[i];
        }
        if self.scope == PageScope::Range {
            let id = Id::new("ranges");
            d.input(ui, id, &mut self.ranges, "1-4, 7", 90., Align::Min);
        }
        let now = self.file_scope.name();
        if let Some(i) = d.combo(ui, "files", "Files", now, &FileScope::NAMES, 140.) {
            self.file_scope = FileScope::ALL[i];
            if self.file_scope == FileScope::Selected {
                self.pick_files();
            }
        }
        if self.file_scope == FileScope::Selected
            && d.tool(ui, "list-checks", "Choose files", false).clicked()
        {
            self.pick_files();
        }
        let Some(s) = self
            .doc()
            .filter(|s| o.manual && !s.state.regions.is_empty())
        else {
            return;
        };
        let areas: Vec<_> = (s.state.regions.iter().enumerate())
            .map(|(i, region)| {
                let pages = region.pages.len();
                let unit = if pages == 1 { "page" } else { "pages" };
                format!("Area {} · {pages} {unit}", i + 1)
            })
            .collect();
        let selected = self
            .region
            .filter(|i| *i < areas.len())
            .unwrap_or(areas.len() - 1);
        self.region = Some(selected);
        gap(ui, d);
        if let Some(i) = d.combo(ui, "areas", "Drawn areas", &areas[selected], &areas, 150.) {
            self.select_area(i);
        }
        if d.tool(ui, "trash-2", "Remove selected area", false)
            .clicked()
        {
            self.delete_regions(false);
        }
        if d.tool(ui, "copy-x", "Clear areas in current file", false)
            .clicked()
        {
            self.delete_regions(true);
        }
    }

    fn file_tools(&mut self, ui: &mut Ui, d: &Design, ready: bool) {
        if d.tool(ui, "folder-open", "Open PDFs", false).clicked() {
            self.open_files();
        }
        if d.tool(ui, "folder-plus", "Add folder recursively", false)
            .clicked()
        {
            self.open_folder();
        }
        let r = d.tool(ui, "folder-clock", "Recent files", false);
        if r.clicked() {
            let at = r.rect.left_bottom() + vec2(0., 4.);
            self.menu = Some(Menu {
                at,
                items: MenuItems::Recent,
                fresh: true,
            });
        }
        if d.push(ui, "Batch").clicked() {
            self.attempt(|_| files::open_batch());
        }
        type Tool = (&'static str, &'static str, fn(&mut App));
        let groups: [&[Tool]; 3] = [
            &[
                ("file-x-2", "Close tab", App::close_current),
                ("files", "Close all", App::close_all),
            ],
            &[
                ("save", "Save as", App::save_as),
                ("save-all", "Export all to folder", |a| a.export_all(false)),
                ("file-output", "Export beside originals", |a| {
                    a.export_all(true)
                }),
                ("folder-up", "Show last export", App::show_output),
            ],
            &[
                ("combine", "Merge open documents", App::merge),
                ("printer", "Print", App::print),
            ],
        ];
        ui.add_enabled_ui(ready, |ui| {
            for group in groups {
                gap(ui, d);
                for (icon, hint, run) in group {
                    if d.tool(ui, icon, hint, false).clicked() {
                        run(self);
                    }
                }
            }
        });
    }

    fn edit_tools(&mut self, ui: &mut Ui, d: &Design) {
        let blocks = self.doc().is_some_and(|s| s.text_blocks);
        let now = KINDS[usize::from(blocks)];
        if let Some(i) = d.combo(ui, "text-mode", "Text unit", now, &KINDS[..2], 126.) {
            self.set_text_blocks(i == 1);
        }
        self.mode_tool(ui, d, "hand", "Pan", Mode::Hand);
        self.mode_tool(ui, d, "type", "Add or edit text box", Mode::Text);
        self.mode_tool(
            ui,
            d,
            "image-plus",
            "Insert image in rectangle",
            Mode::Image,
        );
        gap(ui, d);
        for (icon, hint, kind) in [
            ("text-cursor-input", "Edit existing text", Kind::Text),
            ("images", "Edit images", Kind::Image),
            ("paint-bucket", "Edit backgrounds", Kind::Fill),
            ("square-pen", "Manage added text", Kind::Box),
        ] {
            if d.tool(ui, icon, hint, false).clicked() {
                self.choose_kind(kind);
            }
        }
    }

    fn repeat_tools(&mut self, ui: &mut Ui, d: &Design) {
        let mut query = self.repeats.query.clone();
        let id = Id::new("repeat-query");
        let hint = "Find repeated lines";
        let (_, entered) = d.input(ui, id, &mut query, hint, 174., Align::Min);
        if query != self.repeats.query {
            self.repeats.query = query;
            if !self.repeats.groups.is_empty() {
                self.repeats.clear();
                self.focus = None;
            }
        }
        let names = Match::ALL.map(Match::name);
        let picked = d.combo(ui, "match", "Match", self.repeats.mode.name(), &names, 132.);
        if let Some(i) = picked {
            self.repeats.mode = Match::ALL[i];
        }
        let scan = d
            .tool(ui, "scan-search", "Scan for repeated content", false)
            .clicked();
        if entered || scan || picked.is_some() {
            self.attempt(Self::scan);
        }
        let on = self.repeats.with_background;
        if d.tool(ui, "paint-bucket", "Remove matching background", on)
            .clicked()
        {
            self.repeats.with_background = !on;
        }
        if self.repeats.current().is_empty() {
            return;
        }
        gap(ui, d);
        let labels: Vec<_> = self
            .repeats
            .groups
            .iter()
            .map(|g| {
                let start: String = g[0].label.chars().take(38).collect();
                format!("{} ×  {start}", g.len())
            })
            .collect();
        let now = &labels[self.repeats.group];
        if let Some(i) = d.combo(ui, "groups", "Groups", now, &labels, 185.) {
            (self.repeats.group, self.repeats.hit) = (i, 0);
            self.visit(0);
        }
        if d.tool(ui, "chevron-left", "Previous match", false)
            .clicked()
        {
            self.visit(-1);
        }
        ui.label(format!(
            "{} / {}",
            self.repeats.hit + 1,
            self.repeats.current().len()
        ));
        if d.tool(ui, "chevron-right", "Next match", false).clicked() {
            self.visit(1);
        }
        if d.tool(ui, "eraser", "Remove this occurrence", false)
            .clicked()
        {
            self.attempt(|a| a.remove_matches(true));
        }
        if d.tool(ui, "copy-x", "Remove all occurrences in group", false)
            .clicked()
        {
            self.attempt(|a| a.remove_matches(false));
        }
    }

    fn layer_tools(&mut self, ui: &mut Ui, d: &Design) {
        self.mode_tool(ui, d, "mouse-pointer-2", "Select on page", Mode::Select);
        self.mode_tool(ui, d, "hand", "Pan", Mode::Hand);
        let kind = self.layers.kind;
        let now = match kind {
            Kind::Text => usize::from(self.doc().is_some_and(|s| s.text_blocks)),
            Kind::Image => 2,
            Kind::Fill => 3,
            Kind::Box => 4,
            Kind::Markup => 5,
        };
        match d.combo(ui, "kind", "Layer", KINDS[now], &KINDS, 138.) {
            Some(i @ (0 | 1)) => self.set_text_blocks(i == 1),
            Some(2) => self.choose_kind(Kind::Image),
            Some(3) => self.choose_kind(Kind::Fill),
            Some(4) => self.choose_kind(Kind::Box),
            Some(_) => self.choose_kind(Kind::Markup),
            None => (),
        }
        let names: Vec<String> = (self.layers.rows.iter().enumerate())
            .map(|(i, r)| {
                format!(
                    "{}. {}",
                    i + 1,
                    r.title.chars().take(60).collect::<String>()
                )
            })
            .collect();
        let now = match self.layers.selected {
            Some(i) => names.get(i).cloned().unwrap_or_default(),
            None => format!("{} objects", names.len()),
        };
        if let Some(i) = d.combo(ui, "layer", "Objects on this page", &now, &names, 315.) {
            self.pick_layer(i, true);
        }
        gap(ui, d);
        if d.tool(ui, "square-pen", "Edit selected object", false)
            .clicked()
        {
            self.edit_layer(false);
        }
        if d.tool(ui, "copy-check", "Select similar across pages", false)
            .clicked()
        {
            self.open_similar();
        }
        if d.tool(ui, "trash-2", "Delete selected object", false)
            .clicked()
        {
            self.edit_layer(true);
        }
        let hidden = self
            .doc()
            .is_some_and(|s| s.state.hidden.contains(&(s.page(), kind)));
        let (icon, hint) = if hidden {
            ("eye-off", "Show layer")
        } else {
            ("eye", "Hide layer on this page")
        };
        if d.tool(ui, icon, hint, hidden).clicked() {
            self.attempt(Self::toggle_layer);
        }
        if d.tool(ui, "type", "Add text", false).clicked() {
            self.switch_tab(Tab::Edit);
        }
    }

    fn page_tools(&mut self, ui: &mut Ui, d: &Design) {
        if d.tool(ui, "panel-left", "Page thumbnails", self.thumbs.is_some())
            .clicked()
        {
            self.toggle_thumbnails();
        }
        gap(ui, d);
        if d.tool(ui, "rotate-ccw", "Rotate left", false).clicked() {
            self.rotate(-90);
        }
        if d.tool(ui, "rotate-cw", "Rotate right", false).clicked() {
            self.rotate(90);
        }
        let index = self.doc().map_or(0, |s| s.index);
        if d.tool(ui, "arrow-left", "Move page earlier", false)
            .clicked()
            && index > 0
        {
            self.attempt(|a| a.move_page(index - 1));
        }
        if d.tool(ui, "arrow-right", "Move page later", false)
            .clicked()
        {
            self.attempt(|a| a.move_page(index + 1));
        }
        if d.tool(ui, "trash-2", "Delete current page", false)
            .clicked()
        {
            self.attempt(Self::delete_page);
        }
        gap(ui, d);
        if d.tool(ui, "split", "Extract pages", false).clicked() {
            self.open_extract();
        }
        if d.tool(ui, "combine", "Merge open documents", false)
            .clicked()
        {
            self.merge();
        }
    }

    fn review_tools(&mut self, ui: &mut Ui, d: &Design) {
        self.mode_tool(ui, d, "hand", "Pan", Mode::Hand);
        self.mode_tool(ui, d, "highlighter", "Highlight rectangle", Mode::Highlight);
        self.mode_tool(ui, d, "message-square-plus", "Add a note", Mode::Note);
        self.mode_tool(ui, d, "square", "Outline rectangle", Mode::Frame);
        gap(ui, d);
        if d.tool(ui, "list", "Manage annotations added here", false)
            .clicked()
        {
            self.choose_kind(Kind::Markup);
        }
        if d.tool(ui, "search", "Find text", false).clicked() {
            self.toggle_find();
        }
    }

    pub fn set_text_blocks(&mut self, on: bool) {
        if let Some(s) = self.doc_mut() {
            s.text_blocks = on;
        }
        self.layers.kind = Kind::Text;
        self.canvas.forget_layers();
        self.switch_tab(self.tab);
    }
    pub fn choose_kind(&mut self, kind: Kind) {
        self.layers.kind = kind;
        self.switch_tab(Tab::Layers);
    }
    fn select_area(&mut self, i: usize) {
        self.region = Some(i);
        let Some(s) = self.doc() else { return };
        let applies = |p: &&usize| s.state.regions[i].pages.contains(p);
        let Some(p) = s.state.order.iter().find(applies).copied() else {
            return;
        };
        let bounds = s.active_regions(p).into_iter().find(|r| r.0 == i);
        if let Some((_, bounds)) = bounds {
            self.show_object(p, bounds);
        }
    }
    /// Documents the page and file scope pickers refer to.
    pub fn targets(&self) -> Vec<usize> {
        let picked =
            |i: &usize| Some(*i) == self.current || self.picked.contains(&self.docs[*i].path);
        match self.file_scope {
            FileScope::This => self.current.into_iter().collect(),
            FileScope::All => (0..self.docs.len()).collect(),
            FileScope::Selected => (0..self.docs.len()).filter(picked).collect(),
        }
    }
    /// Source pages chosen by the page scope picker. `index` is the current position.
    pub fn scoped_pages(&self, s: &Session, index: usize) -> anyhow::Result<Vec<usize>> {
        let order = &s.state.order;
        Ok(match self.scope {
            PageScope::Current => order.get(index).copied().into_iter().collect(),
            PageScope::All => order.clone(),
            PageScope::Odd => order.iter().step_by(2).copied().collect(),
            PageScope::Even => order.iter().skip(1).step_by(2).copied().collect(),
            PageScope::Range => {
                let pages = crate::edit::cleanup::parse_ranges(&self.ranges, order.len())?;
                anyhow::ensure!(!pages.is_empty(), "Enter a valid page range.");
                pages.into_iter().map(|i| order[i]).collect()
            }
        })
    }
}
