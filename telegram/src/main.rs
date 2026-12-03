#![forbid(unsafe_code)]
mod bot;
mod http;
mod parking;

use anyhow::{ensure, Context, Result};
use serde::Deserialize;
use serde_json::json;
use std::{fs, path::Path, thread, time::Duration};

#[derive(Deserialize)]
struct Config {
    token: String,
    allowed_users: Vec<i64>,
}

fn main() -> Result<()> {
    let data = fs::read("/run/secrets/telegram.json").context("read bot configuration")?;
    let config: Config = serde_json::from_slice(&data).context("invalid bot configuration")?;
    ensure!(
        !config.allowed_users.is_empty() && config.allowed_users.iter().all(|id| *id > 0),
        "empty or invalid allowlist"
    );
    ensure!(
        config
            .token
            .split_once(':')
            .is_some_and(|(id, key)| !id.is_empty()
                && id.bytes().all(|b| b.is_ascii_digit())
                && key.len() >= 30
                && key
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))),
        "invalid token format"
    );
    let bot = bot::Bot {
        token: config.token,
        allow: config.allowed_users,
    };
    let me = bot.json("getMe", json!({}))?;
    bot.configure_menu()?;
    eprintln!(
        "Telegram ready: @{}",
        me["username"].as_str().unwrap_or("bot")
    );
    let state = Path::new("/state/offset");
    let mut offset = match fs::read_to_string(state) {
        Ok(raw) => raw.trim().parse::<i64>()?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => 0,
        Err(e) => return Err(e.into()),
    };
    // Telegram can choose a new random update ID after a week without updates.
    if offset != 0
        && state.metadata()?.modified()?.elapsed().unwrap_or_default()
            > Duration::from_secs(6 * 86400)
    {
        offset = 0
    }
    loop {
        let updates = match bot.poll(offset) {
            Ok(updates) => updates,
            Err(error) => {
                eprintln!("Polling failed: {error}");
                thread::sleep(Duration::from_secs(5));
                continue;
            }
        };
        if updates.is_empty() && offset != 0 {
            // The server acknowledged the previous batch. A future sequence may start anywhere.
            offset = 0;
            fs::remove_file(state)?;
        }
        for update in updates {
            let next = update["update_id"]
                .as_i64()
                .and_then(|n| n.checked_add(1))
                .context("invalid update id")?;
            fs::write("/state/offset.next", next.to_string())?;
            fs::rename("/state/offset.next", state)?;
            offset = next;
            if let Err(error) = bot.handle(&update) {
                eprintln!("Could not finish Telegram reply: {error}");
            }
        }
    }
}
