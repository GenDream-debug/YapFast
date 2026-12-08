//! Local cosmetic asset helpers: `file://` URL conversion and a credential-free
//! loader for local files and direct external image URLs.
//!
//! Strict security guarantees:
//! - Uses a standalone credential-free `reqwest::Client` — NEVER sends Discord
//!   auth tokens, cookies, email, or any Discord headers.
//! - Only local files and direct HTTP(S) image URLs are read; no registry or
//!   peer-to-peer metadata is involved.

use std::{
    path::{Path, PathBuf},
    sync::OnceLock,
    time::Duration,
};

use anyhow::{Context, Result, bail};
use reqwest::Client;

/// Maximum local/external asset size (8 MiB).
pub const MAX_ASSET_BYTES: usize = 8 * 1024 * 1024;

fn http_client() -> Result<&'static Client> {
    static CLIENT: OnceLock<Result<Client, String>> = OnceLock::new();
    let res = CLIENT.get_or_init(|| {
        Client::builder()
            .timeout(Duration::from_secs(12))
            .connect_timeout(Duration::from_secs(6))
            .user_agent("Yapfast-CosmeticAssets/1.0")
            .build()
            .map_err(|e| e.to_string())
    });
    match res {
        Ok(client) => Ok(client),
        Err(msg) => bail!("could not initialize cosmetic image client: {msg}"),
    }
}

/// Converts a local filesystem path into a `file:///` URI with percent-encoded
/// spaces/reserved bytes so it survives JSON & URL handling cleanly.
pub fn file_path_to_url(path: &Path) -> String {
    let raw = path.to_string_lossy().replace('\\', "/");
    let trimmed = raw.trim_start_matches('/');
    let mut encoded = String::with_capacity(trimmed.len() + 16);
    encoded.push_str("file:///");
    for byte in trimmed.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' | b':' => {
                encoded.push(byte as char);
            }
            other => {
                use std::fmt::Write;
                let _ = write!(encoded, "%{other:02X}");
            }
        }
    }
    encoded
}

/// Parses a `file://` URI back into a local filesystem `PathBuf`.
pub fn url_to_file_path(url: &str) -> Option<PathBuf> {
    let rest = url.strip_prefix("file://")?;
    let path_part = if let Some(after) = rest.strip_prefix('/') {
        // On Windows, `file:///C:/foo` -> `C:/foo`. On Unix, `file:///home/foo` -> `/home/foo`.
        #[cfg(windows)]
        {
            if after.as_bytes().get(1) == Some(&b':') {
                after
            } else {
                rest
            }
        }
        #[cfg(not(windows))]
        {
            let _ = after;
            rest
        }
    } else {
        rest
    };
    let mut bytes = Vec::with_capacity(path_part.len());
    let raw = path_part.as_bytes();
    let mut i = 0;
    while i < raw.len() {
        if raw[i] == b'%'
            && i + 2 < raw.len()
            && let Ok(hex) = std::str::from_utf8(&raw[i + 1..i + 3])
            && let Ok(val) = u8::from_str_radix(hex, 16)
        {
            bytes.push(val);
            i += 3;
            continue;
        }
        bytes.push(raw[i]);
        i += 1;
    }
    let decoded = String::from_utf8(bytes).ok()?;
    Some(PathBuf::from(decoded))
}

/// Loads bytes for a local `file://` asset or a direct custom cosmetic URL
/// using the standalone credential-free client.
pub async fn fetch_external_picture(url: &str, limit: usize) -> Result<Vec<u8>> {
    if let Some(path) = url_to_file_path(url) {
        let meta = tokio::fs::metadata(&path)
            .await
            .context("could not access local cosmetic image")?;
        if meta.len() as usize > limit {
            bail!("local cosmetic image exceeds size limit");
        }
        return tokio::fs::read(&path)
            .await
            .context("could not read local cosmetic image");
    }
    let client = http_client()?;
    let mut resp = client
        .get(url)
        .send()
        .await
        .context("could not fetch external cosmetic image")?;
    if !resp.status().is_success() {
        bail!("HTTP {}", resp.status().as_u16());
    }
    if resp.content_length().is_some_and(|n| n as usize > limit) {
        bail!("external cosmetic image exceeds size limit");
    }
    let mut data = Vec::new();
    while let Some(chunk) = resp.chunk().await? {
        data.extend_from_slice(&chunk);
        if data.len() > limit {
            bail!("external cosmetic image exceeds size limit");
        }
    }
    Ok(data)
}
