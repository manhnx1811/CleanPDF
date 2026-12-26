//! Page reading and editing on top of MuPDF.
//!
//! Every rectangle here is in *unrotated* page coordinates. [`upright`] hides the page
//! rotation while MuPDF works, so callers never have to think about `/Rotate`.
use super::{
    content,
    geom::{self, Rect},
};
use anyhow::{Context, Result, bail, ensure};
use mupdf::{
    Colorspace, Image, Matrix, Pixmap, Point, TextPageFlags,
    drawing::DrawingItem,
    pdf::{
        InsertImageOptions, InsertPdfOptions, PageImageSource, PdfDocument, PdfObject, PdfPage,
        PdfRedactImageMethod, PdfRedactLineArtMethod, PdfRedactOptions, PdfRedactTextMethod,
    },
    shape::{FinishOptions, PdfColor, Shape},
};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::Path,
};

pub type Rgb = [u8; 3];

pub fn hex(c: Rgb) -> String {
    format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
}
pub fn parse_hex(text: &str) -> Option<Rgb> {
    let value = u32::from_str_radix(text.strip_prefix('#')?, 16).ok()?;
    let [_, r, g, b] = value.to_be_bytes();
    Some([r, g, b])
}
pub fn unit(c: Rgb) -> [f32; 3] {
    c.map(|v| f32::from(v) / 255.)
}

/// Opens an unlocked PDF that has at least one page.
pub fn open(path: &Path) -> Result<PdfDocument> {
    let name = path.to_str().context("Unsupported file name")?;
    let doc = PdfDocument::open(name)?;
    ensure!(
        !doc.needs_password()? && doc.page_count()? > 0,
        "Choose an unlocked PDF with at least one page."
    );
    Ok(doc)
}

pub fn load(doc: &PdfDocument, page: usize) -> Result<PdfPage> {
    Ok(doc.load_pdf_page(i32::try_from(page)?)?)
}

pub fn page_count(doc: &PdfDocument) -> Result<usize> {
    Ok(usize::try_from(doc.page_count()?)?)
}

pub fn rotation(page: &PdfPage) -> Result<i32> {
    Ok(page.rotation()?.rem_euclid(360))
}

/// Displayed size, after rotation.
pub fn size(page: &PdfPage) -> Result<(f32, f32)> {
    let r = Rect::from(page.bounds()?);
    Ok((r.width(), r.height()))
}

fn upright_size(page: &PdfPage) -> Result<(f32, f32)> {
    let (w, h) = size(page)?;
    Ok(if rotation(page)? % 180 == 0 {
        (w, h)
    } else {
        (h, w)
    })
}

/// Unrotated page to displayed page.
pub fn to_view(page: &PdfPage) -> Result<Matrix> {
    let (w, h) = upright_size(page)?;
    Ok(geom::rotation_matrix(rotation(page)?, w, h))
}
/// Displayed page to unrotated page.
pub fn from_view(page: &PdfPage) -> Result<Matrix> {
    let (w, h) = upright_size(page)?;
    Ok(geom::derotation_matrix(rotation(page)?, w, h))
}

/// Runs `work` with the page rotation removed, then restores it even after an error.
fn upright<T>(page: &mut PdfPage, work: impl FnOnce(&mut PdfPage) -> Result<T>) -> Result<T> {
    let turned = rotation(page)?;
    if turned == 0 {
        return work(page);
    }
    page.set_rotation(0)?;
    let result = work(page);
    page.set_rotation(turned)?;
    result
}

#[derive(Clone, Debug, PartialEq)]
pub struct Span {
    pub font: String,
    pub size: f32,
    pub bold: bool,
    pub italic: bool,
    pub color: Rgb,
    pub text: String,
}
#[derive(Clone, Debug)]
pub struct Line {
    pub bounds: Rect,
    pub block: usize,
    pub spans: Vec<Span>,
    pub glyphs: Vec<(char, Rect)>,
}

/// "ABCDEF+Arial" to "Arial".
fn without_subset_tag(name: &str) -> &str {
    match name.split_once('+') {
        Some((tag, rest)) if tag.len() == 6 => rest,
        _ => name,
    }
}

