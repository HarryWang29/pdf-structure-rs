//! Document inspection, extraction results and Markdown rendering.

use std::io::{self, Write};

use serde::Serialize;

use crate::{BBox, Coordinates};

/// Basic information about one PDF page.
#[derive(Debug, Clone, Serialize)]
pub struct PageInfo {
    /// One-based page number.
    pub page: u16,
    /// Displayed page width in PDF points.
    pub width_pt: f32,
    /// Displayed page height in PDF points.
    pub height_pt: f32,
    /// Clockwise page rotation in degrees.
    pub rotation: u16,
    /// Number of non-whitespace native Unicode characters.
    pub char_count: usize,
    /// Whether the page has an unrotated native text layer.
    pub has_text_layer: bool,
}

/// Document metadata obtained without running any visual model.
#[derive(Debug, Clone, Serialize)]
pub struct DocumentInfo {
    /// Input filename without its parent path.
    pub file_name: String,
    /// Number of pages in the input PDF.
    pub total_pages: u16,
    /// Metadata in document order.
    pub pages: Vec<PageInfo>,
}

/// Text source used to produce the page's characters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PageTextSource {
    /// PDF native glyphs.
    Layer,
    /// OCR detections and recognition.
    Ocr,
}

/// One visual line or column segment.
#[derive(Debug, Clone, Serialize)]
pub struct Line {
    /// Extracted text.
    pub text: String,
    /// Union of the boxes of this line's text.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bbox: Option<BBox>,
    /// Markdown heading level inferred from relative text size.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub heading_level: Option<u8>,
    #[serde(skip)]
    pub(crate) paragraph_break: bool,
}

/// One cell in a reconstructed table grid.
#[derive(Debug, Clone, Serialize)]
pub struct Cell {
    /// Extracted cell text, including text belonging to a merged cell.
    pub text: String,
    /// Extent of the cell across its row and column bands.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bbox: Option<BBox>,
    /// Number of rows covered by this cell.
    pub row_span: usize,
    /// Number of columns covered by this cell.
    pub col_span: usize,
}

/// A reconstructed table in reading order.
#[derive(Debug, Clone, Serialize)]
pub struct Table {
    /// Bounding box detected for the entire table.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bbox: Option<BBox>,
    /// Rectangular row-major grid. A merged cell occupies its top left position and covers `None` entries.
    pub cells: Vec<Vec<Option<Cell>>>,
}

/// A line or table in a page's reading order.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Block {
    /// A line of text.
    Line(Line),
    /// A complete table.
    Table(Table),
}

/// Extracted content and geometry for one selected page.
#[derive(Debug, Clone, Serialize)]
pub struct Page {
    /// One-based page number in the input PDF.
    pub page: u16,
    /// Displayed page width in PDF points.
    pub width_pt: f32,
    /// Displayed page height in PDF points.
    pub height_pt: f32,
    /// Clockwise page rotation in degrees.
    pub rotation: u16,
    /// Text source selected for this page.
    pub text_source: PageTextSource,
    /// Lines and tables ordered by position on the page.
    pub blocks: Vec<Block>,
}

impl Page {
    pub(crate) fn set_coordinates(&mut self, [width, height]: [f32; 2], mode: Coordinates) {
        let convert = |bbox: &mut Option<BBox>| {
            *bbox = match mode {
                Coordinates::Include => bbox.map(|bbox| bbox.normalized(width, height)),
                Coordinates::Omit => None,
            };
        };
        for block in &mut self.blocks {
            match block {
                Block::Line(line) => convert(&mut line.bbox),
                Block::Table(table) => {
                    convert(&mut table.bbox);
                    for cell in table.cells.iter_mut().flatten().flatten() {
                        convert(&mut cell.bbox);
                    }
                }
            }
        }
    }
}

/// A structured extraction from selected pages of a single PDF.
#[derive(Debug, Clone, Serialize)]
pub struct Extraction {
    /// Input filename without its parent path.
    pub file_name: String,
    /// Number of pages in the input PDF.
    pub total_pages: u16,
    /// Processed pages in document order.
    pub pages: Vec<Page>,
}

#[derive(Debug, Clone, Copy, Default, Serialize, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub(crate) enum OutputFormat {
    #[default]
    Md,
    Json,
}

#[derive(Serialize)]
pub(crate) struct OutputSummary<'result> {
    pub(crate) file_name: &'result str,
    pub(crate) output_path: &'result std::path::Path,
    pub(crate) format: OutputFormat,
    pub(crate) total_pages: u16,
    pub(crate) processed_pages: usize,
    pub(crate) table_count: usize,
    pub(crate) line_count: usize,
    pub(crate) char_count: usize,
    pub(crate) cost_ms: u128,
}

