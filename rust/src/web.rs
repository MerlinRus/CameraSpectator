//! On-demand HTTP service. Only a camera check owns the detector and recorder session.
use crate::{
    camera::{Camera, Capture, Config},
    draw::annotate,
    vision::Engine,
};
use anyhow::{ensure, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use image::codecs::jpeg::JpegEncoder;
use serde_json::{json, Value};
use std::{
    io::Read,
    sync::{mpsc, Arc, Mutex},
    time::{Instant, SystemTime, UNIX_EPOCH},
};
use tiny_http::{Header, Method, Request, Response, Server};

#[derive(Default)]
struct Progress {
    id: String,
    done: usize,
    total: usize,
    photos: Vec<String>,
}
struct App {
    config: Config,
    engines: Mutex<Vec<Engine>>,
    password: Mutex<String>,
    status: Mutex<Value>,
    progress: Mutex<Progress>,
    token: String,
    page: String,
}
struct Reply(u16, &'static str, String);
fn plain(code: u16, s: impl Into<String>) -> Reply {
    Reply(code, "text/plain", s.into())
}
fn camera_label(ch: u8) -> String {
    if (5..=9).contains(&ch) {
        format!("Камера {}", ch + 1)
    } else {
        format!("Доп. ракурс · канал {ch}")
    }
}
fn clock() -> String {
    let t = (SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
        + 10800)
        % 86400;
    format!("{:02}:{:02}:{:02} МСК", t / 3600, t / 60 % 60, t % 60)
}
#[derive(Default)]
struct FrameResult {
    checked: Option<Value>,
    photo: Option<String>,
    failed: Option<&'static str>,
    reused: bool,
    overview: bool,
    numbers: Vec<u16>,
}

fn analyze(
    engine: &mut Engine,
    ch: u8,
    taken: String,
    capture: Result<Capture>,
    all: bool,
) -> Result<FrameResult> {
    let mut result = FrameResult::default();
    let mut frame = capture?.decode()?;
    let label = if engine.same_view(&frame, ch) {
        let (boxes, reused, overview) = engine.detect_for_check(&frame, ch, !all)?;
        let gaps = engine.calibration.numbered_gaps(ch, &boxes);
        result.numbers.extend(gaps.keys().copied());
        result.reused = reused;
        result.overview = overview;
        result.checked = Some(
            json!({"time":taken,"cars":if overview{None}else{Some(boxes.len())},
            "gaps":gaps.len(),"place_numbers":gaps.keys().collect::<Vec<_>>(),"overview_only":overview}),
        );
        if !all && gaps.is_empty() {
            return Ok(result);
        }
        let excluded = if all {
            engine
                .calibration
                .excluded
                .get(&ch)
                .map(Vec::as_slice)
                .unwrap_or_default()
        } else {
            &[]
        };
        annotate(&mut frame, &boxes, &gaps, excluded);
        if !engine.calibration.has_numbered_row(ch) {
            "обзор въезда".to_owned()
        } else if gaps.is_empty() {
            format!("машин: {}, возможных мест: 0", boxes.len())
        } else {
            let ids = gaps
                .keys()
                .map(|id| format!("№{id}"))
                .collect::<Vec<_>>()
                .join(", ");
            format!("Возможные места: {ids}")
        }
    } else {
        result.failed = Some("не совпали ориентиры");
        if !all {
            return Ok(result);
        }
        "ракурс не подтверждён, кадр без разметки".into()
    };
    let preview = image::imageops::resize(&frame, 1280, 720, image::imageops::FilterType::Triangle);
    let mut bytes = Vec::new();
    JpegEncoder::new_with_quality(&mut bytes, 82).encode_image(&preview)?;
    result.photo=Some(format!("<figure><figcaption>{} · {taken} · {label}</figcaption><img alt=\"Свежий снимок парковки\" src=\"data:image/jpeg;base64,{}\"></figure>",camera_label(ch), STANDARD.encode(bytes)));
    Ok(result)
}

fn run(
    engines: &mut [Engine],
    cfg: &Config,
    password: &str,
    all: bool,
    progress: &Mutex<Progress>,
) -> Result<(Reply, Value)> {
    let now = Instant::now();
    let mut camera = Camera::login(cfg, password)?;
    let mut checked = serde_json::Map::new();
    let mut failed = serde_json::Map::new();
    let mut photos = Vec::new();
    let mut numbers = std::collections::BTreeSet::new();
    let mut reused = 0;
    let mut overviews = 0;
    let mut pending = std::collections::BTreeMap::new();
    let mut next = 0;
    std::thread::scope(|scope| {
        let (results, completed) = mpsc::channel();
        let mut inputs = Vec::new();
        for engine in engines {
            let (tx, rx) = mpsc::sync_channel(2);
            inputs.push(tx);
            let results = results.clone();
            scope.spawn(move || {
                for (index, ch, taken, capture) in rx {
                    let frame = analyze(engine, ch, taken, capture, all).unwrap_or_else(|err| {
                        let reason = if err.to_string().starts_with("Просмотр отклонён")
                        {
                            "просмотр отклонён"
                        } else {
                            "не удалось получить или обработать кадр"
                        };
                        FrameResult {
                            failed: Some(reason),
                            ..Default::default()
                        }
                    });
                    if results.send((index, (ch, frame))).is_err() {
                        break;
                    }
                }
            });
        }
        drop(results);
        scope.spawn(move || {
            let mut closed = false;
            for (index, &ch) in cfg.channels.iter().enumerate() {
                let capture = if closed {
                    Err(anyhow::anyhow!("Соединение прервано"))
                } else {
                    camera.capture(ch)
                };
                if let Err(e) = &capture {
                    closed = !e.to_string().starts_with("Просмотр отклонён");
                }
                // Stable assignment keeps each channel's validated cache on the same worker.
                if inputs[index % inputs.len()]
                    .send((index, ch, clock(), capture))
                    .is_err()
                {
                    break;
                }
            }
        });
        for (index, frame) in completed {
            pending.insert(index, frame);
            while let Some((ch, frame)) = pending.remove(&next) {
                next += 1;
                if let Some(value) = frame.checked {
                    checked.insert(ch.to_string(), value);
                }
                if let Some(reason) = frame.failed {
                    failed.insert(ch.to_string(), json!(reason));
                }
                numbers.extend(frame.numbers);
                reused += usize::from(frame.reused);
                overviews += usize::from(frame.overview);
                let mut view = progress.lock().unwrap();
                view.done += 1;
                if let Some(photo) = frame.photo {
                    if !view.id.is_empty() {
                        view.photos.push(photo.clone());
                    }
                    photos.push(photo);
                }
            }
        }
    });
    ensure!(next == cfg.channels.len(), "incomplete camera check");
    let warning = if failed.is_empty() {
        String::new()
    } else {
        format!(
            "Не удалось проверить: {}",
            cfg.channels
                .iter()
                .filter_map(|ch| failed
                    .get(&ch.to_string())
                    .and_then(Value::as_str)
                    .map(|why| format!("{} ({why})", camera_label(*ch))))
                .collect::<Vec<_>>()
                .join(", ")
        )
    };
    let reply = if photos.is_empty() {
        if failed.is_empty() {
            plain(200, "Свободных мест нет")
        } else {
            plain(503, warning)
        }
    } else {
        let ids = numbers
            .iter()
            .map(|id| format!("№{id}"))
            .collect::<Vec<_>>()
            .join(", ");
        let mut lines = Vec::new();
        if !ids.is_empty() {
            lines.push(format!("Возможные свободные места: {ids}"));
        }
        if !warning.is_empty() {
            lines.push(warning);
        }
        let header = if lines.is_empty() {
            String::new()
        } else {
            format!("<p>{}</p>", lines.join(". "))
        };
        Reply(200, "text/html", format!("{header}{}", photos.concat()))
    };
    Ok((
        reply,
        json!({"state":if failed.is_empty(){"ok"}else{"partial"},"checked":checked,"place_numbers":numbers,"failed":failed,"photos":photos.len(),"reused":reused,"overview_only":overviews,"elapsed_ms":now.elapsed().as_millis()}),
    ))
}
impl App {
    fn handle(&self, req: &mut Request) -> Reply {
        let header = |name: &str| {
            req.headers()
                .iter()
                .find(|h| h.field.as_str().as_str().eq_ignore_ascii_case(name))
                .map(|h| h.value.as_str())
        };
        if !matches!(header("Host"), Some("localhost:8765" | "127.0.0.1:8765")) {
            return plain(403, "Только локальный доступ.");
        }
        if req.method() == &Method::Get && req.url().starts_with("/progress?") {
            if header("X-Parking-Token") != Some(&self.token) {
                return plain(403, "Обновите страницу.");
            }
            let args: std::collections::HashMap<_, _> =
                form_urlencoded::parse(&req.url().as_bytes()["/progress?".len()..]).collect();
            let view = self.progress.lock().unwrap();
            if view.id.is_empty() || args.get("id").map(|v| v.as_ref()) != Some(view.id.as_str()) {
                return plain(404, "");
            }
            let after = args.get("after").and_then(|v| v.parse().ok()).unwrap_or(0);
            return Reply(200,"application/json",json!({"done":view.done,"total":view.total,"photos":view.photos.get(after..).unwrap_or_default()}).to_string());
        }
        if req.method() == &Method::Get {
            return match req.url() {
                "/" => Reply(
                    200,
                    "text/html",
                    self.page.replace("TOKEN_VALUE", &self.token).replace(
                        "PASSWORD_REQUIRED",
                        if self.password.lock().unwrap().is_empty() {
                            "required"
                        } else {
                            ""
                        },
                    ),
                ),
                "/status" => Reply(
                    200,
                    "application/json",
                    self.status.lock().unwrap().to_string(),
                ),
                _ => plain(404, ""),
            };
        }
        if req.method() != &Method::Post
            || req.url() != "/check"
            || header("X-Parking-Token") != Some(&self.token)
        {
            return plain(403, "Обновите страницу.");
        }
        let Ok(mut engine) = self.engines.try_lock() else {
            return plain(409, "Предыдущая проверка ещё выполняется.");
        };
        let mut data = Vec::new();
        if req.as_reader().take(4097).read_to_end(&mut data).is_err() || data.len() > 4096 {
            return plain(400, "Неверный запрос.");
        }
        let mut password = self.password.lock().unwrap().clone();
        let mut all = false;
        let mut id = String::new();
        for (k, v) in form_urlencoded::parse(&data) {
            match k.as_ref() {
                "password" if !v.is_empty() => password = v.into_owned(),
                "view" => all = v == "all",
                "id" if v.len() <= 64
                    && v.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-') =>
                {
                    id = v.into_owned()
                }
                _ => {}
            }
        }
        if password.is_empty() {
            return plain(401, "Введите пароль регистратора.");
        }
        *self.status.lock().unwrap() = json!({"state":"checking"});
        *self.progress.lock().unwrap() = Progress {
            id,
            total: self.config.channels.len(),
            ..Default::default()
        };
        let result = run(&mut engine, &self.config, &password, all, &self.progress);
        *self.progress.lock().unwrap() = Progress::default();
        match result {
            Ok((reply, status)) => {
                *self.password.lock().unwrap() = password;
                *self.status.lock().unwrap() = status;
                reply
            }
            Err(e) => {
                let rejected = e.to_string() == "Регистратор отклонил вход";
                if rejected {
                    self.password.lock().unwrap().clear();
                }
                *self.status.lock().unwrap() =
                    json!({"state":if rejected{"login_error"}else{"error"}});
                if rejected {
                    plain(401, "Регистратор отклонил вход. Проверьте пароль.")
                } else {
                    plain(503, "Не удалось подключиться к регистратору.")
                }
            }
        }
    }
}
pub fn serve() -> Result<()> {
    let raw = std::fs::read_to_string("camera.local.json")?;
    let config: Config = serde_json::from_str(raw.trim_start_matches('\u{feff}'))?;
    let engine = Engine::load()?;
    ensure!(
        !config.channels.is_empty()
            && config
                .channels
                .iter()
                .all(|c| engine.calibration.rows.contains_key(c)),
        "Некорректный список каналов"
    );
    ensure!(
        matches!(config.mode.as_str(), "jpeg" | "first_frame"),
        "Неизвестный режим камеры"
    );
    let mut nonce = [0u8; 32];
    getrandom::fill(&mut nonce).map_err(|_| anyhow::anyhow!("OS randomness unavailable"))?;
    let workers = std::env::var("PARKING_WORKERS")
        .unwrap_or_else(|_| "2".into())
        .parse::<usize>()?;
    ensure!((1..=2).contains(&workers), "PARKING_WORKERS must be 1 or 2");
    let mut engines = vec![engine];
    if workers == 2 && config.channels.len() > 1 {
        engines.push(Engine::load()?);
    }
    let app = Arc::new(App {
        config,
        engines: Mutex::new(engines),
        status: Mutex::new(json!({"state":"waiting"})),
        progress: Mutex::default(),
        password: Mutex::new(std::env::var("PARKING_CAMERA_PASSWORD").unwrap_or_default()),
        page: std::fs::read_to_string("live.html")?,
        token: base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(nonce),
    });
    let address = std::env::var("PARKING_BIND").unwrap_or_else(|_| "127.0.0.1".into());
    let server = Arc::new(
        Server::http((address.as_str(), 8765))
            .map_err(|e| anyhow::anyhow!("{e}"))
            .context("HTTP listener")?,
    );
    std::thread::scope(|scope| {
        for _ in 0..4 {
            let app = Arc::clone(&app);
            let server = Arc::clone(&server);
            scope.spawn(move || {
                for mut req in server.incoming_requests() {
                    let Reply(code, mime, text) = app.handle(&mut req);
                    let mut response = Response::from_string(text).with_status_code(code);
                    for (k, v) in [
                        ("Content-Type", format!("{mime}; charset=utf-8")),
                        ("Cache-Control", "no-store".into()),
                        ("X-Frame-Options", "DENY".into()),
                        ("X-Content-Type-Options", "nosniff".into()),
                    ] {
                        response.add_header(Header::from_bytes(k, v).unwrap());
                    }
                    let _ = req.respond(response);
                }
            });
        }
    });
    Ok(())
}
