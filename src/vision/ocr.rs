use anyhow::{Context, Result, bail, ensure};
use ort::session::Session;
use ort::value::Tensor;

use crate::RecModel;
use crate::layout::Word;
use crate::models::{Cache, Network};
use crate::vision::image::{BBox, RgbView, imagenet};

const DET_LIMIT: usize = 1_600;
const DET_STRIDE: usize = 32;
const DET_THRESHOLD: f32 = 0.30;
const COMPONENT_SCORE: f32 = 0.55;
const REC_HEIGHT: usize = 48;
const REC_PADDED_WIDTH: usize = 320;
const REC_MIN_SCORE: f32 = 0.30;

#[derive(Default)]
pub(crate) struct OcrModels {
    detection: Option<Session>,
    recognition: Option<Session>,
    dictionary: Option<Dictionary>,
}

impl OcrModels {
    pub(crate) fn recognize(
        &mut self,
        image: RgbView<'_>,
        recognition: RecModel,
        cache: &Cache,
    ) -> Result<Vec<Word>> {
        let detection = cache.session(&mut self.detection, Network::TextDetection)?;
        let boxes = detect(detection, image).context("detecting text with PP-OCRv4")?;
        if boxes.is_empty() {
            return Ok(Vec::new());
        }

        let session =
            cache.session(&mut self.recognition, Network::TextRecognition(recognition))?;
        let dictionary = match &mut self.dictionary {
            Some(dictionary) => dictionary,
            slot @ None => slot.insert(Dictionary::new(cache.dictionary()?)),
        };
        let mut words = Vec::with_capacity(boxes.len());
        for bbox in boxes {
            let height = bbox.height();
            let Some((crop, _)) =
                image.crop(bbox.expanded((0.06 * height).max(2.0), (0.10 * height).max(2.0)))
            else {
                continue;
            };
            let (text, score) = recognize_line(session, crop, dictionary)
                .context("recognizing text with PP-OCRv5")?;
            if !text.is_empty() && score >= REC_MIN_SCORE {
                words.push(Word { bbox, text, score });
            }
        }
        Ok(words)
    }
}

struct Dictionary {
    text: String,
    offsets: Vec<usize>,
}

impl Dictionary {
    fn new(text: String) -> Self {
        let mut offsets = vec![0];
        offsets.extend(text.match_indices('\n').map(|(index, _)| index + 1));
        offsets.push(text.len() + 1);
        Self { text, offsets }
    }

    fn get(&self, index: usize) -> Option<&str> {
        let &end = self.offsets.get(index + 1)?;
        let entry = &self.text[self.offsets[index]..end - 1];
        Some(entry.trim_end_matches('\r'))
    }
}

fn detect(session: &mut Session, image: RgbView<'_>) -> Result<Vec<BBox>> {
    let scale = (DET_LIMIT as f32 / image.width.max(image.height) as f32).min(1.0);
    let align = |size: usize| {
        (size as f32 * scale / DET_STRIDE as f32).round().max(1.0) as usize * DET_STRIDE
    };
    let (width, height) = (align(image.width), align(image.height));
    let data = image.resize_to_chw([width, height], [width, height], |[r, g, b]| {
        imagenet([b, g, r])
    });
    let input = Tensor::from_array(([1, 3, height, width], data))?;
    let output = session.run(ort::inputs![input])?;
    ensure!(output.len() == 1, "expected one DBNet probability map");
    let (shape, probabilities) = output[0].try_extract_tensor::<f32>()?;
    let &[1, 1, map_height, map_width] = &shape[..] else {
        bail!("unexpected DBNet probability map dimensions: {shape:?}");
    };
    let (map_width, map_height) = (usize::try_from(map_width)?, usize::try_from(map_height)?);
    ensure!(
        map_width != 0 && map_height != 0,
        "empty DBNet probability map"
    );
    Ok(connected_boxes(
        probabilities,
        [map_width, map_height],
        [image.width as f32, image.height as f32],
    ))
}

fn connected_boxes(
    probabilities: &[f32],
    [width, height]: [usize; 2],
    [page_width, page_height]: [f32; 2],
) -> Vec<BBox> {
    let mut visited: Vec<bool> = probabilities
        .iter()
        .map(|&p| p <= DET_THRESHOLD || p.is_nan())
        .collect();
    let mut stack = Vec::new();
    let mut boxes = Vec::new();
    let (scale_x, scale_y) = (page_width / width as f32, page_height / height as f32);
    for seed in 0..probabilities.len() {
        if visited[seed] {
            continue;
        }
        visited[seed] = true;
        stack.push(seed);
        let (mut left, mut right) = (seed % width, seed % width);
        let (mut top, mut bottom) = (seed / width, seed / width);
        let mut area = 0;
        let mut score_sum = 0.0;
        while let Some(pixel) = stack.pop() {
            let (x, y) = (pixel % width, pixel / width);
            left = left.min(x);
            right = right.max(x);
            top = top.min(y);
            bottom = bottom.max(y);
            area += 1;
            score_sum += probabilities[pixel];
            for row in y.saturating_sub(1)..=(y + 1).min(height - 1) {
                for col in x.saturating_sub(1)..=(x + 1).min(width - 1) {
                    let neighbor = row * width + col;
                    if !visited[neighbor] {
                        visited[neighbor] = true;
                        stack.push(neighbor);
                    }
                }
            }
        }
        let (box_width, box_height) = (right + 1 - left, bottom + 1 - top);
        if box_width < 3 || box_height < 3 || score_sum / (area as f32) < COMPONENT_SCORE {
            continue;
        }
        let expansion = 1.6 * area as f32 / (2.0 * (box_width + box_height) as f32).max(1.0);
        let bbox = BBox::new(
            (left as f32 - expansion) * scale_x,
            (top as f32 - expansion) * scale_y,
            ((right + 1) as f32 + expansion) * scale_x,
            ((bottom + 1) as f32 + expansion) * scale_y,
        );
        boxes.push(bbox.clipped(page_width, page_height));
    }
    boxes.sort_unstable_by(|a, b| {
        (a.center().1 / 16.0)
            .round()
            .total_cmp(&(b.center().1 / 16.0).round())
            .then_with(|| a.x1.total_cmp(&b.x1))
    });
    boxes
}

