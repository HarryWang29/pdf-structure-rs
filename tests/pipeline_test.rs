use std::fmt::Write as _;
use std::fs;

use pdf_structure_rs::format::{Block, Extraction, Page, PageTextSource, write_markdown};
use pdf_structure_rs::layout::{
    StructureClass, StructurePart, TableDetection, Word, assemble_page,
};
use pdf_structure_rs::{
    BBox, Coordinates, ExtractOptions, PageRange, PageRangeError, TableMode, TextSource, extract,
    info,
};

#[test]
fn page_ranges_resolve_unique_pages_in_document_order() -> anyhow::Result<()> {
    for (range, expected) in [
        ("1", vec![1]),
        ("1-3,5", vec![1, 2, 3, 5]),
        ("2-2", vec![2]),
        ("5, 2-3, 1-2", vec![1, 2, 3, 5]),
    ] {
        assert_eq!(range.parse::<PageRange>()?.resolve(5)?, expected, "{range}");
    }
    Ok(())
}

#[test]
fn page_ranges_reject_invalid_and_out_of_bounds_pages() -> anyhow::Result<()> {
    for range in ["0", "abc", "1-", "1-,2", "1-3-5", "1,,2"] {
        assert!(
            matches!(range.parse::<PageRange>(), Err(PageRangeError::Invalid(_))),
            "{range}"
        );
    }
    assert_eq!(
        "5-3".parse::<PageRange>(),
        Err(PageRangeError::Reversed(5, 3))
    );
    assert_eq!(
        "3-6".parse::<PageRange>()?.resolve(5),
        Err(PageRangeError::OutOfBounds {
            page: 6,
            total_pages: 5
        })
    );
    Ok(())
}

#[test]
fn markdown_labels_selected_pages_including_empty_pages() -> anyhow::Result<()> {
    let blocks = assemble_page(&[word("First page", 0.0, 0.0, 60.0, 10.0)], &[]);
    assert_eq!(
        markdown_pages(10, vec![page(1, blocks), page(10, Vec::new())])?,
        "## Page 1\n\nFirst page\n\n## Page 10\n"
    );
    Ok(())
}

#[test]
fn markdown_labels_single_page_selected_from_a_multi_page_document() -> anyhow::Result<()> {
    let blocks = assemble_page(&[word("Last page", 0.0, 0.0, 60.0, 10.0)], &[]);
    assert_eq!(
        markdown_pages(10, vec![page(10, blocks)])?,
        "## Page 10\n\nLast page\n"
    );
    Ok(())
}

#[test]
fn markdown_labels_multiple_pages_with_a_single_page_total() -> anyhow::Result<()> {
    let blocks = assemble_page(&[word("Second page", 0.0, 0.0, 60.0, 10.0)], &[]);
    assert_eq!(
        markdown_pages(1, vec![page(1, Vec::new()), page(2, blocks)])?,
        "## Page 1\n\n## Page 2\n\nSecond page\n"
    );
    Ok(())
}

#[test]
fn table_fills_missing_edge_row_deduplicates_bands_and_drops_empty_column() -> anyhow::Result<()> {
    let words = [
        word("Key|Label", 5.0, 5.0, 28.0, 8.0),
        word("Amount", 45.0, 5.0, 20.0, 8.0),
        word("温度", 5.0, 27.0, 18.0, 8.0),
        word("75", 45.0, 27.0, 12.0, 8.0),
    ];
    let detection = TableDetection {
        bbox: BBox::new(0.0, 0.0, 120.0, 40.0),
        parts: vec![
            part(StructureClass::Row, 0.0, 20.0, 120.0, 40.0),
            part(StructureClass::ProjectedRowHeader, 0.0, 21.0, 38.0, 39.0),
            part(StructureClass::Column, 0.0, 0.0, 40.0, 40.0),
            part(StructureClass::Column, 40.0, 0.0, 80.0, 40.0),
            part(StructureClass::Column, 80.0, 0.0, 120.0, 40.0),
            part(StructureClass::ColumnHeader, 0.0, 0.0, 120.0, 20.0),
        ],
    };
    let blocks = assemble_page(&words, &[detection]);
    let [Block::Table(table)] = blocks.as_slice() else {
        anyhow::bail!("expected one reconstructed table, got {blocks:?}");
    };
    let cells: Vec<Vec<_>> = table
        .cells
        .iter()
        .map(|row| {
            row.iter()
                .map(|slot| slot.as_ref().map(|cell| cell.text.as_str()))
                .collect()
        })
        .collect();
    assert_eq!(
        cells,
        [
            [Some("Key|Label"), Some("Amount")],
            [Some("温度"), Some("75")]
        ]
    );
    assert_eq!(
        markdown(blocks)?,
        "| Key\\|Label | Amount |\n| --- | --- |\n| 温度 | 75 |\n"
    );
    Ok(())
}

