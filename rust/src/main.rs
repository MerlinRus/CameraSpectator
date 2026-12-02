#![forbid(unsafe_code)]
//! Run the on-demand server or inspect saved reference images.
use anyhow::{bail, ensure, Context, Result};
use parking::{draw::annotate, vision::Engine};
use std::{
    io::{Read, Write},
    path::Path,
    time::Instant,
};

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        None | Some("serve") => parking::web::serve(),
        Some("health") => {
            let mut s = std::net::TcpStream::connect("127.0.0.1:8765")?;
            s.set_read_timeout(Some(std::time::Duration::from_secs(3)))?;
            s.write_all(b"GET /status HTTP/1.0\r\nHost: 127.0.0.1:8765\r\n\r\n")?;
            let mut head = [0; 12];
            s.read_exact(&mut head)?;
            ensure!(head.ends_with(b"200"));
            Ok(())
        }
        Some("inspect" | "bench") => {
            let start = Instant::now();
            let mut engine = Engine::load()?;
            let files: Vec<_> = if args[0] == "inspect" {
                ensure!(args.len() >= 3, "inspect CHANNEL INPUT [OUTPUT.jpg]");
                vec![(args[1].parse::<u8>()?, std::path::PathBuf::from(&args[2]))]
            } else {
                let mut paths = std::fs::read_dir(args.get(1).context("bench DIRECTORY")?)?
                    .map(|p| p.map(|d| d.path()))
                    .collect::<std::io::Result<Vec<_>>>()?;
                paths.sort();
                paths
                    .into_iter()
                    .map(|p| {
                        Ok((
                            p.file_stem()
                                .and_then(|v| v.to_str())
                                .context("filename")?
                                .split('-')
                                .next()
                                .unwrap()
                                .parse()?,
                            p,
                        ))
                    })
                    .collect::<Result<_>>()?
            };
            for (ch, path) in files {
                ensure!(engine.calibration.rows.contains_key(&ch), "Unknown channel");
                let mut frame = image::open(&path)?
                    .resize_exact(1920, 1080, image::imageops::FilterType::CatmullRom)
                    .to_rgb8();
                ensure!(engine.same_view(&frame, ch), "Ракурс не подтверждён: {ch}");
                let (boxes, _) = engine.detect(&frame, ch)?;
                let gaps = engine.calibration.numbered_gaps(ch, &boxes);
                println!(
                    "{}",
                    serde_json::json!({"file":path.file_name().unwrap().to_string_lossy(),"boxes":boxes,"gaps":gaps.values().collect::<Vec<_>>(),"place_numbers":gaps.keys().collect::<Vec<_>>()})
                );
                if args[0] == "inspect" {
                    if let Some(out) = args.get(3) {
                        ensure!(Path::new(out) != path, "Choose a distinct output file");
                        annotate(
                            &mut frame,
                            &boxes,
                            &gaps,
                            engine
                                .calibration
                                .excluded
                                .get(&ch)
                                .map(Vec::as_slice)
                                .unwrap_or_default(),
                        );
                        frame.save(out)?;
                    }
                }
            }
            println!("{}", serde_json::json!({"ms":start.elapsed().as_millis()}));
            Ok(())
        }
        _ => bail!("usage: parking [serve|health|inspect CHANNEL INPUT [OUTPUT]|bench DIRECTORY]"),
    }
}
