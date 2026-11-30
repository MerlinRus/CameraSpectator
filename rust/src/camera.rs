use anyhow::{bail, ensure, Context, Result};
use image::RgbImage;
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    io::{Read, Write},
    net::{SocketAddr, TcpStream},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

const LIMIT: usize = 8 << 20;
const MAGIC: &[u8] = &[0, 0, 1, 252];
#[derive(Deserialize, Clone)]
pub struct Config {
    pub host: String,
    pub port: u16,
    pub username: String,
    pub channels: Vec<u8>,
    pub mode: String,
}
pub struct Camera {
    addr: SocketAddr,
    control: TcpStream,
    session: u32,
    seq: u32,
    jpeg: bool,
}
pub struct Capture {
    data: Vec<u8>,
    codec: Option<&'static str>,
}

fn connect(addr: SocketAddr) -> Result<TcpStream> {
    let sock = TcpStream::connect_timeout(&addr, Duration::from_secs(8))?;
    sock.set_nodelay(true)?;
    sock.set_write_timeout(Some(Duration::from_secs(5)))?;
    Ok(sock)
}
fn send(sock: &mut TcpStream, session: u32, seq: u32, code: u16, body: Value) -> Result<()> {
    let mut bytes = serde_json::to_vec(&body)?;
    bytes.extend_from_slice(b"\n\0");
    let mut head = [0u8; 20];
    head[0] = 255;
    head[4..8].copy_from_slice(&session.to_le_bytes());
    head[8..12].copy_from_slice(&seq.to_le_bytes());
    head[14..16].copy_from_slice(&code.to_le_bytes());
    head[16..20].copy_from_slice(&(bytes.len() as u32).to_le_bytes());
    sock.write_all(&head)?;
    sock.write_all(&bytes)?;
    Ok(())
}
fn read(sock: &mut TcpStream, mut buf: &mut [u8], end: Instant) -> Result<()> {
    while !buf.is_empty() {
        let timeout = end
            .checked_duration_since(Instant::now())
            .context("Тайм-аут регистратора")?;
        sock.set_read_timeout(Some(timeout.max(Duration::from_millis(1))))?;
        let n = sock.read(buf)?;
        ensure!(n > 0, "Регистратор закрыл соединение");
        buf = &mut buf[n..];
    }
    Ok(())
}
fn packet(sock: &mut TcpStream, code: u16, end: Instant, limit: usize) -> Result<Vec<u8>> {
    let mut h = [0; 20];
    read(sock, &mut h, end)?;
    let len = u32::from_le_bytes(h[16..20].try_into()?) as usize;
    ensure!(
        h[0] == 255 && u16::from_le_bytes(h[14..16].try_into()?) == code && len > 0 && len <= limit,
        "Некорректный пакет регистратора"
    );
    let mut data = vec![0; len];
    read(sock, &mut data, end)?;
    Ok(data)
}
fn reply(sock: &mut TcpStream, code: u16, end: Instant) -> Result<Value> {
    let data = packet(sock, code, end, 65536)?;
    Ok(serde_json::from_str(
        std::str::from_utf8(&data)?.trim_end_matches(['\n', '\0', '\r']),
    )?)
}
fn confirm(sock: &mut TcpStream, code: u16, end: Instant) -> Result<()> {
    let r = reply(sock, code, end)?;
    ensure!(
        matches!(r["Ret"].as_u64(), Some(100 | 150 | 515)),
        "Просмотр отклонён ({})",
        r["Ret"]
    );
    Ok(())
}
impl Camera {
    pub fn login(cfg: &Config, password: &str) -> Result<Self> {
        let addr = SocketAddr::new(cfg.host.parse()?, cfg.port);
        let mut control = connect(addr)?;
        let digest = md5::compute(password);
        let abc = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
        let hash: String = digest
            .chunks_exact(2)
            .map(|p| abc[(p[0] as usize + p[1] as usize) % 62] as char)
            .collect();
        send(
            &mut control,
            0,
            0,
            1000,
            json!({"UserName":cfg.username,"PassWord":hash,"EncryptType":"MD5","LoginType":"DVRIP-Web"}),
        )?;
        let r = reply(&mut control, 1001, Instant::now() + Duration::from_secs(10))?;
        ensure!(
            matches!(r["Ret"].as_u64(), Some(100 | 515)),
            "Регистратор отклонил вход"
        );
        let session = u32::from_str_radix(
            r["SessionID"]
                .as_str()
                .context("SessionID")?
                .trim_start_matches("0x"),
            16,
        )?;
        Ok(Self {
            addr,
            control,
            session,
            seq: 0,
            jpeg: cfg.mode == "jpeg",
        })
    }
    pub fn capture(&mut self, ch: u8) -> Result<Capture> {
        self.seq += 2;
        let id = format!("0x{:08X}", self.session);
        let end = Instant::now() + Duration::from_secs(15);
        if self.jpeg {
            send(
                &mut self.control,
                self.session,
                self.seq,
                1560,
                json!({"Name":"OPSNAP","SessionID":id,"OPSNAP":{"Channel":ch}}),
            )?;
            let mut data = Vec::new();
            while data.len() < LIMIT {
                let mut chunk = packet(&mut self.control, 1561, end, LIMIT - data.len())?;
                if data.is_empty() && chunk.starts_with(&[0, 0, 1, 254]) {
                    ensure!(chunk.len() >= 16);
                    chunk.drain(..16);
                }
                data.extend(chunk);
                if data.ends_with(&[255, 217]) {
                    return Ok(Capture { data, codec: None });
                }
            }
            bail!("Слишком большой JPEG")
        }
        let msg = |action: &str| json!({"Name":"OPMonitor","SessionID":id,"OPMonitor":{"Action":action,"Parameter":{"Channel":ch,"CombinMode":"NONE","StreamType":"Main","TransMode":"TCP"}}});
        let mut stream = connect(self.addr)?;
        send(&mut stream, self.session, 0, 1413, msg("Claim"))?;
        stream.set_read_timeout(Some(Duration::from_millis(600)))?;
        let mut peek = [0; 1];
        let early = match stream.peek(&mut peek) {
            Ok(_) => true,
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                false
            }
            Err(e) => return Err(e.into()),
        };
        if early {
            confirm(&mut stream, 1414, end)?;
        }
        send(
            &mut self.control,
            self.session,
            self.seq,
            1410,
            msg("Start"),
        )?;
        confirm(&mut self.control, 1411, end)?;
        let captured = (|| -> Result<Capture> {
            if !early {
                confirm(&mut stream, 1414, end)?;
            }
            let mut bytes = Vec::new();
            let mut scan = 0;
            let mut key = None;
            loop {
                bytes.extend(packet(&mut stream, 1412, end, LIMIT - bytes.len())?);
                if key.is_none() {
                    key = bytes[scan..]
                        .windows(4)
                        .position(|w| w == MAGIC)
                        .map(|i| scan + i);
                    scan = bytes.len().saturating_sub(3);
                }
                if let Some(start) = key {
                    if bytes.len() >= start + 16 {
                        let size =
                            u32::from_le_bytes(bytes[start + 12..start + 16].try_into()?) as usize;
                        ensure!(size > 0 && size <= LIMIT);
                        if bytes.len() >= start + 16 + size {
                            let codec = match bytes[start + 4] {
                                1 => "m4v",
                                2 => "h264",
                                3 => "hevc",
                                _ => bail!("Неизвестный кодек"),
                            };
                            return Ok(Capture {
                                data: bytes[start + 16..start + 16 + size].to_vec(),
                                codec: Some(codec),
                            });
                        }
                    }
                }
            }
        })();
        send(
            &mut self.control,
            self.session,
            self.seq + 1,
            1410,
            msg("Stop"),
        )?;
        confirm(
            &mut self.control,
            1411,
            Instant::now() + Duration::from_secs(6),
        )?;
        captured
    }
}
impl Capture {
    pub fn decode(self) -> Result<RgbImage> {
        let Some(codec) = self.codec else {
            let (w, h) = image::io::Reader::with_format(
                std::io::Cursor::new(&self.data),
                image::ImageFormat::Jpeg,
            )
            .into_dimensions()?;
            ensure!(
                w >= 320 && h >= 180 && u64::from(w) * u64::from(h) <= 20_000_000,
                "Неподходящее разрешение"
            );
            return Ok(
                image::load_from_memory_with_format(&self.data, image::ImageFormat::Jpeg)?
                    .resize_exact(1920, 1080, image::imageops::FilterType::Triangle)
                    .to_rgb8(),
            );
        };
        let mut child = Command::new("ffmpeg")
            .args([
                "-nostdin",
                "-v",
                "error",
                "-max_pixels",
                "20000000",
                "-threads",
                "1",
                "-f",
                codec,
                "-i",
                "pipe:0",
                "-frames:v",
                "1",
                "-vf",
                "scale=1920:1080:flags=bilinear",
                "-filter_threads",
                "1",
                "-threads",
                "1",
                "-pix_fmt",
                "rgb24",
                "-f",
                "rawvideo",
                "pipe:1",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let mut input = child.stdin.take().context("decoder input")?;
        let writer = std::thread::spawn(move || input.write_all(&self.data));
        let output = child.wait_with_output()?;
        writer
            .join()
            .map_err(|_| anyhow::anyhow!("decoder input"))??;
        ensure!(
            output.status.success() && output.stdout.len() == 1920 * 1080 * 3,
            "Не удалось декодировать кадр"
        );
        RgbImage::from_raw(1920, 1080, output.stdout).context("decoder output")
    }
}
