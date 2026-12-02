use anyhow::{Context, Result, ensure};
use ort::session::Session;
use ort::value::Tensor;

use crate::layout::{StructureClass, StructurePart, TableDetection};
use crate::models::{Cache, Network};
use crate::vision::image::{BBox, RgbView, imagenet};

const INPUT_EDGE: usize = 800;

#[derive(Default)]
pub(crate) struct TableModels {
    detection: Option<Session>,
    structure: Option<Session>,
}

impl TableModels {
    pub(crate) fn recognize(
        &mut self,
        image: RgbView<'_>,
        threshold: f32,
        cache: &Cache,
    ) -> Result<Vec<TableDetection>> {
        let detection = cache.session(&mut self.detection, Network::TableDetection)?;
        let mut candidates = forward(detection, image, threshold).context("detecting tables")?;
        candidates.retain(|d| d.class == 0 && d.bbox.width() > 40.0 && d.bbox.height() > 20.0);
        candidates.sort_unstable_by(|a, b| b.score.total_cmp(&a.score));
        let mut boxes: Vec<BBox> = Vec::new();
        for candidate in candidates {
            if boxes
                .iter()
                .all(|existing| existing.iou(candidate.bbox) <= 0.5)
            {
                boxes.push(candidate.bbox);
            }
        }
        boxes.sort_unstable_by(|a, b| a.y1.total_cmp(&b.y1).then_with(|| a.x1.total_cmp(&b.x1)));
        let mut tables = Vec::with_capacity(boxes.len());
        for bbox in boxes {
            let Some((crop, (x, y))) = image.crop(bbox.expanded(8.0, 8.0)) else {
                continue;
            };
            let structure = cache.session(&mut self.structure, Network::TableStructure)?;
            let parts = forward(structure, crop, threshold)
                .context("recognizing table structure")?
                .into_iter()
                .filter_map(|d| {
                    let class = match d.class {
                        1 => StructureClass::Column,
                        2 => StructureClass::Row,
                        3 => StructureClass::ColumnHeader,
                        4 => StructureClass::ProjectedRowHeader,
                        5 => StructureClass::Spanning,
                        _ => return None,
                    };
                    Some(StructurePart {
                        class,
                        bbox: d.bbox.translated(x, y),
                        score: d.score,
                    })
                })
                .collect();
            tables.push(TableDetection { bbox, parts });
        }
        Ok(tables)
    }
}

struct Prediction {
    class: usize,
    bbox: BBox,
    score: f32,
}

fn forward(session: &mut Session, image: RgbView<'_>, threshold: f32) -> Result<Vec<Prediction>> {
    let [width, height] = scaled_dimensions([image.width, image.height]);
    let pixels = image.resize_to_chw([width, height], [INPUT_EDGE, INPUT_EDGE], imagenet);
    let mut mask = vec![0_i64; INPUT_EDGE * INPUT_EDGE];
    for row in mask.chunks_exact_mut(INPUT_EDGE).take(height) {
        row[..width].fill(1);
    }
    let pixels = Tensor::from_array(([1, 3, INPUT_EDGE, INPUT_EDGE], pixels))?;
    let mask = Tensor::from_array(([1, INPUT_EDGE, INPUT_EDGE], mask))?;
    let output = session.run(ort::inputs! { "pixel_values" => pixels, "pixel_mask" => mask })?;
    let (logit_shape, logits) = output
        .get("logits")
        .context("table model is missing logits")?
        .try_extract_tensor::<f32>()?;
    let (box_shape, boxes) = output
        .get("pred_boxes")
        .context("table model is missing pred_boxes")?
        .try_extract_tensor::<f32>()?;
    let &[1, queries, classes] = &logit_shape[..] else {
        anyhow::bail!("unexpected table logits dimensions: {logit_shape:?}");
    };
    ensure!(
        classes > 1 && box_shape[..] == [1, queries, 4],
        "unexpected table prediction dimensions: {box_shape:?}"
    );
    Ok(postprocess(
        logits,
        boxes,
        usize::try_from(classes)?,
        [image.width as f32, image.height as f32],
        threshold,
    ))
}

fn scaled_dimensions([width, height]: [usize; 2]) -> [usize; 2] {
    let scale = INPUT_EDGE as f32 / width.max(height) as f32;
    [width, height].map(|edge| ((edge as f32 * scale).round() as usize).clamp(1, INPUT_EDGE))
}

fn postprocess(
    logits: &[f32],
    boxes: &[f32],
    classes: usize,
    [width, height]: [f32; 2],
    threshold: f32,
) -> Vec<Prediction> {
    let mut predictions = Vec::new();
    for (scores, coordinates) in logits.chunks_exact(classes).zip(boxes.chunks_exact(4)) {
        let [cx, cy, w, h] = [
            coordinates[0],
            coordinates[1],
            coordinates[2],
            coordinates[3],
        ];
        // TATR boxes are normalized to the valid image area, excluding the padded pixels.
        let bbox = BBox::new(
            (cx - w * 0.5) * width,
            (cy - h * 0.5) * height,
            (cx + w * 0.5) * width,
            (cy + h * 0.5) * height,
        )
        .clipped(width, height);
        if bbox.width() <= 0.0 || bbox.height() <= 0.0 {
            continue;
        }
        let max_logit = scores.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        let sum: f32 = scores.iter().map(|score| (score - max_logit).exp()).sum();
        for (class, &logit) in scores[..classes - 1].iter().enumerate() {
            let score = (logit - max_logit).exp() / sum;
            if score >= threshold {
                predictions.push(Prediction { class, bbox, score });
            }
        }
    }
    predictions
}

#[cfg(test)]
mod tests {
    use super::{postprocess, scaled_dimensions};

    #[test]
    fn scales_longest_edge_to_model_input_size() {
        assert_eq!(scaled_dimensions([400, 140]), [800, 280]);
        assert_eq!(scaled_dimensions([1_600, 1_200]), [800, 600]);
        assert_eq!(scaled_dimensions([1, 3_200]), [1, 800]);
    }

    #[test]
    fn excludes_no_object_and_scales_boxes_to_unpadded_image() {
        let predictions = postprocess(
            &[5.0, 0.0, -3.0, 0.0, 0.0, 5.0],
            &[0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 1.0, 1.0],
            3,
            [400.0, 200.0],
            0.5,
        );
        assert_eq!(predictions.len(), 1);
        let table = &predictions[0];
        assert_eq!(table.class, 0);
        assert_eq!(table.bbox, crate::BBox::new(100.0, 50.0, 300.0, 150.0));
    }
}
