//! Parking footprints, perspective and excluded areas in reference-frame coordinates.
use serde::Deserialize;
use std::collections::BTreeMap;

pub type Rect = [f32; 4];
pub type Point = [f32; 2];
pub type Polygon = Vec<Point>;
#[derive(Deserialize)]
pub struct Row {
    span: Point,
    rear: Point,
    shift: Point,
    width: Point,
    needed: Point,
    spacing: Option<Point>,
    depth: Point,
    tolerance: f32,
}
impl Row {
    fn at(&self, pair: Point, x: f32) -> f32 {
        let t = ((x - self.span[0]) / (self.span[1] - self.span[0])).clamp(0., 1.);
        pair[0] + t * (pair[1] - pair[0])
    }
    pub fn contains(&self, b: Rect) -> bool {
        let x = (b[0] + b[2]) / 2.;
        (self.span[0]..=self.span[1]).contains(&x)
            && (b[3] - self.at(self.rear, x)).abs() < self.tolerance
    }
    fn intervals(&self, boxes: &[Rect]) -> Vec<Point> {
        let mut intervals: Vec<Point> = boxes
            .iter()
            .copied()
            .filter(|b| self.contains(*b))
            .map(|b| {
                let x = (b[0] + b[2]) / 2.;
                let shift = self.at(self.shift, x);
                let width = self.at(self.width, x).max(b[2] - b[0] - shift.abs());
                [x - (shift + width) / 2., x + (width - shift) / 2.]
            })
            .collect();
        intervals.extend(self.span.map(|x| [x, x]));
        intervals.sort_by(|a, b| a[0].total_cmp(&b[0]));
        intervals
    }

