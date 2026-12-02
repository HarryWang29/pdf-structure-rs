//! Structure PDF pages as Markdown or coordinate-aware JSON.

pub mod cli;
pub mod format;
pub mod layout;
mod models;
mod pdf;
mod vision;

use std::error::Error;
use std::fmt;
use std::path::PathBuf;

pub use cli::{PageRange, PageRangeError};
pub use pdf::{extract, info};
pub use vision::image::BBox;

/// Preferred source of characters for each page.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, clap::ValueEnum)]
pub enum TextSource {
    /// Use native text where possible and recognize the remaining pages.
    #[default]
    Auto,
    /// Extract only the unrotated native text layer.
    Layer,
    /// Recognize text from rendered pages.
    Ocr,
}

/// Controls visual table detection and reconstruction.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TableMode {
    /// Detect and reconstruct tables.
    #[default]
    Detect,
    /// Extract all text as lines.
    Skip,
}

/// The text recognizer used by OCR.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum RecModel {
    /// Higher-accuracy PP-OCRv5 server recognizer.
    #[default]
    Server,
    /// Smaller PP-OCRv5 mobile recognizer.
    Mobile,
}

/// Controls the presence of normalized bounding boxes in the result.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Coordinates {
    /// Include bounding boxes.
    #[default]
    Include,
    /// Omit bounding boxes.
    Omit,
}

/// Selects the pages and processing options for an extraction.
#[derive(Debug, Clone)]
pub struct ExtractOptions {
    /// Page selection. `None` selects every page.
    pub pages: Option<PageRange>,
    /// Preferred text source.
    pub text_source: TextSource,
    /// Whether to run visual table detection.
    pub tables: TableMode,
    /// OCR recognizer to use when needed.
    pub recognition: RecModel,
    /// Whether to include coordinates in the result.
    pub coordinates: Coordinates,
    /// Render resolution in dots per inch.
    pub dpi: f32,
    /// Minimum table detection and structure confidence.
    pub table_threshold: f32,
    /// Model cache override. The environment and default location are used if absent.
    pub models_dir: Option<PathBuf>,
}

impl Default for ExtractOptions {
    fn default() -> Self {
        Self {
            pages: None,
            text_source: TextSource::Auto,
            tables: TableMode::Detect,
            recognition: RecModel::Server,
            coordinates: Coordinates::Include,
            dpi: 200.0,
            table_threshold: 0.5,
            models_dir: None,
        }
    }
}

/// Failure to read, render or extract a PDF.
#[derive(Debug)]
pub struct PdfError(anyhow::Error);

impl PdfError {
    pub(crate) fn from_anyhow(error: anyhow::Error) -> Self {
        Self(error)
    }
}

impl fmt::Display for PdfError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, f)
    }
}

impl Error for PdfError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        self.0.source()
    }
}
