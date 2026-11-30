//! Bilinear RGB downsampling with a rounded intermediate row, matching the reference preprocessor.
use image::RgbImage;
struct Kernel {
    start: usize,
    weights: Vec<i32>,
}
fn kernels(src: usize, dst: usize) -> Vec<Kernel> {
    let scale = src as f64 / dst as f64;
    let support = scale.max(1.);
    (0..dst)
        .map(|pos| {
            let center = (pos as f64 + 0.5) * scale;
            let start = ((center - support + 0.5) as isize).max(0) as usize;
            let end = ((center + support + 0.5) as usize).min(src);
            let coeff: Vec<_> = (start..end)
                .map(|i| (1. - ((i as f64 + 0.5 - center) / support).abs()).max(0.))
                .collect();
            let sum: f64 = coeff.iter().sum();
            Kernel {
                start,
                weights: coeff
                    .iter()
                    .map(|w| (w / sum * 4194304. + 0.5) as i32)
                    .collect(),
            }
        })
        .collect()
}
fn rounded(v: i32) -> u8 {
    ((v + (1 << 21)) >> 22).clamp(0, 255) as u8
}
pub fn tile_input(
    frame: &RgbImage,
    left: u32,
    top: u32,
    width: u32,
    height: u32,
    rows: usize,
    output: &mut [f32],
) {
    const SIDE: usize = 640;
    const PLANE: usize = SIDE * SIDE;
    let horizontal = kernels(width as usize, SIDE);
    let vertical = kernels(height as usize, rows);
    let stride = SIDE * 3;
    let mut temp = vec![0u8; stride * height as usize];
    for (row, dst) in temp.chunks_exact_mut(stride).enumerate() {
        let offset = ((row + top as usize) * frame.width() as usize + left as usize) * 3;
        let src = &frame.as_raw()[offset..offset + width as usize * 3];
        for (k, pixel) in horizontal.iter().zip(dst.chunks_exact_mut(3)) {
            let mut rgb = [0; 3];
            for (&w, p) in k.weights.iter().zip(src[k.start * 3..].chunks_exact(3)) {
                for c in 0..3 {
                    rgb[c] += w * i32::from(p[c]);
                }
            }
            for c in 0..3 {
                pixel[c] = rounded(rgb[c]);
            }
        }
    }
    let mut acc = vec![0i32; stride];
    for (y, k) in vertical.iter().enumerate() {
        acc.fill(0);
        for (&w, row) in k
            .weights
            .iter()
            .zip(temp[k.start * stride..].chunks_exact(stride))
        {
            for (dst, &v) in acc.iter_mut().zip(row) {
                *dst += w * i32::from(v);
            }
        }
        for (x, p) in acc.chunks_exact(3).enumerate() {
            for c in 0..3 {
                output[c * PLANE + y * SIDE + x] = f32::from(rounded(p[c]));
            }
        }
    }
    for plane in output.chunks_exact_mut(PLANE) {
        plane[rows * SIDE..].fill(114.);
    }
}
