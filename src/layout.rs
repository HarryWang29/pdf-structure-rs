//! Assemble pixel-space words and table predictions into a page's reading order.

use std::ops::Range;

use crate::BBox;
use crate::format::{Block, Cell, Line, Table};

/// One native text fragment or recognized image region in page pixels.
#[derive(Debug, Clone)]
pub struct Word {
    /// Pixel bounds of the source glyphs or image region.
    pub bbox: BBox,
    /// Extracted characters.
    pub text: String,
    /// Recognition confidence, or `1.0` for native text.
    pub score: f32,
}

/// Semantic classes used by table structure recognition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StructureClass {
    /// Column extent.
    Column,
    /// Row extent.
    Row,
    /// Column header region.
    ColumnHeader,
    /// Header spanning part of a row.
    ProjectedRowHeader,
    /// Cell spanning multiple rows or columns.
    Spanning,
}

/// One structure prediction for a detected table.
#[derive(Debug, Clone, Copy)]
pub struct StructurePart {
    /// Predicted structure class.
    pub class: StructureClass,
    /// Box translated into page pixels.
    pub bbox: BBox,
    /// Class confidence.
    pub score: f32,
}

/// The page bounds and structure predictions of one table.
#[derive(Debug, Clone)]
pub struct TableDetection {
    /// Outer edge of the table in page pixels.
    pub bbox: BBox,
    /// Row, column, header and spanning predictions.
    pub parts: Vec<StructurePart>,
}

/// Attach words to tables and visual lines, keeping coordinates in page pixels.
#[must_use]
pub fn assemble_page(words: &[Word], tables: &[TableDetection]) -> Vec<Block> {
    let mut remaining: Vec<&Word> = words.iter().collect();
    let mut blocks = Vec::with_capacity(tables.len());
    for detection in tables {
        if let Some(table) = assemble_table(&remaining, detection) {
            let bbox = detection.bbox;
            remaining.retain(|word| !bbox.contains(word.bbox.center()));
            blocks.push(((bbox.y1, bbox.x1), Block::Table(table)));
        }
    }

    let mut lines = Vec::new();
    for row in visual_rows(&mut remaining) {
        let max_gap = 2.0 * row.bbox.height();
        for segment in row
            .words
            .chunk_by(|left, right| right.bbox.x1 - left.bbox.x2 <= max_gap)
        {
            let segment_bbox = segment
                .iter()
                .skip(1)
                .fold(segment[0].bbox, |bbox, word| bbox.union(word.bbox));
            let mut text = String::new();
            for word in segment {
                append_fragment(&mut text, &word.text);
            }
            if !text.is_empty() {
                lines.push((row.bbox.y1, segment_bbox, text));
            }
        }
    }
    if !lines.is_empty() {
        let mut heights: Vec<f32> = lines.iter().map(|(_, bbox, _)| bbox.height()).collect();
        let quartile = (heights.len() - 1) / 4;
        let (_, body_height, _) = heights.select_nth_unstable_by(quartile, f32::total_cmp);
        let heading_height = 1.5 * *body_height;
        for (sort_y1, bbox, text) in lines {
            let is_heading = bbox.height() >= heading_height && text.chars().count() <= 40;
            let line = Line {
                text,
                bbox: Some(bbox),
                heading_level: is_heading.then_some(3),
                paragraph_break: false,
            };
            blocks.push(((sort_y1, bbox.x1), Block::Line(line)));
        }
    }
    blocks.sort_by(|((a_y1, a_x1), _), ((b_y1, b_x1), _)| {
        a_y1.total_cmp(b_y1).then_with(|| a_x1.total_cmp(b_x1))
    });
    let mut previous: Option<BBox> = None;
    blocks
        .into_iter()
        .map(|(_, mut block)| {
            if let Block::Line(line) = &mut block {
                if let (Some(bbox), Some(previous)) = (line.bbox, previous) {
                    line.paragraph_break = bbox.y1 - previous.y2 > 0.8 * previous.height();
                }
                previous = line.bbox;
            } else {
                previous = None;
            }
            block
        })
        .collect()
}

#[derive(Clone, Copy)]
enum Axis {
    Rows,
    Columns,
}

impl Axis {
    fn band(self, bbox: BBox) -> Band {
        match self {
            Self::Rows => Band {
                start: bbox.y1,
                end: bbox.y2,
            },
            Self::Columns => Band {
                start: bbox.x1,
                end: bbox.x2,
            },
        }
    }
}

#[derive(Clone, Copy)]
struct Band {
    start: f32,
    end: f32,
}

impl Band {
    fn size(self) -> f32 {
        self.end - self.start
    }

    fn center(self) -> f32 {
        0.5 * (self.start + self.end)
    }

    fn overlap(self, other: Self) -> f32 {
        self.end.min(other.end) - self.start.max(other.start)
    }
}

