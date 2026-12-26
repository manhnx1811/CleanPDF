use super::{Event, Settings};
use anyhow::Result;
use eframe::egui::{self, Color32, RichText};
use rfd::FileDialog;
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
};

const TEAL: Color32 = Color32::from_rgb(0, 105, 99);
#[derive(Default)]
struct App {
    settings: Settings,
    rx: Option<mpsc::Receiver<Event>>,
    stop: Arc<AtomicBool>,
    total: usize,
    ok: usize,
    errors: Vec<String>,
    pages: i64,
    active: std::collections::BTreeMap<usize, String>,
    status: String,
    last: Option<PathBuf>,
}
impl App {
    fn start(&mut self) {
        let batch = match self.settings.batch() {
            Ok(b) => b,
            Err(e) => {
                self.status = format!("{e:#}");
                return;
            }
        };
        *self = Self {
            settings: std::mem::take(&mut self.settings),
            status: "Đang tìm PDF…".into(),
            ..Default::default()
        };
        let (rx, _worker) = batch.start(self.stop.clone());
        self.rx = Some(rx);
    }
    fn poll(&mut self) {
        while let Some(rx) = &self.rx {
            match rx.try_recv() {
                Ok(Event::Start(n)) => {
                    self.total = n;
                    self.status = "Đang xử lý".into()
                }
                Ok(Event::Progress(id, name, i, n)) => {
                    let half = n / 2;
                    let (phase, page) = if i <= half {
                        ("Quét", i)
                    } else {
                        ("Xuất", i - half)
                    };
                    self.active
                        .insert(id, format!("{phase}  {page}/{half}     {name}"));
                }
                Ok(Event::Done(id, result)) => {
                    self.active.remove(&id);
                    match result {
                        Ok((path, n)) => {
                            self.ok += 1;
                            self.pages += i64::from(n);
                            self.last = path.parent().map(Path::to_owned)
                        }
                        Err(e) => self.errors.push(e),
                    }
                }
                Ok(Event::End) => {
                    self.rx = None;
                    self.active.clear();
                    self.status = if self.stop.load(Ordering::Relaxed) {
                        "Đã dừng"
                    } else {
                        "Hoàn tất"
                    }
                    .into()
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(_) => {
                    self.rx = None;
                    self.status = "Luồng xử lý bị gián đoạn".into()
                }
            }
        }
    }
}

impl Settings {
    fn sources(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            if ui.button("+ Thêm PDF").clicked()
                && let Some(v) = FileDialog::new().add_filter("PDF", &["pdf"]).pick_files()
            {
                self.inputs.extend(v)
            }
            if ui.button("+ Thêm thư mục").clicked()
                && let Some(p) = FileDialog::new().pick_folder()
            {
                self.inputs.push(p)
            }
            if ui.button("Bỏ tất cả").clicked() {
                self.inputs.clear()
            }
            ui.label(format!("{} nguồn", self.inputs.len()));
        });
        if self.inputs.is_empty() {
            ui.label("Kéo PDF hoặc thư mục vào đây. Ứng dụng sẽ quét cả thư mục con.");
        } else {
            let mut remove = None;
            egui::ScrollArea::vertical()
                .id_salt("inputs")
                .max_height(85.)
                .show(ui, |ui| {
                    for (i, p) in self.inputs.iter().enumerate() {
                        ui.horizontal(|ui| {
                            if ui.small_button("×").clicked() {
                                remove = Some(i)
                            }
                            ui.label(p.display().to_string());
                        });
                    }
                });
            if let Some(i) = remove {
                self.inputs.remove(i);
            }
        }
        ui.horizontal(|ui| {
            if ui.button("Chọn nơi xuất").clicked()
                && let Some(p) = FileDialog::new().pick_folder()
            {
                self.output = Some(p)
            }
            if self.output.is_some() && ui.small_button("×").clicked() {
                self.output = None
            }
            ui.label(self.output.as_ref().map_or(
                "Cạnh từng tệp gốc  ·  thêm _clean.pdf".into(),
                |p| p.display().to_string(),
            ));
        });
    }
    fn rules(&mut self, ui: &mut egui::Ui) {
        ui.separator();
        ui.heading("Quy tắc chung");
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut self.options.logos, "Gỡ ảnh lớn lặp lại")
                .on_hover_text("Kiểm tra trước với PDF một trang hoặc bản scan có OCR.");
            ui.checkbox(&mut self.options.edges, "Xóa đầu và chân trang lặp");
            ui.checkbox(&mut self.options.pixels, "Xóa cả pixel trong vùng");
        });
        egui::Grid::new("rules").spacing([16., 9.]).show(ui, |ui| {
            ui.label("Xóa thêm theo lề");
            ui.horizontal(|ui| {
                for (label, margin) in [
                    ("Trên", &mut self.options.top),
                    ("Dưới", &mut self.options.bottom),
                ] {
                    ui.label(label);
                    ui.add(
                        egui::DragValue::new(margin)
                            .range(0.0..=30.)
                            .speed(0.1)
                            .suffix("%"),
                    );
                }
                ui.label("Xoay");
                egui::ComboBox::from_id_salt("rotation")
                    .selected_text(format!("{}°", self.options.rotation))
                    .show_ui(ui, |ui| {
                        for a in [0, 90, 180, 270] {
                            ui.selectable_value(&mut self.options.rotation, a, format!("{a}°"));
                        }
                    });
            });
            ui.end_row();
            for (label, field, hint) in [
                (
                    "Vùng xóa (%)",
                    &mut self.regions,
                    "Trái, trên, phải, dưới  ·  5,80,95,90",
                ),
                ("Xóa dòng khớp", &mut self.options.line, "Ví dụ  Đáp số"),
                (
                    "Trang áp dụng",
                    &mut self.options.pages,
                    "Tất cả  ·  odd / even / 1,3-5,8-",
                ),
            ] {
                ui.label(label);
                ui.add(
                    egui::TextEdit::singleline(field)
                        .desired_width(420.)
                        .hint_text(hint),
                );
                ui.end_row();
            }
            ui.label("Tệp song song");
            ui.add(egui::Slider::new(&mut self.jobs, 1..=16));
            ui.end_row();
        });
    }
}
impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        self.poll();
        let busy = self.rx.is_some();
        if busy {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
            if ctx.input(|i| i.viewport().close_requested()) {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.stop.store(true, Ordering::Relaxed);
                self.status = "Đang dừng an toàn…".into()
            }
        } else {
            ctx.input(|i| {
                for file in &i.raw.dropped_files {
                    if let Some(p) = &file.path {
                        self.settings.inputs.push(p.clone())
                    }
                }
            });
        }
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.spacing_mut().item_spacing = egui::vec2(10., 9.);
            ui.spacing_mut().interact_size.y = 27.;
            ui.horizontal(|ui| {
                ui.label(RichText::new("CleanPDF").strong().color(TEAL).size(26.));
                ui.label(RichText::new("Xử lý hàng loạt").size(19.));
            });
            ui.separator();
            egui::ScrollArea::vertical().show(ui, |ui| {
                ui.add_enabled_ui(!busy, |ui| {
                    self.settings.sources(ui);
                    self.settings.rules(ui);
                });
                ui.separator();
                ui.horizontal_wrapped(|ui| {
                    if busy {
                        if ui.button("Dừng xử lý").clicked() {
                            self.stop.store(true, Ordering::Relaxed);
                            self.status = "Đang dừng…".into()
                        }
                    } else if ui
                        .add(
                            egui::Button::new(
                                RichText::new("   Xuất PDF   ")
                                    .color(Color32::WHITE)
                                    .strong(),
                            )
                            .fill(TEAL)
                            .min_size(egui::vec2(125., 36.)),
                        )
                        .clicked()
                    {
                        self.start()
                    }
                    ui.strong(&self.status);
                    if let Some(p) = &self.last
                        && ui.button("Mở thư mục kết quả").clicked()
                    {
                        let _ = std::process::Command::new("explorer.exe").arg(p).spawn();
                    }
                });
                if self.total > 0 {
                    ui.add(
                        egui::ProgressBar::new(
                            (self.ok + self.errors.len()) as f32 / self.total as f32,
                        )
                        .fill(TEAL)
                        .show_percentage(),
                    );
                    ui.label(format!(
                        "Đã xuất {} PDF  ·  {} trang  ·  {} lỗi  ·  {} mục",
                        self.ok,
                        self.pages,
                        self.errors.len(),
                        self.total
                    ));
                }
                for msg in self.active.values() {
                    ui.label(msg);
                }
                for err in &self.errors {
                    ui.colored_label(Color32::DARK_RED, err);
                }
            });
        });
    }
}
pub fn open() -> Result<()> {
    let native = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([790., 710.])
            .with_min_inner_size([640., 520.]),
        ..Default::default()
    };
    eframe::run_native(
        "CleanPDF · Rust",
        native,
        Box::new(|cc| {
            let mut fonts = egui::FontDefinitions::default();
            if let Ok(font) = std::fs::read("C:/Windows/Fonts/segoeui.ttf") {
                fonts
                    .font_data
                    .insert("Segoe".into(), egui::FontData::from_owned(font).into());
                fonts
                    .families
                    .get_mut(&egui::FontFamily::Proportional)
                    .unwrap()
                    .insert(0, "Segoe".into());
            }
            cc.egui_ctx.set_fonts(fonts);
            cc.egui_ctx.set_visuals(egui::Visuals::light());
            cc.egui_ctx.style_mut(|s| {
                for f in s.text_styles.values_mut() {
                    f.size += 2.
                }
            });
            Ok(Box::new(App::default()))
        }),
    )
    .map_err(|e| anyhow::anyhow!("{e}"))
}
