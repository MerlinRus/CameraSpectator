use crate::{
    http::{request, Body},
    parking::{check, Photo},
};
use anyhow::{ensure, Context, Result};
use curl::easy::Form;
use serde_json::{json, Value};
use std::{thread, time::Duration};

const FREE: &str = "Есть места?";
const ALL: &str = "Показать все камеры";

fn authorized<'a>(update: &'a Value, allow: &[i64]) -> Option<(i64, &'a str)> {
    let msg = update.get("message")?;
    let chat = msg["chat"]["id"].as_i64()?;
    if msg["chat"]["type"] != "private"
        || msg["from"]["id"].as_i64() != Some(chat)
        || msg["from"]["is_bot"] != false
        || !allow.contains(&chat)
    {
        return None;
    }
    Some((chat, msg["text"].as_str()?))
}
pub struct Bot {
    pub token: String,
    pub allow: Vec<i64>,
}
impl Bot {
    pub fn configure_menu(&self) -> Result<()> {
        self.json(
            "setMyCommands",
            json!({
                "scope": {"type": "all_private_chats"},
                "commands": [
                    {"command": "free", "description": "Проверить свободные места"},
                    {"command": "all", "description": ALL}
                ]
            }),
        )?;
        self.json(
            "setChatMenuButton",
            json!({"menu_button": {"type": "commands"}}),
        )?;
        Ok(())
    }
    fn api<'a>(
        &self,
        method: &str,
        headers: &[&str],
        body: impl Fn() -> Result<Body<'a>>,
    ) -> Result<Value> {
        let url = format!("https://api.telegram.org/bot{}/{method}", self.token);
        for attempt in 0..2 {
            let (status, response) = request(&url, headers, body()?, 65)?;
            let json: Value = serde_json::from_slice(&response)?;
            if status == 429 && attempt == 0 {
                let delay = json["parameters"]["retry_after"].as_u64().unwrap_or(3);
                if delay <= 60 {
                    thread::sleep(Duration::from_secs(delay + 1));
                    continue;
                }
            }
            ensure!(
                status == 200 && json["ok"] == true,
                "Telegram {method} returned HTTP {status}"
            );
            return Ok(json["result"].clone());
        }
        anyhow::bail!("Telegram rate limit")
    }
    pub fn json(&self, method: &str, params: Value) -> Result<Value> {
        let data = serde_json::to_vec(&params)?;
        self.api(method, &["Content-Type: application/json"], || {
            Ok(Body::Bytes(&data))
        })
    }
    fn text(&self, chat: i64, text: &str) -> Result<()> {
        self.json(
            "sendMessage",
            json!({"chat_id":chat,"text":text,"protect_content":true,
            "reply_markup":{"keyboard":[[{"text":FREE}],[{"text":ALL}]],"resize_keyboard":true}}),
        )?;
        Ok(())
    }
    fn upload(&self, chat: i64, photos: &[Photo]) -> Result<()> {
        let single = photos.len() == 1;
        let method = if single {
            "sendPhoto"
        } else {
            "sendMediaGroup"
        };
        self.api(method, &[], || {
            let mut form = Form::new();
            form.part("chat_id")
                .contents(chat.to_string().as_bytes())
                .add()?;
            form.part("protect_content").contents(b"true").add()?;
            let mut media = Vec::new();
            for (i, photo) in photos.iter().enumerate() {
                let name = if single {
                    "photo".into()
                } else {
                    format!("frame{i}")
                };
                form.part(&name)
                    .buffer("parking.jpg", photo.jpeg.clone())
                    .content_type("image/jpeg")
                    .add()?;
                media.push(json!({
                    "type": "photo", "media": format!("attach://{name}"), "caption": photo.caption
                }));
            }
            if single {
                form.part("caption")
                    .contents(photos[0].caption.as_bytes())
                    .add()?;
            } else {
                form.part("media")
                    .contents(&serde_json::to_vec(&media)?)
                    .add()?;
            }
            Ok(Body::Multipart(form))
        })?;
        Ok(())
    }
    pub fn handle(&self, update: &Value) -> Result<()> {
        let Some((chat, command)) = authorized(update, &self.allow) else {
            return Ok(());
        };
        let all = match command.trim() {
            ALL | "/all" => true,
            FREE | "/free" => false,
            _ => return self.text(chat, "Выберите, какие кадры парковки показать."),
        };
        self.text(chat, "Проверяю парковку…")?;
        let mut first_sent = None;
        let result = match check(all, |photo| {
            if self.upload(chat, std::slice::from_ref(photo)).is_ok() {
                first_sent = Some(photo.caption.clone());
                eprintln!("First parking photo delivered");
            }
        }) {
            Ok(r) => r,
            Err(_) => {
                return self.text(
                    chat,
                    "Не удалось получить результат проверки. Попробуйте ещё раз.",
                )
            }
        };
        if let Some(text) = result.text {
            self.text(chat, &text)?;
        }
        let skip = usize::from(
            result
                .photos
                .first()
                .is_some_and(|p| Some(&p.caption) == first_sent.as_ref()),
        );
        for group in result.photos[skip..].chunks(10) {
            self.upload(chat, group)?;
        }
        eprintln!(
            "Parking response delivered: {} photo(s)",
            result.photos.len()
        );
        Ok(())
    }
    pub fn poll(&self, offset: i64) -> Result<Vec<Value>> {
        let value = self.json(
            "getUpdates",
            json!({"offset":offset,"timeout":35,"limit":20,"allowed_updates":["message"]}),
        )?;
        value.as_array().cloned().context("unexpected updates")
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_allowlisted_private_sender_can_trigger_checks() {
        let msg = |chat: i64, sender: i64, kind: &str| json!({"message":{"chat":{"type":kind,"id":chat},"from":{"id":sender,"is_bot":false},"text":FREE}});
        assert_eq!(authorized(&msg(1, 1, "private"), &[1, 2]), Some((1, FREE)));
        assert_eq!(authorized(&msg(2, 2, "private"), &[1, 2]), Some((2, FREE)));
        for m in [
            msg(3, 3, "private"),
            msg(1, 3, "private"),
            msg(3, 1, "private"),
            msg(1, 1, "group"),
            msg(-1, 1, "supergroup"),
            json!({"channel_post":{}}),
        ] {
            assert!(authorized(&m, &[1, 2]).is_none());
        }
    }
}