fn bands_for(table: &TableDetection, axis: Axis) -> Vec<Band> {
    let (primary, alternative) = match axis {
        Axis::Rows => (StructureClass::Row, StructureClass::ProjectedRowHeader),
        Axis::Columns => (StructureClass::Column, StructureClass::ColumnHeader),
    };
    let mut parts: Vec<_> = table
        .parts
        .iter()
        .filter(|part| part.class == primary || part.class == alternative)
        .collect();
    // A header generally crosses several bands. Use it only where a regular band is missing.
    parts.sort_unstable_by(|a, b| {
        (a.class == alternative)
            .cmp(&(b.class == alternative))
            .then_with(|| b.score.total_cmp(&a.score))
    });
    let limit = axis.band(table.bbox);
    let mut bands: Vec<Band> = Vec::with_capacity(parts.len());
    for part in parts {
        let band = axis.band(part.bbox);
        let band = Band {
            start: band.start.max(limit.start),
            end: band.end.min(limit.end),
        };
        if band.size() > 0.0
            && bands
                .iter()
                .all(|other| other.overlap(band) <= 0.8 * other.size().min(band.size()))
        {
            bands.push(band);
        }
    }
    bands.sort_unstable_by(|a, b| a.center().total_cmp(&b.center()));
    fill_edges(&mut bands, limit);
    bands
}

fn fill_edges(bands: &mut Vec<Band>, limit: Band) {
    let (Some(first), Some(last)) = (bands.first().copied(), bands.last().copied()) else {
        return;
    };
    let mut sizes: Vec<_> = bands.iter().map(|band| band.size()).collect();
    sizes.sort_unstable_by(f32::total_cmp);
    let median = (sizes[(sizes.len() - 1) / 2] + sizes[sizes.len() / 2]) * 0.5;
    let missing_band = |gap: f32| gap > 0.6 * median && gap < 3.0 * median;
    if missing_band(first.start - limit.start) {
        bands.insert(
            0,
            Band {
                start: limit.start,
                end: first.start,
            },
        );
    }
    if missing_band(limit.end - last.end) {
        bands.push(Band {
            start: last.end,
            end: limit.end,
        });
    }
}

fn find_band(bands: &[Band], point: f32) -> Option<usize> {
    let mut closest = None;
    for (index, &band) in bands.iter().enumerate() {
        let gap = (band.start - point).max(point - band.end).max(0.0);
        let priority = if point >= band.start && point <= band.end {
            0
        } else if gap <= 4.0 {
            1
        } else if gap <= 0.6 * band.size() {
            2
        } else {
            continue;
        };
        let center_distance = (point - band.center()).abs();
        let score = (priority, gap, center_distance);
        if closest.is_none_or(|(best_score, _)| score < best_score) {
            closest = Some((score, index));
        }
    }
    closest.map(|(_, index)| index)
}

struct Slot<'words> {
    words: Vec<&'words Word>,
    row_span: usize,
    col_span: usize,
}

fn assemble_table(words: &[&Word], detection: &TableDetection) -> Option<Table> {
    let rows = bands_for(detection, Axis::Rows);
    let columns = bands_for(detection, Axis::Columns);
    if rows.is_empty() || columns.is_empty() {
        return None;
    }
    let mut grid: Vec<Vec<Vec<&Word>>> = (0..rows.len())
        .map(|_| vec![Vec::new(); columns.len()])
        .collect();
    let mut row_occupied = vec![false; rows.len()];
    let mut occupied = vec![false; columns.len()];
    for &word in words {
        let center = word.bbox.center();
        if detection.bbox.contains(center)
            && let (Some(row), Some(column)) =
                (find_band(&rows, center.1), find_band(&columns, center.0))
        {
            grid[row][column].push(word);
            row_occupied[row] = true;
            occupied[column] = true;
        }
    }
    if !occupied.contains(&true) {
        return None;
    }
    let rows: Vec<_> = rows
        .into_iter()
        .zip(&row_occupied)
        .filter_map(|(band, &has_text)| has_text.then_some(band))
        .collect();
    let columns: Vec<_> = columns
        .into_iter()
        .zip(&occupied)
        .filter_map(|(band, &has_text)| has_text.then_some(band))
        .collect();
    let mut grid: Vec<Vec<Option<Slot<'_>>>> = grid
        .into_iter()
        .zip(&row_occupied)
        .filter(|(_, has_text)| **has_text)
        .map(|(row, _)| {
            row.into_iter()
                .zip(&occupied)
                .filter(|(_, has_text)| **has_text)
                .map(|(words, _)| {
                    Some(Slot {
                        words,
                        row_span: 1,
                        col_span: 1,
                    })
                })
                .collect()
        })
        .collect();
    let mut spans: Vec<_> = detection
        .parts
        .iter()
        .filter(|part| {
            matches!(
                part.class,
                StructureClass::Spanning | StructureClass::ProjectedRowHeader
            )
        })
        .collect();
    spans.sort_unstable_by(|a, b| b.score.total_cmp(&a.score));
    for span in spans {
        if let (Some(row_range), Some(col_range)) = (
            covered_bands(&rows, Axis::Rows.band(span.bbox)),
            covered_bands(&columns, Axis::Columns.band(span.bbox)),
        ) {
            merge_cells(&mut grid, row_range, col_range);
        }
    }
    let cells = grid
        .into_iter()
        .enumerate()
        .map(|(row, slots)| {
            slots
                .into_iter()
                .enumerate()
                .map(|(column, slot)| {
                    slot.map(|mut slot| {
                        let mut text = String::new();
                        for row in visual_rows(&mut slot.words) {
                            for word in row.words {
                                append_fragment(&mut text, &word.text);
                            }
                        }
                        Cell {
                            text,
                            bbox: Some(BBox::new(
                                columns[column].start,
                                rows[row].start,
                                columns[column + slot.col_span - 1].end,
                                rows[row + slot.row_span - 1].end,
                            )),
                            row_span: slot.row_span,
                            col_span: slot.col_span,
                        }
                    })
                })
                .collect()
        })
        .collect();
    Some(Table {
        bbox: Some(detection.bbox),
        cells,
    })
}