impl<'result> OutputSummary<'result> {
    pub(crate) fn new(
        extraction: &'result Extraction,
        output_path: &'result std::path::Path,
        format: OutputFormat,
        elapsed: std::time::Duration,
    ) -> Self {
        let mut summary = Self {
            file_name: &extraction.file_name,
            output_path,
            format,
            total_pages: extraction.total_pages,
            processed_pages: extraction.pages.len(),
            table_count: 0,
            line_count: 0,
            char_count: 0,
            cost_ms: elapsed.as_millis(),
        };
        for block in extraction.pages.iter().flat_map(|page| &page.blocks) {
            match block {
                Block::Line(line) => {
                    summary.line_count += 1;
                    summary.char_count += line.text.chars().count();
                }
                Block::Table(table) => {
                    summary.table_count += 1;
                    summary.char_count += table
                        .cells
                        .iter()
                        .flatten()
                        .flatten()
                        .map(|cell| cell.text.chars().count())
                        .sum::<usize>();
                }
            }
        }
        summary
    }
}

/// Write Markdown with page headings when the document or extraction has multiple pages.
///
/// # Errors
///
/// Returns any I/O error from the supplied writer.
pub fn write_markdown(extraction: &Extraction, mut output: impl Write) -> io::Result<()> {
    let show_page_headings = extraction.total_pages > 1 || extraction.pages.len() > 1;
    let mut wrote_content = false;
    for page in &extraction.pages {
        if show_page_headings {
            if wrote_content {
                output.write_all(b"\n\n")?;
            }
            write!(output, "## Page {}", page.page)?;
            wrote_content = true;
        }
        let mut previous_line: Option<&Line> = None;
        for block in &page.blocks {
            match block {
                Block::Line(line) => {
                    if wrote_content {
                        let continues_paragraph = previous_line.is_some_and(|previous| {
                            previous.heading_level.is_none()
                                && line.heading_level.is_none()
                                && !line.paragraph_break
                        });
                        output.write_all(if continues_paragraph {
                            b"  \n"
                        } else {
                            b"\n\n"
                        })?;
                    }
                    if let Some(level) = line.heading_level {
                        for _ in 0..level {
                            output.write_all(b"#")?;
                        }
                        output.write_all(b" ")?;
                    }
                    write_line(&line.text, &mut output)?;
                    previous_line = Some(line);
                }
                Block::Table(table) => {
                    if wrote_content {
                        output.write_all(b"\n\n")?;
                    }
                    write_table(table, &mut output)?;
                    previous_line = None;
                }
            }
            wrote_content = true;
        }
    }
    if wrote_content {
        output.write_all(b"\n")?;
    }
    Ok(())
}

fn write_line(text: &str, output: &mut impl Write) -> io::Result<()> {
    if let Some(marker) = leading_marker(text) {
        output.write_all(&text.as_bytes()[..marker])?;
        output.write_all(b"\\")?;
        output.write_all(&text.as_bytes()[marker..])
    } else {
        output.write_all(text.as_bytes())
    }
}

fn leading_marker(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    match bytes {
        [b'>' | b'<' | b'\\', ..] => return Some(0),
        [b'-' | b'+' | b'*', second, ..] if second.is_ascii_whitespace() => return Some(0),
        _ => {}
    }
    let markers = |marker| bytes.iter().take_while(|&&byte| byte == marker).count();
    let hashes = markers(b'#');
    if (1..=6).contains(&hashes) && bytes.get(hashes).is_none_or(u8::is_ascii_whitespace) {
        return Some(0);
    }
    if markers(b'`') >= 3 || markers(b'~') >= 3 {
        return Some(0);
    }
    if let Some(marker @ (b'-' | b'*' | b'_' | b'=')) = bytes.first()
        && bytes
            .iter()
            .filter(|b| !b.is_ascii_whitespace())
            .all(|b| b == marker)
    {
        return Some(0);
    }
    let digits = bytes
        .iter()
        .take_while(|byte| byte.is_ascii_digit())
        .count();
    if (1..=9).contains(&digits)
        && matches!(bytes.get(digits), Some(b'.' | b')'))
        && bytes.get(digits + 1).is_none_or(u8::is_ascii_whitespace)
    {
        return Some(digits);
    }
    None
}

fn write_table(table: &Table, output: &mut impl Write) -> io::Result<()> {
    for (index, row) in table.cells.iter().enumerate() {
        if index > 0 {
            output.write_all(b"\n")?;
        }
        output.write_all(b"|")?;
        for cell in row {
            output.write_all(b" ")?;
            if let Some(cell) = cell {
                write_cell(&cell.text, output)?;
            }
            output.write_all(b" |")?;
        }
        if index == 0 {
            output.write_all(b"\n|")?;
            for _ in row {
                output.write_all(b" --- |")?;
            }
        }
    }
    Ok(())
}

fn write_cell(text: &str, output: &mut impl Write) -> io::Result<()> {
    let bytes = text.as_bytes();
    let mut start = 0;
    for (index, marker) in text.match_indices(['|', '\\', '\n']) {
        output.write_all(&bytes[start..index])?;
        match marker {
            "|" => output.write_all(b"\\|")?,
            "\\" => output.write_all(b"\\\\")?,
            _ => output.write_all(b"<br>")?,
        }
        start = index + 1;
    }
    output.write_all(&bytes[start..])
}
