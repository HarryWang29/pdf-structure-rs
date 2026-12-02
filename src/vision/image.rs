use serde::Serialize;

/// A rectangle with a top-left origin, in pixels or normalized page coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct BBox {
    /// Left edge.
    pub x1: f32,
    /// Top edge.
    pub y1: f32,
    /// Right edge.
    pub x2: f32,
    /// Bottom edge.
    pub y2: f32,
}

impl BBox {
    /// Construct a rectangle from its left, top, right and bottom edges.
    #[must_use]
    pub fn new(x1: f32, y1: f32, x2: f32, y2: f32) -> Self {
        Self { x1, y1, x2, y2 }
    }

    pub(crate) fn width(self) -> f32 {
        self.x2 - self.x1
    }

    pub(crate) fn height(self) -> f32 {
        self.y2 - self.y1
    }

    pub(crate) fn center(self) -> (f32, f32) {
        ((self.x1 + self.x2) * 0.5, (self.y1 + self.y2) * 0.5)
    }

    pub(crate) fn contains(self, (x, y): (f32, f32)) -> bool {
        x >= self.x1 && x <= self.x2 && y >= self.y1 && y <= self.y2
    }

    pub(crate) fn union(self, other: Self) -> Self {
        Self::new(
            self.x1.min(other.x1),
            self.y1.min(other.y1),
            self.x2.max(other.x2),
            self.y2.max(other.y2),
        )
    }

    pub(crate) fn expanded(self, x: f32, y: f32) -> Self {
        Self::new(self.x1 - x, self.y1 - y, self.x2 + x, self.y2 + y)
    }

    pub(crate) fn translated(self, x: f32, y: f32) -> Self {
        Self::new(self.x1 + x, self.y1 + y, self.x2 + x, self.y2 + y)
    }

    pub(crate) fn clipped(self, width: f32, height: f32) -> Self {
        Self::new(
            self.x1.clamp(0.0, width),
            self.y1.clamp(0.0, height),
            self.x2.clamp(0.0, width),
            self.y2.clamp(0.0, height),
        )
    }

    pub(crate) fn normalized(self, width: f32, height: f32) -> Self {
        let bbox = self.clipped(width, height);
        Self::new(
            bbox.x1 / width,
            bbox.y1 / height,
            bbox.x2 / width,
            bbox.y2 / height,
        )
    }

    pub(crate) fn iou(self, other: Self) -> f32 {
        let shared_width = self.x2.min(other.x2) - self.x1.max(other.x1);
        let shared_height = self.y2.min(other.y2) - self.y1.max(other.y1);
        if shared_width <= 0.0 || shared_height <= 0.0 {
            return 0.0;
        }
        let shared = shared_width * shared_height;
        shared / (self.width() * self.height() + other.width() * other.height() - shared)
    }
}

pub(crate) struct RgbImage {
    width: usize,
    height: usize,
    pixels: Vec<u8>,
}

impl RgbImage {
    pub(crate) fn new(width: usize, height: usize, pixels: Vec<u8>) -> Self {
        debug_assert!(width > 0 && height > 0 && pixels.len() == width * height * 3);
        Self {
            width,
            height,
            pixels,
        }
    }

    pub(crate) fn view(&self) -> RgbView<'_> {
        RgbView {
            width: self.width,
            height: self.height,
            stride: self.width * 3,
            pixels: &self.pixels,
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct RgbView<'image> {
    pub(crate) width: usize,
    pub(crate) height: usize,
    stride: usize,
    pixels: &'image [u8],
}

impl<'image> RgbView<'image> {
    pub(crate) fn crop(self, bbox: BBox) -> Option<(Self, (f32, f32))> {
        let bbox = bbox.clipped(self.width as f32, self.height as f32);
        let left = bbox.x1.floor() as usize;
        let top = bbox.y1.floor() as usize;
        let right = bbox.x2.ceil() as usize;
        let bottom = bbox.y2.ceil() as usize;
        if right <= left || bottom <= top {
            return None;
        }
        Some((
            Self {
                width: right - left,
                height: bottom - top,
                stride: self.stride,
                pixels: &self.pixels[top * self.stride + left * 3..],
            },
            (left as f32, top as f32),
        ))
    }

    pub(crate) fn resize_to_chw(
        self,
        [width, height]: [usize; 2],
        [canvas_w, canvas_h]: [usize; 2],
        transform: impl Fn([f32; 3]) -> [f32; 3],
    ) -> Vec<f32> {
        let plane_len = canvas_w * canvas_h;
        let mut tensor = vec![0.0; 3 * plane_len];
        let scale_x = self.width as f32 / width as f32;
        let scale_y = self.height as f32 / height as f32;
        for y in 0..height {
            let (top, bottom, dy) = sample_coordinates(y, scale_y, self.height);
            for x in 0..width {
                let (left, right, dx) = sample_coordinates(x, scale_x, self.width);
                let (tl, tr) = (top * self.stride + left * 3, top * self.stride + right * 3);
                let (bl, br) = (
                    bottom * self.stride + left * 3,
                    bottom * self.stride + right * 3,
                );
                let rgb = std::array::from_fn(|c| {
                    let upper = lerp(self.pixels[tl + c], self.pixels[tr + c], dx);
                    let lower = lerp(self.pixels[bl + c], self.pixels[br + c], dx);
                    upper + (lower - upper) * dy
                });
                for (channel, value) in transform(rgb).into_iter().enumerate() {
                    tensor[channel * plane_len + y * canvas_w + x] = value;
                }
            }
        }
        tensor
    }
}

fn sample_coordinates(index: usize, ratio: f32, length: usize) -> (usize, usize, f32) {
    let position = ((index as f32 + 0.5) * ratio - 0.5).clamp(0.0, (length - 1) as f32);
    let first = position as usize;
    (first, (first + 1).min(length - 1), position - first as f32)
}

fn lerp(left: u8, right: u8, t: f32) -> f32 {
    let left = f32::from(left);
    left + (f32::from(right) - left) * t
}

pub(super) fn imagenet(rgb: [f32; 3]) -> [f32; 3] {
    const MEAN: [f32; 3] = [0.485, 0.456, 0.406];
    const STD: [f32; 3] = [0.229, 0.224, 0.225];
    std::array::from_fn(|c| (rgb[c] / 255.0 - MEAN[c]) / STD[c])
}