fn covered_bands(bands: &[Band], span: Band) -> Option<Range<usize>> {
    let mut covered = bands
        .iter()
        .enumerate()
        .filter(|(_, band)| span.overlap(**band) >= 0.5 * band.size());
    let (first, _) = covered.next()?;
    let last = covered.next_back().map_or(first, |(last, _)| last);
    Some(first..last + 1)
}

fn merge_cells(grid: &mut [Vec<Option<Slot<'_>>>], rows: Range<usize>, columns: Range<usize>) {
    if (rows.len() == 1 && columns.len() == 1)
        || grid[rows.clone()].iter().any(|row| {
            row[columns.clone()].iter().any(|slot| {
                slot.as_ref()
                    .is_none_or(|slot| slot.row_span > 1 || slot.col_span > 1)
            })
        })
    {
        return;
    }
    let Some(mut anchor) = grid[rows.start][columns.start].take() else {
        return;
    };
    anchor.row_span = rows.len();
    anchor.col_span = columns.len();
    for row in &mut grid[rows.clone()] {
        for slot in &mut row[columns.clone()] {
            if let Some(other) = slot.take() {
                anchor.words.extend(other.words);
            }
        }
    }
    grid[rows.start][columns.start] = Some(anchor);
}

struct VisualRow<'words> {
    bbox: BBox,
    words: Vec<&'words Word>,
}

fn visual_rows<'words>(words: &mut [&'words Word]) -> Vec<VisualRow<'words>> {
    words.sort_by(|a, b| {
        a.bbox
            .y1
            .total_cmp(&b.bbox.y1)
            .then_with(|| a.bbox.x1.total_cmp(&b.bbox.x1))
    });
    let mut rows: Vec<VisualRow<'words>> = Vec::new();
    let mut active: Vec<usize> = Vec::new();
    for &word in words.iter() {
        active.retain(|&index| rows[index].bbox.y2 > word.bbox.y1);
        let band = Axis::Rows.band(word.bbox);
        let row = active
            .iter()
            .filter_map(|&index| {
                let other = Axis::Rows.band(rows[index].bbox);
                let shared = band.overlap(other);
                (shared > 0.6 * other.size().min(band.size())).then_some((index, shared))
            })
            .max_by(|(_, a), (_, b)| a.total_cmp(b));
        if let Some((index, _)) = row {
            let row = &mut rows[index];
            row.bbox = row.bbox.union(word.bbox);
            row.words.push(word);
        } else {
            active.push(rows.len());
            rows.push(VisualRow {
                bbox: word.bbox,
                words: vec![word],
            });
        }
    }
    for row in &mut rows {
        row.words.sort_by(|a, b| a.bbox.x1.total_cmp(&b.bbox.x1));
    }
    rows
}

fn append_fragment(text: &mut String, fragment: &str) {
    let fragment = fragment.trim();
    let visible_ascii = |&byte: &u8| (33..=126).contains(&byte);
    if text.as_bytes().last().is_some_and(visible_ascii)
        && fragment.as_bytes().first().is_some_and(visible_ascii)
    {
        text.push(' ');
    }
    text.push_str(fragment);
}

#[cfg(test)]
mod tests {
    use super::{Band, find_band};

    #[test]
    fn matches_bands_by_priority_gap_and_center_distance() {
        let wide = Band {
            start: 0.0,
            end: 40.0,
        };
        let bands = [
            wide,
            Band {
                start: 50.0,
                end: 62.0,
            },
        ];
        for (point, expected) in [(44.0, 0), (44.5, 0), (45.0, 1)] {
            assert_eq!(find_band(&bands, point), Some(expected), "point {point}");
        }

        let thin = Band {
            start: 48.0,
            end: 52.0,
        };
        assert_eq!(find_band(&[wide, thin], 44.0), Some(1));

        let overlapping = Band {
            start: 32.0,
            end: 44.0,
        };
        assert_eq!(find_band(&[wide, overlapping], 36.0), Some(1));
    }
}