fn recognize_line(
    session: &mut Session,
    image: RgbView<'_>,
    dictionary: &Dictionary,
) -> Result<(String, f32)> {
    let width = (image.width as f32 * REC_HEIGHT as f32 / image.height as f32)
        .ceil()
        .max(16.0) as usize;
    let padded_width = width.max(REC_PADDED_WIDTH);
    let data = image.resize_to_chw(
        [width, REC_HEIGHT],
        [padded_width, REC_HEIGHT],
        |[r, g, b]| [b, g, r].map(|value| (value / 255.0 - 0.5) / 0.5),
    );
    let input = Tensor::from_array(([1, 3, REC_HEIGHT, padded_width], data))?;
    let output = session.run(ort::inputs![input])?;
    ensure!(output.len() == 1, "expected one CTC sequence");
    let (shape, probabilities) = output[0].try_extract_tensor::<f32>()?;
    let &[1, _, vocabulary] = &shape[..] else {
        bail!("unexpected CTC dimensions: {shape:?}");
    };
    ensure!(vocabulary > 0, "empty CTC vocabulary");
    Ok(decode_ctc(
        probabilities,
        usize::try_from(vocabulary)?,
        dictionary,
    ))
}

fn decode_ctc(probabilities: &[f32], vocabulary: usize, dictionary: &Dictionary) -> (String, f32) {
    let mut text = String::new();
    let mut previous = 0;
    let mut selected = 0;
    let mut total_score = 0.0;
    // The exported Paddle recognizers include softmax in their CTC head.
    for step in probabilities.chunks_exact(vocabulary) {
        let mut index = 0;
        let mut score = f32::NEG_INFINITY;
        for (candidate, &probability) in step.iter().enumerate() {
            if probability > score {
                index = candidate;
                score = probability;
            }
        }
        if index != 0 && index != previous {
            text.push_str(dictionary.get(index - 1).unwrap_or(" "));
            total_score += score;
            selected += 1;
        }
        previous = index;
    }
    let trimmed = text.trim();
    let text = if trimmed.len() == text.len() {
        text
    } else {
        trimmed.to_owned()
    };
    (text, total_score / (selected.max(1) as f32))
}

#[cfg(test)]
mod tests {
    use super::{Dictionary, connected_boxes, decode_ctc};

    #[test]
    fn expands_eight_connected_component_and_rejects_noise() {
        let mut probabilities = vec![0.0; 12 * 12];
        for index in [39, 40, 51, 52, 65] {
            probabilities[index] = 0.9;
        }
        for index in [104, 105, 106, 116, 117, 118, 128, 129, 130] {
            probabilities[index] = 0.4;
        }
        probabilities[10] = 0.95;
        let boxes = connected_boxes(&probabilities, [12, 12], [24.0, 36.0]);
        assert_eq!(boxes.len(), 1);
        let bbox = boxes[0];
        assert!((bbox.x1 - (3.0 - 2.0 / 3.0) * 2.0).abs() < 0.001);
        assert!((bbox.y1 - (3.0 - 2.0 / 3.0) * 3.0).abs() < 0.001);
        assert!((bbox.x2 - (6.0 + 2.0 / 3.0) * 2.0).abs() < 0.001);
        assert!((bbox.y2 - (6.0 + 2.0 / 3.0) * 3.0).abs() < 0.001);
    }

    #[test]
    fn removes_blanks_and_collapses_only_adjacent_repeats() {
        let probabilities = [
            0.05, 0.9, 0.05, 0.1, 0.8, 0.1, 0.95, 0.03, 0.02, 0.1, 0.7, 0.2, 0.15, 0.05, 0.8,
        ];
        let (text, score) = decode_ctc(&probabilities, 3, &Dictionary::new("体\nA".into()));
        assert_eq!(text, "体体A");
        assert!((score - 0.8).abs() < 0.000_001);
    }

    #[test]
    fn decodes_entries_from_a_crlf_dictionary() {
        let dictionary = Dictionary::new("体\r\nA\r\n".into());
        let probabilities = [0.0, 1.0, 0.0, 0.0, 0.0, 1.0];
        let (text, _) = decode_ctc(&probabilities, 3, &dictionary);
        assert_eq!(text, "体A");
    }
}
