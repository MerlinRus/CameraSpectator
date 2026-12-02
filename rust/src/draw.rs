//! Camera overlays in the calibrated pixel coordinate system.
use crate::geometry::{Point, Polygon, Rect};
use image::{Rgb, RgbImage};
fn line(frame: &mut RgbImage, a: Point, b: Point, color: [u8; 3], radius: i32) {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let steps = dx.abs().max(dy.abs()).ceil().max(1.) as i32;
    for i in 0..=steps {
        let t = i as f32 / steps as f32;
        let x = (a[0] + t * dx).round() as i32;
        let y = (a[1] + t * dy).round() as i32;
        for yy in (y - radius).max(0)..=(y + radius).min(frame.height() as i32 - 1) {
            for xx in (x - radius).max(0)..=(x + radius).min(frame.width() as i32 - 1) {
                frame.put_pixel(xx as u32, yy as u32, Rgb(color));
            }
        }
    }
}
pub fn annotate(
    frame: &mut RgbImage,
    boxes: &[Rect],
    gaps: &std::collections::BTreeMap<u16, Polygon>,
    excluded: &[Polygon],
) {
    for z in excluded {
        line(frame, z[0], z[2], [70, 137, 255], 3);
        line(frame, z[1], z[3], [70, 137, 255], 3);
    }
    for &[l, t, r, b] in boxes {
        let points = [[l, t], [r, t], [r, b], [l, b]];
        for i in 0..4 {
            line(frame, points[i], points[(i + 1) % 4], [255, 56, 56], 2);
        }
    }
    const DIGITS: [[u8; 5]; 10] = [
        [7, 5, 5, 5, 7],
        [2, 6, 2, 2, 7],
        [7, 1, 7, 4, 7],
        [7, 1, 7, 1, 7],
        [5, 5, 7, 1, 1],
        [7, 4, 7, 1, 7],
        [7, 4, 7, 5, 7],
        [7, 1, 1, 1, 1],
        [7, 5, 7, 5, 7],
        [7, 5, 7, 1, 7],
    ];
    for (id, p) in gaps {
        let green = [38, 250, 85];
        for (a, b) in p.iter().zip(p.iter().cycle().skip(1)) {
            line(frame, *a, *b, green, 3);
        }
        let text = id.to_string();
        let x = p.iter().map(|q| q[0]).sum::<f32>() / p.len() as f32 - (text.len() * 12) as f32;
        let y = p.iter().map(|q| q[1]).sum::<f32>() / p.len() as f32 - 15.;
        for (j, d) in text.bytes().enumerate() {
            for (r, row) in DIGITS[(d - b'0') as usize].iter().enumerate() {
                for c in 0..3 {
                    let at = [x + (j * 24 + c * 6) as f32, y + (r * 6) as f32];
                    line(
                        frame,
                        at,
                        at,
                        if row & (4 >> c) != 0 {
                            green
                        } else {
                            [0, 0, 0]
                        },
                        3,
                    );
                }
            }
        }
    }
}