#[test]
fn table_drops_empty_rows_and_columns_before_merging_cells() -> anyhow::Result<()> {
    let words = [
        word("Description", 45.0, 25.0, 30.0, 8.0),
        word("Amount", 85.0, 25.0, 25.0, 8.0),
        word("75", 85.0, 65.0, 12.0, 8.0),
    ];
    let detection = TableDetection {
        bbox: BBox::new(0.0, 0.0, 120.0, 80.0),
        parts: vec![
            // Edge completion adds an empty row above the first detected row.
            part(StructureClass::Row, 0.0, 20.0, 120.0, 40.0),
            part(StructureClass::Row, 0.0, 40.0, 120.0, 60.0),
            part(StructureClass::Row, 0.0, 60.0, 120.0, 80.0),
            part(StructureClass::Column, 0.0, 0.0, 40.0, 80.0),
            part(StructureClass::Column, 40.0, 0.0, 80.0, 80.0),
            part(StructureClass::Column, 80.0, 0.0, 120.0, 80.0),
            part(StructureClass::Spanning, 0.0, 20.0, 80.0, 80.0),
        ],
    };
    let blocks = assemble_page(&words, &[detection]);
    let serialized = serde_json::to_value(&blocks)?;
    let merged = &serialized[0]["cells"][0][0];
    assert_eq!(merged["row_span"], 2);
    assert_eq!(merged["col_span"], 1);
    assert_eq!(
        merged["bbox"],
        serde_json::to_value(BBox::new(40.0, 20.0, 80.0, 80.0))?
    );
    assert_eq!(
        markdown(blocks)?,
        "| Description | Amount |\n| --- | --- |\n|  | 75 |\n"
    );
    Ok(())
}

#[test]
fn table_prefers_the_column_containing_the_word_center() -> anyhow::Result<()> {
    let words = [
        word("Wide", 288.0, 5.0, 20.0, 8.0),
        word("Narrow", 310.0, 5.0, 20.0, 8.0),
    ];
    let detection = TableDetection {
        bbox: BBox::new(0.0, 0.0, 340.0, 40.0),
        parts: vec![
            part(StructureClass::Row, 0.0, 0.0, 340.0, 40.0),
            part(StructureClass::Column, 0.0, 0.0, 300.0, 40.0),
            part(StructureClass::Column, 300.0, 0.0, 340.0, 40.0),
        ],
    };
    assert_eq!(
        markdown(assemble_page(&words, &[detection]))?,
        "| Wide | Narrow |\n| --- | --- |\n"
    );
    Ok(())
}

#[test]
fn table_assigns_words_within_the_row_edge_gap() -> anyhow::Result<()> {
    let words = [
        word("Within gap", 8.0, 48.0, 20.0, 8.0),
        word("Outside gap", 8.0, 62.0, 20.0, 8.0),
    ];
    let detection = TableDetection {
        // A large trailing gap keeps edge completion from adding a second row.
        bbox: BBox::new(0.0, 0.0, 100.0, 160.0),
        parts: vec![
            part(StructureClass::Row, 0.0, 0.0, 100.0, 40.0),
            part(StructureClass::Column, 0.0, 0.0, 100.0, 160.0),
        ],
    };
    assert_eq!(
        markdown(assemble_page(&words, &[detection]))?,
        "| Within gap |\n| --- |\n"
    );
    Ok(())
}

