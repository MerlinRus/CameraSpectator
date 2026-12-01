//! Landmark validation, native YOLOX inference and bounded reuse on stationary scenes.
use crate::geometry::{iou, Calibration, Rect};
use anyhow::{ensure, Result};
use image::{
    imageops::{self, FilterType},
    GrayImage, RgbImage,
};
use ort::{session::Session, value::TensorRef};
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

fn matches(frame: &RgbImage, regions: &[[u32; 4]], reference: &GrayImage, threshold: f64) -> bool {
    regions
        .iter()
        .enumerate()
        .filter(|(index, region)| {
            let [l, t, r, b] = **region;
            let part = imageops::crop_imm(frame, l, t, r - l, b - t).to_image();
            let gray = imageops::grayscale(&part);
            let sample = imageops::resize(&gray, 48, 24, FilterType::CatmullRom);
            let target = &reference.as_raw()[index * 1152..(index + 1) * 1152];
            let (mut x, mut y, mut xx, mut yy, mut xy) = (0., 0., 0., 0., 0.);
            for (&a, &b) in sample.as_raw().iter().zip(target) {
                let (a, b) = (a as f64, b as f64);
                x += a;
                y += b;
                xx += a * a;
                yy += b * b;
                xy += a * b;
            }
            let n = 1152.;
            (xy - x * y / n) > threshold * ((xx - x * x / n) * (yy - y * y / n)).max(1.).sqrt()
        })
        .count()
        >= 2
}
const SIDE: usize = 640;
const PLANE: usize = SIDE * SIDE;
struct Cache {
    signature: GrayImage,
    boxes: Vec<Rect>,
    time: Instant,
}
/// Compare local cells to the last frame actually analyzed. The timestamp is outside the parking rows.
fn stationary(a: &GrayImage, b: &GrayImage) -> bool {
    let (w, h) = (a.width() as usize, a.height() as usize);
    let (a, b) = (a.as_raw(), b.as_raw());
    for y in (0..h).step_by(4) {
        for x in (0..w).step_by(4) {
            if y + 4 <= 8 && x >= 168 {
                continue;
            }
            let mut diff = 0;
            let mut peak = 0;
            for row in y..(y + 4).min(h) {
                for col in x..(x + 4).min(w) {
                    let delta = a[row * w + col].abs_diff(b[row * w + col]) as u32;
                    diff += delta;
                    peak = peak.max(delta);
                }
            }
            if diff > 72 || peak > 22 {
                return false;
            }
        }
    }
    true
}
fn suppress(candidates: &mut [(f32, Rect)]) -> Vec<Rect> {
    candidates.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut boxes = Vec::new();
    for &(_, b) in candidates.iter() {
        if boxes.iter().all(|other| iou(b, *other) < 0.45) {
            boxes.push(b);
        }
    }
    boxes
}

pub struct Engine {
    pub calibration: Calibration,
    session: Session,
    dynamic_rows: bool,
    input: Vec<f32>,
    landmarks: HashMap<u8, Vec<GrayImage>>,
    edge: GrayImage,
    cache: HashMap<u8, Cache>,
}
impl Engine {
    pub fn load() -> Result<Self> {
        let calibration = Calibration::load();
        let mut landmarks = HashMap::new();
        for ch in calibration.rows.keys() {
            let mut views = vec![image::open(format!("landmarks-{ch}.png"))?.to_luma8()];
            let day = format!("landmarks-day-{ch}.png");
            if std::path::Path::new(&day).is_file() {
                views.push(image::open(day)?.to_luma8());
            }
            let height = calibration.anchors[ch].len() as u32 * 24;
            ensure!(
                views.iter().all(|view| view.dimensions() == (48, height)),
                "invalid landmark dimensions for channel {ch}"
            );
            landmarks.insert(*ch, views);
        }
        let edge = image::open("edge-car-5.png")?.to_luma8();
        let dynamic_rows = std::path::Path::new("yolox-rows.onnx").is_file();
        let session = Session::builder()?
            .with_intra_threads(1)?
            .with_inter_threads(1)?
            .commit_from_file(if dynamic_rows {
                "yolox-rows.onnx"
            } else {
                "yolox.onnx"
            })?;
        Ok(Self {
            calibration,
            session,
            dynamic_rows,
            input: vec![114.; PLANE * 3],
            landmarks,
            edge,
            cache: HashMap::new(),
        })
    }
    pub fn same_view(&self, frame: &RgbImage, ch: u8) -> bool {
        self.landmarks[&ch]
            .iter()
            .any(|view| matches(frame, &self.calibration.anchors[&ch], view, 0.75))
    }
    pub fn detect(&mut self, frame: &RgbImage, ch: u8) -> Result<(Vec<Rect>, bool)> {
        let (boxes, reused, _) = self.detect_for_check(frame, ch, false)?;
        Ok((boxes, reused))
    }