pub fn lines(page: &mut PdfPage) -> Result<Vec<Line>> {
    upright(page, |page| {
        let text = page.to_text_page(TextPageFlags::empty())?;
        let mut result = Vec::new();
        for (block, item) in text.blocks().enumerate() {
            for source in item.lines() {
                let mut spans: Vec<Span> = Vec::new();
                let mut glyphs = Vec::new();
                for ch in source.chars() {
                    let Some(c) = ch.char() else { continue };
                    let bounds = Rect::from(mupdf::Rect::from(ch.quad()));
                    glyphs.push((c, bounds));
                    let [_, r, g, b] = ch.argb().to_be_bytes();
                    let font = ch.font();
                    let name = font.as_ref().map_or("", |f| without_subset_tag(f.name()));
                    let bold = font.as_ref().is_some_and(|f| f.is_bold());
                    let italic = font.as_ref().is_some_and(|f| f.is_italic());
                    match spans.last_mut() {
                        Some(s)
                            if s.size == ch.size()
                                && s.color == [r, g, b]
                                && s.bold == bold
                                && s.italic == italic
                                && s.font == name =>
                        {
                            s.text.push(c)
                        }
                        _ => spans.push(Span {
                            font: name.to_owned(),
                            size: ch.size(),
                            bold,
                            italic,
                            color: [r, g, b],
                            text: c.into(),
                        }),
                    }
                }
                if let Some(bounds) = Rect::around(glyphs.iter().map(|g| g.1)) {
                    result.push(Line {
                        bounds,
                        block,
                        spans,
                        glyphs,
                    });
                }
            }
        }
        Ok(result)
    })
}

/// Text blocks with their line breaks, used to spot repeated headers and footers.
pub fn blocks(page: &mut PdfPage) -> Result<Vec<(Rect, String)>> {
    upright(page, |page| {
        let text = page.to_text_page(
            TextPageFlags::PRESERVE_LIGATURES
                | TextPageFlags::PRESERVE_WHITESPACE
                | TextPageFlags::CLIP
                | TextPageFlags::USE_CID_FOR_UNKNOWN_UNICODE,
        )?;
        let mut result = Vec::new();
        for block in text.blocks() {
            let (mut value, mut bounds) = (String::new(), None::<Rect>);
            for line in block.lines() {
                for ch in line.chars() {
                    value.extend(ch.char());
                    let r = Rect::from(mupdf::Rect::from(ch.quad()));
                    bounds = Some(bounds.map_or(r, |b| b.union(&r)));
                }
                value.push('\n');
            }
            if let Some(bounds) = bounds {
                result.push((bounds, value));
            }
        }
        Ok(result)
    })
}

pub fn has_text(page: &PdfPage) -> Result<bool> {
    let text = page.to_text_page(TextPageFlags::empty())?;
    Ok(text.blocks().any(|block| {
        block.lines().any(|line| {
            line.chars()
                .any(|c| c.char().is_some_and(|c| !c.is_whitespace()))
        })
    }))
}

pub fn search(page: &mut PdfPage, needle: &str) -> Result<Vec<Rect>> {
    upright(page, |page| {
        let text = page.to_text_page(
            TextPageFlags::PRESERVE_WHITESPACE | TextPageFlags::CLIP | TextPageFlags::DEHYPHENATE,
        )?;
        Ok(text
            .search(needle)?
            .into_iter()
            .map(|q| Rect::from(mupdf::Rect::from(q)))
            .collect())
    })
}

/// One image drawn on a page. `xref` is known for image XObjects only.
#[derive(Debug)]
pub struct Placed {
    pub bounds: Rect,
    pub width: u32,
    pub height: u32,
    pub image: Image,
    pub xref: Option<i32>,
}

