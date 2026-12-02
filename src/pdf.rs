use std::fs::File;
use std::io::{self, Read, Seek};
use std::path::Path;
use std::sync::{Mutex, OnceLock};

use anyhow::{Context, Result, bail, ensure};
use pdfium_render::prelude::{PdfBitmapFormat, PdfDocument, PdfPage, PdfRenderConfig, Pdfium};

use crate::format::{DocumentInfo, Extraction, Page, PageInfo, PageTextSource};
use crate::layout::{self, Word};
use crate::models::Cache;
use crate::vision::image::RgbImage;
use crate::vision::ocr::OcrModels;
use crate::vision::tatr::TableModels;
use crate::{BBox, ExtractOptions, PdfError, TableMode, TextSource};

const POINTS_PER_INCH: f32 = 72.0;

/// Inspect page sizes, rotation and the native text layer without loading models.
///
/// # Errors
///
/// Returns an error for an inaccessible or invalid PDF, unavailable `PDFium`, or unreadable page.
pub fn info(path: impl AsRef<Path>) -> std::result::Result<DocumentInfo, PdfError> {
    inspect(path.as_ref()).map_err(PdfError::from_anyhow)
}

fn inspect(path: &Path) -> Result<DocumentInfo> {
    let cache = Cache::new(None)?;
    let document = open_pdf(path, &cache)?;
    let total_pages = document.pages().len();
    let mut pages = Vec::with_capacity(usize::from(total_pages));
    for index in 0..total_pages {
        let page_number = index + 1;
        let page = document
            .pages()
            .get(index)
            .with_context(|| format!("opening page {page_number}"))?;
        let rotation = page_rotation(&page)?;
        let text = page
            .text()
            .with_context(|| format!("reading the text layer on page {page_number}"))?;
        let char_count = text
            .chars()
            .iter()
            .filter_map(|glyph| glyph.unicode_char())
            .filter(|c| !c.is_whitespace() && !c.is_control())
            .count();
        pages.push(PageInfo {
            page: page_number,
            width_pt: page.width().value,
            height_pt: page.height().value,
            rotation,
            char_count,
            has_text_layer: rotation == 0 && char_count > 0,
        });
    }
    Ok(DocumentInfo {
        file_name: file_name(path),
        total_pages,
        pages,
    })
}

/// Extract text and tables from selected pages, loading visual models on demand.
///
/// # Errors
///
/// Returns an error for invalid options, inaccessible dependencies, unreadable PDF pages, or failed visual inference.
pub fn extract(
    path: impl AsRef<Path>,
    options: &ExtractOptions,
) -> std::result::Result<Extraction, PdfError> {
    extract_document(path.as_ref(), options).map_err(PdfError::from_anyhow)
}

fn extract_document(path: &Path, options: &ExtractOptions) -> Result<Extraction> {
    let scale = options.dpi / POINTS_PER_INCH;
    ensure!(
        scale.is_finite() && scale > 0.0,
        "DPI must be finite and positive"
    );
    ensure!(
        (0.0..=1.0).contains(&options.table_threshold),
        "table threshold must be between 0 and 1"
    );
    let cache = Cache::new(options.models_dir.as_deref())?;
    let document = open_pdf(path, &cache)?;
    let total_pages = document.pages().len();
    let page_numbers = match &options.pages {
        Some(pages) => pages.resolve(total_pages)?,
        None => (1..=total_pages).collect(),
    };
    let mut ocr = OcrModels::default();
    let mut tables = TableModels::default();
    let mut pages = Vec::with_capacity(page_numbers.len());
    for page_number in page_numbers {
        let result = (|| -> Result<Page> {
            let page = document.pages().get(page_number - 1)?;
            let rotation = page_rotation(&page)?;
            let (width_pt, height_pt) = (page.width().value, page.height().value);
            let mut dimensions = [width_pt * scale, height_pt * scale];
            ensure!(
                dimensions
                    .iter()
                    .all(|size| size.is_finite() && *size > 0.0),
                "invalid page dimensions"
            );
            let mut words = if rotation == 0 && options.text_source != TextSource::Ocr {
                native_words(&page, scale, dimensions)?
            } else {
                Vec::new()
            };
            let source = match options.text_source {
                TextSource::Ocr => PageTextSource::Ocr,
                TextSource::Auto if words.is_empty() => PageTextSource::Ocr,
                TextSource::Auto | TextSource::Layer => PageTextSource::Layer,
            };
            let mut detections = Vec::new();
            if source == PageTextSource::Ocr || options.tables == TableMode::Detect {
                let image = render(&page, dimensions)?;
                let view = image.view();
                dimensions = [view.width as f32, view.height as f32];
                if source == PageTextSource::Ocr {
                    words = ocr.recognize(view, options.recognition, &cache)?;
                }
                if options.tables == TableMode::Detect {
                    detections = tables.recognize(view, options.table_threshold, &cache)?;
                }
            }
            let mut result = Page {
                page: page_number,
                width_pt,
                height_pt,
                rotation,
                text_source: source,
                blocks: layout::assemble_page(&words, &detections),
            };
            result.set_coordinates(dimensions, options.coordinates);
            Ok(result)
        })()
        .with_context(|| format!("extracting page {page_number}"))?;
        pages.push(result);
    }
    Ok(Extraction {
        file_name: file_name(path),
        total_pages,
        pages,
    })
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

fn open_pdf(path: &Path, cache: &Cache) -> Result<PdfDocument<'static>> {
    let mut file = File::open(path).with_context(|| format!("opening {}", path.display()))?;
    let mut header = [0_u8; 4];
    match file.read_exact(&mut header) {
        Ok(()) if header == *b"%PDF" => {}
        Ok(()) => bail!("{} is not a PDF: missing %PDF header", path.display()),
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => {
            bail!("{} is not a PDF: missing %PDF header", path.display());
        }
        Err(error) => return Err(error).with_context(|| format!("reading {}", path.display())),
    }
    file.rewind()?;
    pdfium(cache)?
        .load_pdf_from_reader(file, None)
        .with_context(|| format!("parsing PDF {}", path.display()))
}

