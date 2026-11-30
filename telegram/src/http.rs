use anyhow::{ensure, Result};
use curl::easy::{Easy, Form, List};
use std::time::Duration;

pub enum Body<'a> {
    Get,
    Bytes(&'a [u8]),
    Multipart(Form),
}

pub fn request(
    url: &str,
    headers: &[&str],
    body: Body<'_>,
    timeout: u64,
) -> Result<(u32, Vec<u8>)> {
    let mut easy = Easy::new();
    easy.url(url)?;
    easy.connect_timeout(Duration::from_secs(8))?;
    easy.timeout(Duration::from_secs(timeout))?;
    let mut list = List::new();
    for h in headers {
        list.append(h)?;
    }
    easy.http_headers(list)?;
    match body {
        Body::Get => {}
        Body::Bytes(data) => easy.post_fields_copy(data)?,
        Body::Multipart(form) => easy.httppost(form)?,
    }
    let mut bytes = Vec::new();
    {
        let mut transfer = easy.transfer();
        transfer.write_function(|chunk| {
            if bytes.len() + chunk.len() > 32 * 1024 * 1024 {
                return Ok(0);
            }
            bytes.extend_from_slice(chunk);
            Ok(chunk.len())
        })?;
        transfer.perform()?;
    }
    let status = easy.response_code()?;
    ensure!(status != 0, "empty HTTP response");
    Ok((status, bytes))
}
