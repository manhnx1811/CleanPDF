//! SVG icons compiled into the program and drawn at the exact pixel size needed.
use anyhow::{Context, Result};
use eframe::egui::{ColorImage, Context as Ui, TextureHandle, TextureOptions};
use resvg::{tiny_skia, usvg};
use std::collections::HashMap;

macro_rules! icons {
    ($($name:literal)*) => {
        &[$(($name, include_str!(concat!("../../assets/icons/", $name, ".svg")))),*]
    };
}
const ICONS: &[(&str, &str)] = icons![
    "align-center"
    "align-justify"
    "align-left"
    "align-right"
    "align-vertical-justify-center"
    "align-vertical-justify-end"
    "align-vertical-justify-start"
    "arrow-down"
    "arrow-down-to-line"
    "arrow-left"
    "arrow-right"
    "arrow-up"
    "arrow-up-to-line"
    "baseline"
    "bold"
    "case-lower"
    "case-upper"
    "check"
    "chevron-down"
    "chevron-left"
    "chevron-right"
    "chevron-up"
    "combine"
    "copy-check"
    "copy-x"
    "droplet"
    "eraser"
    "expand"
    "eye"
    "eye-off"
    "file-output"
    "file-plus-2"
    "file-text"
    "file-x-2"
    "files"
    "folder-clock"
    "folder-open"
    "folder-plus"
    "folder-up"
    "font-eraser"
    "font-marker"
    "font-redo"
    "font-reset"
    "font-undo"
    "hand"
    "highlighter"
    "image"
    "image-off"
    "image-plus"
    "images"
    "italic"
    "layers"
    "line-spacing"
    "list"
    "list-checks"
    "logo"
    "maximize"
    "message-square-plus"
    "minus"
    "mouse-pointer-2"
    "paint-bucket"
    "palette"
    "panel-left"
    "plus"
    "printer"
    "redo-2"
    "remove-stack"
    "rotate-ccw"
    "rotate-cw"
    "save"
    "save-all"
    "scan"
    "scan-search"
    "search"
    "settings-2"
    "split"
    "square"
    "square-dashed"
    "square-pen"
    "strikethrough"
    "subscript"
    "superscript"
    "text-cursor-input"
    "tick"
    "trash-2"
    "type"
    "underline"
    "undo-2"
    "x"
];

fn draw(name: &str, pixels: u32) -> Result<ColorImage> {
    let (_, svg) = ICONS.iter().find(|i| i.0 == name).context("Unknown icon")?;
    // Drawn white, then tinted by the painter. The logo keeps its own colours.
    let svg = svg
        .replace("currentColor", "white")
        .replace("stroke-width=\"2\"", "stroke-width=\"1.7\"");
    let tree = usvg::Tree::from_str(&svg, &usvg::Options::default())?;
    let mut target = tiny_skia::Pixmap::new(pixels, pixels).context("Icon size")?;
    let scale = pixels as f32 / tree.size().width();
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut target.as_mut(),
    );
    let side = pixels as usize;
    Ok(ColorImage::from_rgba_premultiplied(
        [side, side],
        target.data(),
    ))
}

#[derive(Default)]
pub struct Icons(HashMap<(&'static str, u32), TextureHandle>);

impl Icons {
    pub fn get(&mut self, ctx: &Ui, name: &'static str, size: f32) -> TextureHandle {
        let pixels = (size * ctx.pixels_per_point()).round().max(1.) as u32;
        self.0
            .entry((name, pixels))
            .or_insert_with(|| {
                let image = draw(name, pixels).unwrap_or_else(|_| {
                    ColorImage::new([1, 1], eframe::egui::Color32::TRANSPARENT)
                });
                ctx.load_texture(name, image, TextureOptions::LINEAR)
            })
            .clone()
    }
}

/// Logo for the window and the task bar.
pub fn window_icon() -> Option<eframe::egui::IconData> {
    let image = draw("logo", 64).ok()?;
    let rgba = image
        .pixels
        .iter()
        .flat_map(|p| p.to_srgba_unmultiplied())
        .collect();
    Some(eframe::egui::IconData {
        rgba,
        width: 64,
        height: 64,
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn every_icon_draws() {
        for (name, _) in super::ICONS {
            let image = super::draw(name, 20).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert!(image.pixels.iter().any(|p| p.a() > 0), "{name}");
        }
    }
}