pub fn images(page: &mut PdfPage) -> Result<Vec<Placed>> {
    upright(page, |page| {
        let text = page.to_text_page(TextPageFlags::PRESERVE_IMAGES)?;
        Ok(text
            .blocks()
            .filter_map(|block| {
                let image = block.image()?;
                Some(Placed {
                    bounds: block.bounds().into(),
                    width: image.width(),
                    height: image.height(),
                    image,
                    xref: None,
                })
            })
            .collect())
    })
}

#[derive(Debug)]
struct Resource {
    /// Resource name when the page references the image directly, outside any form.
    name: Option<String>,
    xref: i32,
    size: (u32, u32),
    object: PdfObject,
}

fn image_resources(page: &PdfPage) -> Result<Vec<Resource>> {
    fn walk(
        resources: &PdfObject,
        direct: bool,
        seen: &mut BTreeSet<i32>,
        out: &mut Vec<Resource>,
    ) -> Result<()> {
        let Some(objects) = resources.get_dict("XObject")? else {
            return Ok(());
        };
        if !objects.is_dict()? {
            return Ok(());
        }
        for i in 0..objects.dict_len()? as i32 {
            let (Some(key), Some(value)) = (objects.get_dict_key(i)?, objects.get_dict_val(i)?)
            else {
                continue;
            };
            if !value.is_indirect()? {
                continue;
            }
            let xref = value.as_indirect()?;
            let Some(subtype) = value.get_dict("Subtype")? else {
                continue;
            };
            match subtype.as_name()?.as_slice() {
                b"Image" => {
                    let side = |key: &str| -> Result<u32> {
                        Ok(value
                            .get_dict(key)?
                            .map_or(Ok(0), |v| v.as_int())?
                            .try_into()?)
                    };
                    let name = String::from_utf8(key.as_name()?).ok().filter(|_| direct);
                    let size = (side("Width")?, side("Height")?);
                    out.push(Resource {
                        name,
                        xref,
                        size,
                        object: value,
                    });
                }
                b"Form" if seen.insert(xref) => {
                    if let Some(inner) = value.get_dict("Resources")? {
                        walk(&inner, false, seen, out)?;
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    if let Some(resources) = page.object().get_dict_inheritable("Resources")? {
        walk(&resources, true, &mut BTreeSet::new(), &mut out)?;
    }
    Ok(out)
}

/// Images the page references directly: resource name to xref.
pub fn direct_images(page: &PdfPage) -> Result<HashMap<String, i32>> {
    Ok(image_resources(page)?
        .into_iter()
        .filter_map(|r| Some((r.name?, r.xref)))
        .collect())
}

pub type Digest = [u8; 16];
pub fn digest(image: &Image) -> Result<Digest> {
    Ok(*image.to_pixmap()?.digest()?.as_bytes())
}

/// Decodes an image XObject through a scratch document, leaving its own unmodified.
fn decode(object: &PdfObject) -> Result<Image> {
    let mut scratch = PdfDocument::new();
    let copy = scratch.graft_object(object)?;
    let mut page = scratch.new_page(mupdf::Size::new(100., 100.))?;
    page.insert_image(
        &mut scratch,
        mupdf::Rect::new(0., 0., 100., 100.),
        PageImageSource::ExistingXref(copy.as_indirect()?),
        InsertImageOptions::default(),
    )?;
    let text = page.to_text_page(TextPageFlags::PRESERVE_IMAGES)?;
    text.blocks()
        .find_map(|b| b.image())
        .context("Unsupported image")
}

/// Like [`images`], and resolves which image XObject each placement came from.
///
/// Matching by pixel size settles almost every page. Pixel digests are only computed
/// when two different XObjects have the same size.
pub fn identified_images(page: &mut PdfPage) -> Result<Vec<Placed>> {
    let resources = image_resources(page)?;
    let mut placed = images(page)?;
    let mut digests = HashMap::<i32, Digest>::new();
    for item in &mut placed {
        let candidates: BTreeMap<i32, &PdfObject> = resources
            .iter()
            .filter(|r| r.size == (item.width, item.height))
            .map(|r| (r.xref, &r.object))
            .collect();
        if candidates.len() <= 1 {
            item.xref = candidates.keys().next().copied();
            continue;
        }
        let wanted = digest(&item.image)?;
        for (xref, object) in candidates {
            let found = match digests.get(&xref) {
                Some(d) => *d,
                None => *digests.entry(xref).or_insert(digest(&decode(object)?)?),
            };
            if found == wanted {
                item.xref = Some(xref);
                break;
            }
        }
    }
    Ok(placed)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Graphic {
    pub bounds: Rect,
    pub fill: Option<[f32; 3]>,
    /// A single axis-aligned rectangle that can be recoloured or moved.
    pub plain: bool,
}

pub fn graphics(page: &PdfPage) -> Result<Vec<Graphic>> {
    Ok(page
        .drawings()?
        .into_iter()
        .map(|d| Graphic {
            bounds: d.rect.into(),
            fill: d.fill,
            plain: matches!(d.items.as_slice(), [DrawingItem::Rect { .. }]),
        })
        .collect())
}

pub fn render(page: &PdfPage, zoom: f32) -> Result<Pixmap> {
    Ok(page.to_pixmap(
        &Matrix::new_scale(zoom, zoom),
        &Colorspace::device_rgb(),
        false,
        true,
    )?)
}

#[derive(Clone, Copy, PartialEq)]
pub enum Erase {
    Text,
    TextAndPixels,
    Images,
    Graphics,
}

/// Applies a redaction to `areas`. The annotations never survive in the page.
pub fn erase(page: &mut PdfPage, areas: &[Rect], what: Erase) -> Result<()> {
    if areas.is_empty() {
        return Ok(());
    }
    upright(page, |page| {
        for r in areas {
            page.add_redact_annotation(mupdf::Rect::from(*r))?;
        }
        let keep = PdfRedactTextMethod::None;
        let (text, image_method, line_art) = match what {
            Erase::Text => (
                PdfRedactTextMethod::Remove,
                PdfRedactImageMethod::None,
                false,
            ),
            Erase::TextAndPixels => (
                PdfRedactTextMethod::Remove,
                PdfRedactImageMethod::Pixels,
                false,
            ),
            Erase::Images => (keep, PdfRedactImageMethod::Remove, false),
            Erase::Graphics => (keep, PdfRedactImageMethod::None, true),
        };
        let line_art = if line_art {
            PdfRedactLineArtMethod::RemoveIfCovered
        } else {
            PdfRedactLineArtMethod::None
        };
        page.apply_redactions_with_options(PdfRedactOptions {
            black_boxes: false,
            image_method,
            line_art,
            text,
        })?;
        Ok(())
    })
}

/// Draws on the page with coordinates in unrotated space.
pub fn draw(
    doc: &mut PdfDocument,
    page: &mut PdfPage,
    work: impl FnOnce(&mut Shape<'_>) -> Result<()>,
) -> Result<()> {
    upright(page, |page| {
        let mut shape = Shape::new(page)?;
        work(&mut shape)?;
        shape.commit(doc, true)?;
        Ok(())
    })
}

pub fn fill_rect(shape: &mut Shape<'_>, r: &Rect, color: [f32; 3], outline: bool) -> Result<()> {
    shape.draw_rect(&(*r).into())?.finish(&FinishOptions {
        color: outline.then(|| PdfColor::from(color)),
        fill: Some(PdfColor::from(color)),
        ..Default::default()
    })?;
    Ok(())
}

pub fn stroke_rect(shape: &mut Shape<'_>, r: &Rect, color: [f32; 3], width: f32) -> Result<()> {
    shape.draw_rect(&(*r).into())?.finish(&FinishOptions {
        color: Some(PdfColor::from(color)),
        fill: None,
        width,
        ..Default::default()
    })?;
    Ok(())
}

pub fn stroke_line(
    shape: &mut Shape<'_>,
    a: Point,
    b: Point,
    color: [f32; 3],
    width: f32,
) -> Result<()> {
    shape.draw_line(a, b)?.finish(&FinishOptions {
        color: Some(PdfColor::from(color)),
        fill: None,
        width,
        ..Default::default()
    })?;
    Ok(())
}

/// The image on white, centred in `width` × `height` pixels, with its mask applied.
pub fn image_preview(image: &Image, width: f32, height: f32) -> Result<Pixmap> {
    let mut doc = PdfDocument::new();
    let mut page = doc.new_page(mupdf::Size::new(width, height))?;
    let (w, h) = (image.width() as f32, image.height() as f32);
    let scale = (width / w).min(height / h);
    let (x, y) = ((width - w * scale) / 2., (height - h * scale) / 2.);
    page.insert_image(
        &mut doc,
        mupdf::Rect::new(x, y, x + w * scale, y + h * scale),
        PageImageSource::Image(image),
        InsertImageOptions::default(),
    )?;
    render(&page, 1.)
}

/// Places an encoded image inside `area`, centred, without distorting it.
pub fn place_image(
    doc: &mut PdfDocument,
    page: &mut PdfPage,
    area: Rect,
    bytes: &[u8],
    overlay: bool,
) -> Result<()> {
    let image = Image::from_bytes(bytes)?;
    let (iw, ih) = (image.width() as f32, image.height() as f32);
    ensure!(iw > 0. && ih > 0. && !area.is_empty(), "Unsupported image");
    let scale = (area.width() / iw).min(area.height() / ih);
    let (w, h) = (iw * scale, ih * scale);
    let (x, y) = ((area.x0 + area.x1 - w) / 2., (area.y0 + area.y1 - h) / 2.);
    upright(page, |page| {
        let to_pdf = page.ctm()?.invert().context("Unsupported page geometry")?;
        let target = Rect::new(x, y, x + w, y + h).transform(&to_pdf);
        if overlay {
            page.wrap_contents(doc)?;
        }
        page.insert_image(
            doc,
            target.into(),
            PageImageSource::Image(&image),
            InsertImageOptions {
                overlay,
                ..Default::default()
            },
        )?;
        Ok(())
    })
}

pub fn highlight(page: &mut PdfPage, r: Rect) -> Result<()> {
    upright(page, |page| {
        page.add_highlight_annotation(mupdf::Rect::from(r).quad())?;
        page.update()?;
        Ok(())
    })
}

pub fn note(page: &mut PdfPage, x: f32, y: f32, text: &str) -> Result<()> {
    upright(page, |page| {
        page.add_text_annotation(mupdf::Rect::new(x, y, x + 20., y + 20.), text)?;
        page.update()?;
        Ok(())
    })
}

/// Swaps the listed images for an empty form on this page only.
///
/// Resources can be shared between pages, so they are copied before being changed.
/// Returns the xrefs that were actually detached.
pub fn detach_images(
    doc: &mut PdfDocument,
    page: &PdfPage,
    targets: &BTreeSet<i32>,
) -> Result<BTreeSet<i32>> {
    let hits: Vec<_> = direct_images(page)?
        .into_iter()
        .filter(|(_, xref)| targets.contains(xref))
        .collect();
    if hits.is_empty() {
        return Ok(BTreeSet::new());
    }
    let mut owner = page.object();
    let shared = owner
        .get_dict_inheritable("Resources")?
        .context("Page has no resources")?;
    let mut resources = shared.copy_dict()?;
    let mut objects = resources
        .get_dict("XObject")?
        .context("Page has no images")?
        .copy_dict()?;
    let form =
        doc.new_object_from_str("<</Type/XObject/Subtype/Form/BBox[0 0 1 1]/Resources<<>>>>")?;
    let empty = doc.add_stream(&mupdf::Buffer::from_bytes(b"q Q")?, Some(&form), false)?;
    for (name, _) in &hits {
        objects.dict_put(name.as_str(), empty.try_clone()?)?;
    }
    resources.dict_put("XObject", objects)?;
    owner.dict_put("Resources", resources)?;
    Ok(hits.into_iter().map(|(_, xref)| xref).collect())
}

fn read_contents(page: &PdfPage) -> Result<Vec<u8>> {
    let Some(contents) = page.contents()? else {
        return Ok(Vec::new());
    };
    if !contents.is_array()? {
        return Ok(contents.read_stream()?);
    }
    let mut data = Vec::new();
    for i in 0..contents.len()? as i32 {
        if let Some(part) = contents.get_array(i)? {
            data.extend(part.read_stream()?);
            data.push(b'\n');
        }
    }
    Ok(data)
}

/// Recolours or moves one plain filled rectangle, and proves nothing else changed.
pub fn replace_fill(
    doc: &mut PdfDocument,
    page: &mut PdfPage,
    target: Rect,
    dest: Rect,
    color: Rgb,
) -> Result<()> {
    upright(page, |page| {
        let data = read_contents(page)?;
        let before = graphics(page)?;
        let ctm = page.ctm()?;
        let original = page.contents()?.context("Page has no contents")?;
        let wanted = unit(color);
        let mut owner = page.object();
        for hit in content::filled_rects(&data) {
            let to_page = geom::concat(&hit.ctm, &ctm);
            if hit.rect.transform(&to_page).distance(&target) > 0.02 {
                continue;
            }
            let Some(back) = to_page.invert() else {
                continue;
            };
            let r = dest.transform(&back);
            let mut edited = data[..hit.span.start].to_vec();
            edited.extend(
                format!(
                    "q {:.7} {:.7} {:.7} rg {:.5} {:.5} {:.5} {:.5} re ",
                    wanted[0],
                    wanted[1],
                    wanted[2],
                    r.x0,
                    r.y0,
                    r.width(),
                    r.height()
                )
                .bytes(),
            );
            edited.extend(&hit.paint);
            edited.extend(b" Q");
            edited.extend(&data[hit.span.end..]);
            let stream = doc.add_stream(&mupdf::Buffer::from_bytes(&edited)?, None, false)?;
            owner.dict_put("Contents", stream)?;
            let after = graphics(page)?;
            let changed: Vec<_> = before.iter().zip(&after).filter(|(a, b)| a != b).collect();
            if let [(a, b)] = changed.as_slice()
                && before.len() == after.len()
                && a.fill.is_some()
                && a.bounds.distance(&target) < 0.02
                && b.bounds.distance(&dest) < 0.02
                && b.fill
                    .is_some_and(|f| f.iter().zip(wanted).all(|(x, y)| (x - y).abs() < 0.002))
            {
                return Ok(());
            }
            owner.dict_put("Contents", original.try_clone()?)?;
        }
        bail!("Cannot safely change this background in place. Its PDF shape is not a simple fill.")
    })
}

/// Keeps only `order`, in that order. Each page may appear once.
pub fn reorder(doc: &mut PdfDocument, order: &[usize]) -> Result<()> {
    doc.select_pages(order.to_vec())?;
    let mut current = order.to_vec();
    current.sort_unstable();
    for (at, page) in order.iter().enumerate() {
        let from = at
            + current[at..]
                .iter()
                .position(|p| p == page)
                .context("Page order")?;
        if from != at {
            doc.move_page(from, at)?;
            let moved = current.remove(from);
            current.insert(at, moved);
        }
    }
    Ok(())
}

/// Writes next to `path`, then publishes with one rename. `garbage` follows MuPDF levels.
pub fn append(doc: &mut PdfDocument, other: &PdfDocument) -> Result<()> {
    doc.insert_pdf(other, InsertPdfOptions::default())?;
    Ok(())
}

pub fn write(doc: &PdfDocument, path: &Path, garbage: i32) -> Result<()> {
    let folder = path.parent().context("Choose a destination folder")?;
    let temp = tempfile::Builder::new()
        .suffix(".partial")
        .tempfile_in(folder)?
        .into_temp_path();
    save(doc, &temp, garbage)?;
    temp.persist(path).map_err(|e| e.error)?;
    Ok(())
}

pub fn save(doc: &PdfDocument, path: &Path, garbage: i32) -> Result<()> {
    let mut options = mupdf::pdf::PdfWriteOptions::default();
    options.set_garbage_level(garbage).set_compress(true);
    let name = path.to_str().context("Unsupported file name")?;
    doc.save_with_options(name, options)?;
    Ok(())
}