fn pdfium(cache: &Cache) -> Result<&'static Pdfium> {
    // PDFium initializes global state and destroys it when the binding is dropped.
    static BINDINGS: OnceLock<Pdfium> = OnceLock::new();
    static INITIALIZING: Mutex<()> = Mutex::new(());
    if let Some(pdfium) = BINDINGS.get() {
        return Ok(pdfium);
    }
    let _initializing = INITIALIZING
        .lock()
        .map_err(|_| anyhow::anyhow!("PDFium initialization lock was poisoned"))?;
    if let Some(pdfium) = BINDINGS.get() {
        return Ok(pdfium);
    }
    let pdfium = cache.pdfium()?;
    Ok(BINDINGS.get_or_init(|| pdfium))
}

fn page_rotation(page: &PdfPage<'_>) -> Result<u16> {
    Ok(page.rotation()?.as_degrees() as u16)
}

struct Fragment {
    word: Word,
    baseline: f32,
    last: BBox,
}

fn native_words(page: &PdfPage<'_>, scale: f32, [width, height]: [f32; 2]) -> Result<Vec<Word>> {
    let text = page.text()?;
    let page_box = page.boundaries().bounding()?.bounds;
    let (page_left, page_top) = (page_box.left().value, page_box.top().value);
    let mut words = Vec::new();
    let mut current: Option<Fragment> = None;
    let mut space = false;
    for glyph in text.chars().iter() {
        let Some(character) = glyph.unicode_char() else {
            continue;
        };
        if matches!(character, '\r' | '\n') {
            if let Some(fragment) = current.take() {
                words.push(fragment.word);
            }
            space = false;
            continue;
        }
        if character.is_whitespace() {
            space = true;
            continue;
        }
        if character.is_control() {
            continue;
        }
        let Ok(bounds) = glyph.loose_bounds().or_else(|_| glyph.tight_bounds()) else {
            continue;
        };
        let bbox = BBox::new(
            (bounds.left().value - page_left) * scale,
            (page_top - bounds.top().value) * scale,
            (bounds.right().value - page_left) * scale,
            (page_top - bounds.bottom().value) * scale,
        )
        .clipped(width, height);
        if bbox.height() <= 0.0 || bbox.width() < 0.0 {
            continue;
        }
        let origin_y = glyph
            .origin_y()
            .map_or(bounds.bottom().value, |origin| origin.value);
        let baseline = (page_top - origin_y) * scale;
        if let Some(fragment) = current.as_mut() {
            let char_height = bbox.height().min(fragment.last.height());
            let limit = (8.0 * scale).max(3.0 * char_height);
            let gap = bbox.x1 - fragment.last.x2;
            let same_baseline = (fragment.baseline - baseline).abs() <= 0.25 * char_height;
            if same_baseline && gap <= limit && bbox.x1 >= fragment.last.x1 - char_height {
                if space {
                    fragment.word.text.push(' ');
                }
                fragment.word.text.push(character);
                fragment.word.bbox = fragment.word.bbox.union(bbox);
                fragment.last = bbox;
                space = false;
                continue;
            }
        }
        if let Some(fragment) = current.replace(Fragment {
            word: Word {
                bbox,
                text: character.to_string(),
                score: 1.0,
            },
            baseline,
            last: bbox,
        }) {
            words.push(fragment.word);
        }
        space = false;
    }
    if let Some(fragment) = current {
        words.push(fragment.word);
    }
    Ok(words)
}

fn render(page: &PdfPage<'_>, [width, height]: [f32; 2]) -> Result<RgbImage> {
    let (width, height) = (width.round().max(1.0), height.round().max(1.0));
    // PDFium computes the byte length from the stride and height using 32-bit integers.
    ensure!(
        f64::from(width) * f64::from(height) * 4.0 <= f64::from(i32::MAX),
        "rendered bitmap is too large; reduce --dpi"
    );
    let config = PdfRenderConfig::new()
        .set_fixed_size(width as i32, height as i32)
        .set_format(PdfBitmapFormat::BGRA)
        .set_reverse_byte_order(false);
    let bitmap = page.render_with_config(&config)?;
    let (width, height) = (
        usize::try_from(bitmap.width())?,
        usize::try_from(bitmap.height())?,
    );
    let mut pixels = bitmap.as_raw_bytes();
    drop(bitmap);
    let count = width * height;
    ensure!(
        width > 0 && height > 0 && pixels.len() == count * 4,
        "invalid PDFium bitmap length"
    );
    for index in 0..count {
        let source = index * 4;
        let target = index * 3;
        let rgb = [pixels[source + 2], pixels[source + 1], pixels[source]];
        pixels[target..target + 3].copy_from_slice(&rgb);
    }
    pixels.truncate(count * 3);
    Ok(RgbImage::new(width, height, pixels))
}