#[test]
fn spanning_cells_preserve_the_grid_in_json_and_markdown() -> anyhow::Result<()> {
    let words = [
        word("Merged heading", 22.0, 5.0, 40.0, 8.0),
        word("Left", 5.0, 27.0, 22.0, 8.0),
        word("Right", 45.0, 27.0, 25.0, 8.0),
    ];
    let detection = TableDetection {
        bbox: BBox::new(0.0, 0.0, 80.0, 40.0),
        parts: vec![
            part(StructureClass::Row, 0.0, 0.0, 80.0, 20.0),
            part(StructureClass::Row, 0.0, 20.0, 80.0, 40.0),
            part(StructureClass::Column, 0.0, 0.0, 40.0, 40.0),
            part(StructureClass::Column, 40.0, 0.0, 80.0, 40.0),
            part(StructureClass::Spanning, 0.0, 0.0, 80.0, 20.0),
        ],
    };
    let blocks = assemble_page(&words, &[detection]);
    let serialized = serde_json::to_value(&blocks)?;
    assert_eq!(serialized[0]["cells"][0][0]["text"], "Merged heading");
    assert_eq!(serialized[0]["cells"][0][0]["col_span"], 2);
    assert!(serialized[0]["cells"][0][1].is_null());
    assert_eq!(
        markdown(blocks)?,
        "| Merged heading |  |\n| --- | --- |\n| Left | Right |\n"
    );
    Ok(())
}

#[test]
fn layout_joins_text_segments_and_detects_headings_and_columns() -> anyhow::Result<()> {
    let words = [
        word("Report", 0.0, 0.0, 40.0, 17.0),
        word("体温", 0.0, 30.0, 20.0, 10.0),
        word("单", 22.0, 30.0, 10.0, 10.0),
        word("Total", 100.0, 30.0, 20.0, 10.0),
        word("75", 122.0, 30.0, 10.0, 10.0),
        word("- literal", 0.0, 47.0, 25.0, 10.0),
        word("1. literal", 0.0, 70.0, 30.0, 10.0),
    ];
    let blocks = assemble_page(&words, &[]);
    let heads: Vec<_> = blocks
        .iter()
        .filter_map(|block| {
            if let Block::Line(line) = block {
                line.heading_level
            } else {
                None
            }
        })
        .collect();
    assert_eq!(heads, [3]);
    assert_eq!(
        markdown(blocks)?,
        "### Report\n\n体温单  \nTotal 75  \n\\- literal\n\n1\\. literal\n"
    );
    Ok(())
}

#[test]
fn layout_orders_segments_by_visual_row_then_horizontal_position() -> anyhow::Result<()> {
    let words = [
        word("描述", 20.0, 100.5, 40.0, 14.0),
        word("单价", 400.0, 100.0, 40.0, 14.0),
    ];
    let blocks = assemble_page(&words, &[]);
    let [Block::Line(left), Block::Line(right)] = blocks.as_slice() else {
        anyhow::bail!("expected two line segments, got {blocks:?}");
    };
    assert_eq!(left.text, "描述");
    assert_eq!(right.text, "单价");
    assert_eq!(left.bbox, Some(BBox::new(20.0, 100.5, 60.0, 114.5)));
    assert_eq!(right.bbox, Some(BBox::new(400.0, 100.0, 440.0, 114.0)));
    assert_eq!(markdown(blocks)?, "描述  \n单价\n");
    Ok(())
}

#[test]
fn inspects_and_extracts_native_pdf_text_with_normalized_coordinates() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("native-text.pdf");
    fs::write(&path, sample_pdf()?)?;
    let inspected = info(&path)?;
    assert_eq!(inspected.total_pages, 1);
    let [page] = inspected.pages.as_slice() else {
        anyhow::bail!("expected one page, got {:?}", inspected.pages);
    };
    assert_eq!(
        (page.width_pt, page.height_pt, page.rotation),
        (300.0, 240.0, 0)
    );
    assert!(page.has_text_layer);
    assert_eq!(page.char_count, 31);

    let mut options = ExtractOptions {
        text_source: TextSource::Layer,
        tables: TableMode::Skip,
        ..ExtractOptions::default()
    };
    let extraction = extract(&path, &options)?;
    assert_eq!(extraction.pages[0].text_source, PageTextSource::Layer);
    let [Block::Line(first), Block::Line(second)] = extraction.pages[0].blocks.as_slice() else {
        anyhow::bail!("expected two lines, got {:?}", extraction.pages[0].blocks);
    };
    assert_eq!(first.text, "First sample line");
    assert_eq!(second.text, "Second sample line");
    let first_box = first
        .bbox
        .ok_or_else(|| anyhow::anyhow!("first line missing its box"))?;
    let second_box = second
        .bbox
        .ok_or_else(|| anyhow::anyhow!("second line missing its box"))?;
    for bbox in [first_box, second_box] {
        assert!(
            [bbox.x1, bbox.y1, bbox.x2, bbox.y2]
                .iter()
                .all(|x| (0.0..=1.0).contains(x))
        );
        assert!(bbox.x1 < bbox.x2 && bbox.y1 < bbox.y2);
    }
    assert!(first_box.y2 < second_box.y1);

    options.coordinates = Coordinates::Omit;
    let without = extract(&path, &options)?;
    let json = serde_json::to_value(&without)?;
    assert!(json["pages"][0]["blocks"][0].get("bbox").is_none());
    assert_eq!(
        markdown(
            extraction
                .pages
                .into_iter()
                .flat_map(|page| page.blocks)
                .collect()
        )?,
        markdown(
            without
                .pages
                .into_iter()
                .flat_map(|page| page.blocks)
                .collect()
        )?
    );
    Ok(())
}