    pub fn detect_for_check(
        &mut self,
        frame: &RgbImage,
        ch: u8,
        allow_overview: bool,
    ) -> Result<(Vec<Rect>, bool, bool)> {
        let signature =
            imageops::grayscale(&imageops::resize(frame, 240, 135, FilterType::Triangle));
        if let Some(old) = self.cache.get(&ch) {
            if old.time.elapsed() < Duration::from_secs(90)
                && stationary(&signature, &old.signature)
            {
                return Ok((old.boxes.clone(), true, false));
            }
        }
        let (top, bottom) = match ch {
            8 => (130, 750),
            5 => (0, 1080),
            _ => (0, 1030),
        };
        let mut candidates = Vec::new();
        for (x0, x1) in [(0, 1920), (0, 1100), (820, 1920)] {
            let width = x1 - x0;
            let scale = SIDE as f64 / width as f64;
            let height = ((bottom - top) as f64 * scale) as u32;
            crate::resize::tile_input(
                frame,
                x0,
                top,
                width,
                bottom - top,
                height as usize,
                &mut self.input,
            );
            // Keep the original scale and feature-grid alignment. Discard only
            // rows outside the calibrated band plus one stride of context.
            let (first, last) = if self.dynamic_rows {
                self.calibration
                    .detection_bands
                    .get(&ch)
                    .map_or((0, SIDE), |&[lo, hi]| {
                        let feature =
                            |y: u32| ((y as f64 - top as f64) * scale / 32.).clamp(0., 20.);
                        (
                            ((feature(lo).floor() as usize).saturating_sub(1) * 32),
                            ((feature(hi).ceil() as usize + 1) * 32).min(SIDE),
                        )
                    })
            } else {
                (0, SIDE)
            };
            ensure!(last > first, "invalid parking band");
            let net_height = last - first;
            let plane = net_height * SIDE;
            for c in 0..3 {
                let src = c * PLANE + first * SIDE;
                self.input.copy_within(src..src + plane, c * plane);
            }
            let tensor = TensorRef::from_array_view((
                [1usize, 3, net_height, SIDE],
                &self.input[..3 * plane],
            ))?;
            let outputs = self.session.run(ort::inputs![tensor])?;
            let (_, preds) = outputs[0].try_extract_tensor::<f32>()?;
            ensure!(
                preds.len() == 8400 * net_height / SIDE * 85,
                "unexpected YOLOX output"
            );
            let mut rows = preds.chunks_exact(85);
            for stride in [8, 16, 32] {
                let n = SIDE / stride;
                for (i, p) in rows.by_ref().take(n * (net_height / stride)).enumerate() {
                    let score = p[4] * p[7].max(p[8]).max(p[10]).max(p[12]);
                    if score < if ch == 5 { 0.075 } else { 0.16 } {
                        continue;
                    }
                    let factor = stride as f32 / scale as f32;
                    let (cx, cy) = (
                        (p[0] + (i % n) as f32) * factor,
                        (p[1] + (i / n) as f32) * factor + first as f32 / scale as f32,
                    );
                    let (w, h) = (p[2].exp() * factor, p[3].exp() * factor);
                    let (left, right) = (cx - w / 2., cx + w / 2.);
                    if w <= 35.
                        || h <= 30.
                        || (x0 != 0 && left < 8.)
                        || (x1 < 1920 && right > width as f32 - 8.)
                    {
                        continue;
                    }
                    let b = [
                        (left + x0 as f32).clamp(0., 1919.),
                        (cy - h / 2. + top as f32).clamp(0., 1079.),
                        (right + x0 as f32).clamp(0., 1919.),
                        (cy + h / 2. + top as f32).clamp(0., 1079.),
                    ];
                    if (score >= 0.16 && self.calibration.rows[&ch].iter().any(|r| r.contains(b)))
                        || (ch == 5 && (0..3).any(|j| self.calibration.covers(b, j)))
                    {
                        candidates.push((score, b));
                    }
                }
            }
            if allow_overview && width == 1920 && !self.calibration.foreground.contains_key(&ch) {
                let mut strong: Vec<_> = candidates
                    .iter()
                    .copied()
                    .filter(|(s, _)| *s >= 0.65)
                    .collect();
                let boxes = suppress(&mut strong);
                if !boxes.is_empty()
                    && self.calibration.rows[&ch]
                        .iter()
                        .all(|row| row.clearly_full(&boxes))
                {
                    return Ok((boxes, false, true));
                }
            }
        }
        let mut boxes = suppress(&mut candidates);
        if ch == 5
            && !boxes.iter().any(|b| self.calibration.covers(*b, 2))
            && matches(frame, &self.calibration.edge_patches, &self.edge, 0.85)
        {
            boxes.push(self.calibration.edge_box);
        }
        boxes.sort_by(|a, b| a[0].total_cmp(&b[0]));
        self.cache.insert(
            ch,
            Cache {
                signature,
                boxes: boxes.clone(),
                time: Instant::now(),
            },
        );
        Ok((boxes, false, false))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn local_change_invalidates() {
        let a = GrayImage::new(240, 135);
        let mut b = a.clone();
        assert!(stationary(&a, &b));
        b.put_pixel(20, 65, image::Luma([50]));
        assert!(!stationary(&a, &b));
    }
}
