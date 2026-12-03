use crate::http::{request, Body};
use anyhow::{ensure, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use std::{
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

pub struct Photo {
    pub caption: String,
    pub jpeg: Vec<u8>,
}
pub struct ResultPage {
    pub text: Option<String>,
    pub photos: Vec<Photo>,
}

fn between<'a>(s: &'a str, left: &str, right: &str) -> Option<&'a str> {
    s.split_once(left)?.1.split_once(right).map(|p| p.0)
}

// Parse the private HTML returned by our existing /check endpoint.
fn parse(page: &str) -> Result<ResultPage> {
    let mut photos = Vec::new();
    for fig in page.split("<figure>").skip(1) {
        let caption = between(fig, "<figcaption>", "</figcaption>").context("caption missing")?;
        let data = between(fig, "data:image/jpeg;base64,", "\"").context("image missing")?;
        let jpeg = STANDARD.decode(data)?;
        ensure!(
            jpeg.starts_with(&[255, 216]) && jpeg.len() <= 10_000_000,
            "unexpected image"
        );
        photos.push(Photo {
            caption: caption.into(),
            jpeg,
        });
    }
    let text = if photos.is_empty() {
        ensure!(
            !page.contains('<') && !page.is_empty() && page.len() < 4096,
            "unexpected response"
        );
        Some(summary(page))
    } else {
        between(page, "<p>", "</p>").map(summary)
    };
    Ok(ResultPage { text, photos })
}

fn summary(text: &str) -> String {
    const PLACES: &str = "Возможные свободные места: ";
    const ERRORS: &str = "Не удалось проверить: ";
    let (places, errors) = if let Some(rest) = text.strip_prefix(PLACES) {
        rest.split_once(". Не удалось проверить: ")
            .unwrap_or((rest, ""))
    } else if let Some(errors) = text.strip_prefix(ERRORS) {
        ("", errors)
    } else {
        return text.to_owned();
    };
    let mut sections = Vec::new();
    if !places.is_empty() {
        sections.push(format!(
            "Свободны места:\n• {}",
            places.replace(", ", "\n• ")
        ));
    }
    if !errors.is_empty() {
        let lines = errors
            .split(", ")
            .map(|entry| {
                if let Some((camera, why)) =
                    entry.strip_suffix(')').and_then(|s| s.rsplit_once(" ("))
                {
                    format!("• {camera} — {why}")
                } else {
                    format!("• {entry}")
                }
            })
            .collect::<Vec<_>>();
        sections.push(format!("Ошибки:\n{}", lines.join("\n")));
    }
    sections.join("\n\n")
}

fn first_photo(url: &str, headers: &[&str]) -> Option<Photo> {
    let (status, data) = request(url, headers, Body::Get, 3).ok()?;
    if status != 200 {
        return None;
    }
    let update: serde_json::Value = serde_json::from_slice(&data).ok()?;
    let preview = update["photos"].get(0)?.as_str()?;
    parse(preview).ok()?.photos.into_iter().next()
}

pub fn check(all: bool, mut preview: impl FnMut(&Photo)) -> Result<ResultPage> {
    let host = "Host: 127.0.0.1:8765";
    let (status, page) = request("http://parking:8765/", &[host], Body::Get, 10)?;
    ensure!(status == 200, "parking page HTTP {status}");
    let token = between(std::str::from_utf8(&page)?, "'X-Parking-Token':'", "'")
        .context("parking session missing")?;
    let headers = [
        host,
        "Content-Type: application/x-www-form-urlencoded",
        &format!("X-Parking-Token: {token}"),
    ];
    let id = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let form = format!("view={}&id=tg-{id}", if all { "all" } else { "free" });
    let url = format!("http://parking:8765/progress?id=tg-{id}&after=0");
    let (status, body) = thread::scope(|scope| {
        let job = scope.spawn(|| {
            request(
                "http://parking:8765/check",
                &headers,
                Body::Bytes(form.as_bytes()),
                210,
            )
        });
        while !job.is_finished() {
            thread::sleep(Duration::from_millis(500));
            if job.is_finished() {
                break;
            }
            if let Some(photo) = first_photo(&url, &headers) {
                preview(&photo);
                break;
            }
        }
        job.join()
            .map_err(|_| anyhow::anyhow!("parking check interrupted"))?
    })?;
    match status {
        200 | 409 | 503 => parse(std::str::from_utf8(&body)?),
        401 => Ok(ResultPage {
            text: Some("Нужен вход в регистратор. Введите пароль в веб-интерфейсе парковки и повторите запрос.".into()),
            photos: Vec::new(),
        }),
        _ => anyhow::bail!("parking HTTP {status}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn renders_text_partial_and_photos() {
        assert_eq!(parse("Свободных мест нет").unwrap().photos.len(), 0);
        let page=parse("<p>Не удалось проверить: 8</p><figure><figcaption>Канал 5</figcaption><img src=\"data:image/jpeg;base64,/9j/2Q==\"></figure>").unwrap();
        assert_eq!(page.photos[0].caption, "Канал 5");
        assert_eq!(page.photos[0].jpeg, [255, 216, 255, 217]);
        assert_eq!(page.text.as_deref(), Some("Ошибки:\n• 8"));
        assert!(parse("<figure><figcaption>broken</figcaption></figure>").is_err());
    }
    #[test]
    fn separates_places_and_camera_failures() {
        assert_eq!(summary("Возможные свободные места: №2, №8. Не удалось проверить: Камера 10 (не совпали ориентиры), Доп. ракурс · канал 14 (просмотр отклонён)"),
            "Свободны места:\n• №2\n• №8\n\nОшибки:\n• Камера 10 — не совпали ориентиры\n• Доп. ракурс · канал 14 — просмотр отклонён");
        assert_eq!(
            summary("Возможные свободные места: №3"),
            "Свободны места:\n• №3"
        );
        assert_eq!(summary("Свободных мест нет"), "Свободных мест нет");
    }
}
