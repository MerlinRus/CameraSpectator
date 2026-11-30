//! Derive private landmark reference patches from a full camera frame.
use anyhow::{ensure, Context, Result};
use image::{imageops, GrayImage, RgbImage};
use parking::geometry::Calibration;
use std::path::Path;

fn patches(frame: &RgbImage, areas: &[[u32; 4]]) -> GrayImage {
    let mut result = GrayImage::new(48, 24 * areas.len() as u32);
    for (i, &[x, y, r, b]) in areas.iter().enumerate() {
        let crop = imageops::crop_imm(frame, x, y, r - x, b - y).to_image();
        let gray = imageops::grayscale(&crop);
        let patch = imageops::resize(&gray, 48, 24, imageops::FilterType::CatmullRom);
        imageops::replace(&mut result, &patch, 0, (i * 24) as i64);
    }
    result
}

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    ensure!(args.len() == 3, "landmarks CHANNEL IMAGE OUTPUT_DIRECTORY");
    let channel: u8 = args[0].parse()?;
    let cal = Calibration::load();
    let regions = cal.anchors.get(&channel).context("unknown channel")?;
    let frame = image::open(&args[1])?
        .resize_exact(1920, 1080, imageops::FilterType::CatmullRom)
        .to_rgb8();
    let dir = Path::new(&args[2]);
    std::fs::create_dir_all(dir)?;
    let output = dir.join(format!("landmarks-{channel}.png"));
    let edge_output = dir.join("edge-car-5.png");
    ensure!(
        !output.exists() && (channel != 5 || !edge_output.exists()),
        "choose a new output directory"
    );
    patches(&frame, regions).save(output)?;
    if channel == 5 {
        patches(&frame, &cal.edge_patches).save(edge_output)?;
    }
    Ok(())
}