#[test]
fn rejects_a_non_pdf_before_reading_pages() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let not_pdf = dir.path().join("wrong.pdf");
    fs::write(&not_pdf, b"not a PDF")?;
    let error = info(&not_pdf).expect_err("non-PDF must fail at the header check");
    assert!(error.to_string().contains("missing %PDF header"), "{error}");
    let error =
        extract(&not_pdf, &ExtractOptions::default()).expect_err("extract must reject the header");
    assert!(error.to_string().contains("missing %PDF header"), "{error}");
    Ok(())
}

#[test]
fn pdf_error_preserves_the_file_open_cause() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let error = info(dir.path().join("missing.pdf")).expect_err("missing PDF must fail to open");
    let cause = std::error::Error::source(&error)
        .and_then(|cause| cause.downcast_ref::<std::io::Error>())
        .expect("PDF error must expose the file open error");
    assert_eq!(cause.kind(), std::io::ErrorKind::NotFound);
    Ok(())
}

fn word(text: &str, x: f32, y: f32, w: f32, h: f32) -> Word {
    Word {
        bbox: BBox::new(x, y, x + w, y + h),
        text: text.to_owned(),
        score: 1.0,
    }
}

fn part(class: StructureClass, x1: f32, y1: f32, x2: f32, y2: f32) -> StructurePart {
    StructurePart {
        class,
        bbox: BBox::new(x1, y1, x2, y2),
        score: 0.9,
    }
}

fn markdown(blocks: Vec<Block>) -> anyhow::Result<String> {
    markdown_pages(1, vec![page(1, blocks)])
}

fn markdown_pages(total_pages: u16, pages: Vec<Page>) -> anyhow::Result<String> {
    let result = Extraction {
        file_name: "test.pdf".into(),
        total_pages,
        pages,
    };
    let mut rendered = Vec::new();
    write_markdown(&result, &mut rendered)?;
    Ok(String::from_utf8(rendered)?)
}

fn page(page: u16, blocks: Vec<Block>) -> Page {
    Page {
        page,
        width_pt: 300.0,
        height_pt: 240.0,
        rotation: 0,
        text_source: PageTextSource::Layer,
        blocks,
    }
}

fn sample_pdf() -> anyhow::Result<Vec<u8>> {
    let text =
        "BT\n/F1 12 Tf\n30 190 Td\n(First sample line) Tj\n0 -20 Td\n(Second sample line) Tj\nET\n";
    let stream = format!("<< /Length {} >>\nstream\n{text}endstream", text.len());
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 240] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>",
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
        &stream,
    ];
    let mut pdf = String::from("%PDF-1.4\n");
    let mut offsets = Vec::new();
    for (index, object) in objects.into_iter().enumerate() {
        offsets.push(pdf.len());
        writeln!(pdf, "{} 0 obj\n{object}\nendobj", index + 1)?;
    }
    let xref = pdf.len();
    let size = offsets.len() + 1;
    writeln!(pdf, "xref\n0 {size}\n0000000000 65535 f ")?;
    for offset in offsets {
        writeln!(pdf, "{offset:010} 00000 n ")?;
    }
    writeln!(
        pdf,
        "trailer\n<< /Size {size} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF"
    )?;
    Ok(pdf.into_bytes())
}