    // Require clearance even for a car 25% narrower than the configured minimum.
    // The full detector handles every borderline interval and row edge.
    pub fn clearly_full(&self, boxes: &[Rect]) -> bool {
        let intervals = self.intervals(boxes);
        let mut end = intervals[0][1];
        for &[start, next_end] in &intervals[1..] {
            if start - end >= 0.75 * self.at(self.needed, (end + start) / 2.) {
                return false;
            }
            end = end.max(next_end);
        }
        true
    }
    fn gaps(&self, boxes: &[Rect]) -> Vec<Polygon> {
        let intervals = self.intervals(boxes);
        let [lo, hi] = self.span;
        // Both bumpers must fit inside the visible row. Front corners are
        // shifted horizontally by perspective relative to the rear corners.
        let front_lo = lo + self.shift[0];
        let front_hi = hi + self.shift[1];
        let rear_at = |front| lo + (front - front_lo) * (hi - lo) / (front_hi - front_lo);
        // A single vehicle can use a tight opening. For a group, reserve the
        // spacing measured between parked cars on this camera's occupied row.
        let spacing = self.spacing.unwrap_or(self.needed);
        let slope = (spacing[1] - spacing[0]) / (hi - lo);
        let mut end = intervals[0][1];
        let mut gaps = Vec::new();
        for [start, next_end] in intervals.into_iter().skip(1) {
            let left = end.max(lo).max(rear_at(lo));
            let right = start.min(hi).min(rear_at(hi));
            end = end.max(next_end);
            let middle = (left + right) / 2.;
            if right - left < self.at(self.needed, middle) {
                continue;
            }
            // With linearly varying parking width, the width at the midpoint
            // equals the width at the left edge divided by (1 - slope / 2).
            let mut cursor = left;
            let mut centers = Vec::new();
            loop {
                let width = self.at(spacing, cursor) / (1. - slope / 2.);
                if width <= 0. || cursor + width > right {
                    break;
                }
                centers.push(cursor + width / 2.);
                cursor += width;
            }
            if centers.is_empty() {
                centers.push(middle);
                cursor = right;
            }
            // Spread remaining clearance across the row, centering a lone car.
            let stretch = (right - left) / (cursor - left);
            for center in centers {
                let x = left + (center - left) * stretch;
                let half_width = self.at(self.needed, x) / 2.;
                let rear = |x| [x, self.at(self.rear, x)];
                let front = |x| {
                    [
                        x + self.at(self.shift, x),
                        self.at(self.rear, x) - self.at(self.depth, x),
                    ]
                };
                gaps.push(vec![
                    rear(x - half_width),
                    front(x - half_width),
                    front(x + half_width),
                    rear(x + half_width),
                ]);
            }
        }
        gaps
    }
}
/// Intersection over union of axis-aligned detections.
/// ```
/// assert_eq!(parking::geometry::iou([0.,0.,4.,4.], [2.,0.,4.,4.]), 0.5);
/// ```
pub fn iou(a: Rect, b: Rect) -> f32 {
    let overlap =
        (a[2].min(b[2]) - a[0].max(b[0])).max(0.) * (a[3].min(b[3]) - a[1].max(b[1])).max(0.);
    overlap / ((a[2] - a[0]) * (a[3] - a[1]) + (b[2] - b[0]) * (b[3] - b[1]) - overlap).max(1.)
}
pub fn intersects(a: &Polygon, b: &Polygon) -> bool {
    for poly in [a, b] {
        for (p, q) in poly.iter().zip(poly.iter().cycle().skip(1)) {
            let axis = [p[1] - q[1], q[0] - p[0]];
            let interval = |pts: &Polygon| {
                pts.iter()
                    .map(|t| t[0] * axis[0] + t[1] * axis[1])
                    .fold([f32::INFINITY, f32::NEG_INFINITY], |[lo, hi], x| {
                        [lo.min(x), hi.max(x)]
                    })
            };
            let u = interval(a);
            let v = interval(b);
            if u[1] < v[0] || v[1] < u[0] {
                return false;
            }
        }
    }
    true
}
#[derive(Deserialize)]
struct PlaceRow {
    first: u16,
    centers: Vec<f32>,
}
#[derive(Deserialize)]
pub struct Calibration {
    #[serde(default)]
    pub detection_bands: BTreeMap<u8, [u32; 2]>,
    pub rows: BTreeMap<u8, Vec<Row>>,
    place_rows: BTreeMap<u8, Vec<PlaceRow>>,
    foreground_numbers: BTreeMap<u8, Vec<u16>>,
    pub anchors: BTreeMap<u8, Vec<[u32; 4]>>,
    pub foreground: BTreeMap<u8, Vec<Polygon>>,
    pub excluded: BTreeMap<u8, Vec<Polygon>>,
    pub edge_box: Rect,
    pub edge_patches: Vec<[u32; 4]>,
    samples: Vec<Vec<Point>>,
}
impl Calibration {
    pub fn load() -> Self {
        serde_json::from_str(include_str!("../calibration.json")).expect("built-in calibration")
    }
    pub fn covers(&self, b: Rect, index: usize) -> bool {
        let points = &self.samples[index];
        let width = (b[2] - b[0]).max(1.);
        let height = (b[3] - b[1]).max(1.);
        let count = points
            .iter()
            .filter(|[x, y]| {
                let u = (x - b[0]) / width;
                let v = (y - b[1]) / height;
                (0.0..=1.).contains(&u)
                    && (0.0..=1.).contains(&v)
                    && (index == 0 || (u - v).abs() <= 0.45)
            })
            .count();
        count * 2 >= points.len()
    }
    pub fn numbered_gaps(&self, ch: u8, boxes: &[Rect]) -> BTreeMap<u16, Polygon> {
        let mut places = BTreeMap::new();
        let Some(layout) = self.place_rows.get(&ch) else {
            return places;
        };
        let mut distances = BTreeMap::new();
        for gap in self.gaps(ch, boxes) {
            if let Some(i) = self
                .foreground
                .get(&ch)
                .and_then(|zones| zones.iter().position(|p| p == &gap))
            {
                places.insert(self.foreground_numbers[&ch][i], gap);
                continue;
            }
            // Use the rear corners to select the row, then the footprint center
            // to identify the physical position regardless of other vacancies.
            let rear_x = (gap[0][0] + gap[3][0]) / 2.;
            let x = gap.iter().map(|p| p[0]).sum::<f32>() / gap.len() as f32;
            let Some((_, ids)) = self.rows[&ch]
                .iter()
                .zip(layout)
                .find(|(row, _)| (row.span[0]..=row.span[1]).contains(&rear_x))
            else {
                continue;
            };
            if let Some((index, distance)) = ids
                .centers
                .iter()
                .enumerate()
                .map(|(i, center)| (i, (x - center).abs()))
                .min_by(|a, b| a.1.total_cmp(&b.1))
            {
                let id = ids.first + index as u16;
                if distances.get(&id).is_none_or(|&old| distance < old) {
                    distances.insert(id, distance);
                    places.insert(id, gap);
                }
            }
        }
        places
    }
    pub fn has_numbered_row(&self, ch: u8) -> bool {
        self.place_rows.contains_key(&ch)
    }
    pub fn gaps(&self, ch: u8, boxes: &[Rect]) -> Vec<Polygon> {
        let mut gaps: Vec<_> = self.rows[&ch].iter().flat_map(|r| r.gaps(boxes)).collect();
        if let Some(zones) = self.foreground.get(&ch) {
            gaps.extend(
                zones
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| !boxes.iter().any(|b| self.covers(*b, *i)))
                    .map(|(_, z)| z.clone()),
            );
        }
        if let Some(zones) = self.excluded.get(&ch) {
            gaps.retain(|g| !zones.iter().any(|z| intersects(g, z)))
        }
        gaps
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn foreground_and_exclusions() {
        let c = Calibration::load();
        let gaps = c.gaps(5, &[]);
        for z in &c.foreground[&5] {
            assert!(gaps.contains(z));
        }
        for z in &c.excluded[&5] {
            assert!(gaps.iter().all(|g| !intersects(g, z)));
        }
        assert!(c.covers(c.edge_box, 2));
        assert!(!c.covers(c.edge_box, 0));
    }
}
