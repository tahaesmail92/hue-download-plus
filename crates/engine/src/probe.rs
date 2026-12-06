//! First request: learn the size, whether byte ranges work, and the file name.

use crate::error::{Error, Result};
use reqwest::header::{HeaderMap, CONTENT_DISPOSITION, CONTENT_RANGE, ETAG, RANGE};
use reqwest::{Client, StatusCode};

#[derive(Debug, Clone)]
pub struct ProbeInfo {
    /// URL after redirects.
    pub final_url: String,
    pub total: Option<u64>,
    pub ranges: bool,
    pub file_name: Option<String>,
    pub etag: Option<String>,
}

pub async fn probe(client: &Client, url: &str, headers: &HeaderMap) -> Result<ProbeInfo> {
    let resp = client
        .get(url)
        .headers(headers.clone())
        .header(RANGE, "bytes=0-0")
        .send()
        .await?;
    let status = resp.status();
    let h = resp.headers();

    let (total, ranges) = if status == StatusCode::PARTIAL_CONTENT {
        let total = h
            .get(CONTENT_RANGE)
            .and_then(|v| v.to_str().ok())
            .and_then(parse_content_range_total);
        (total, total.is_some())
    } else if status.is_success() {
        (resp.content_length(), false)
    } else {
        return Err(Error::Status(status.as_u16()));
    };

    let file_name = h
        .get(CONTENT_DISPOSITION)
        .and_then(|v| v.to_str().ok())
        .and_then(file_name_from_disposition)
        .or_else(|| file_name_from_url(resp.url().path()));
    let etag = h.get(ETAG).and_then(|v| v.to_str().ok()).map(str::to_owned);

    Ok(ProbeInfo {
        final_url: resp.url().to_string(),
        total,
        ranges,
        file_name,
        etag,
    })
}

/// `bytes 0-0/12345` -> 12345
pub(crate) fn parse_content_range_total(v: &str) -> Option<u64> {
    v.rsplit('/').next()?.trim().parse().ok()
}

/// `bytes 100-199/1000` -> 100
pub(crate) fn parse_content_range_start(v: &str) -> Option<u64> {
    let range = v.trim().strip_prefix("bytes")?.trim();
    range.split('-').next()?.trim().parse().ok()
}

fn file_name_from_disposition(v: &str) -> Option<String> {
    let mut plain = None;
    for part in v.split(';').map(str::trim) {
        let lower = part.to_ascii_lowercase();
        if lower.starts_with("filename*=") {
            // RFC 5987: filename*=UTF-8''name%20here.pdf
            let value = &part["filename*=".len()..];
            let encoded = value.rsplit("''").next().unwrap_or(value);
            if let Some(name) = sanitize(&percent_decode(encoded.trim_matches('"'))) {
                return Some(name);
            }
        } else if lower.starts_with("filename=") {
            plain = sanitize(part["filename=".len()..].trim_matches('"'));
        }
    }
    plain
}

fn file_name_from_url(path: &str) -> Option<String> {
    sanitize(&percent_decode(path.rsplit('/').next()?))
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = |b: u8| (b as char).to_digit(16);
            if let (Some(h), Some(l)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                out.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Make a name safe on Windows, macOS and Linux.
pub fn sanitize(name: &str) -> Option<String> {
    let cleaned: String = name
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    let cleaned = cleaned.trim().trim_end_matches('.').trim();
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
        None
    } else {
        Some(cleaned.chars().take(200).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_range() {
        assert_eq!(parse_content_range_total("bytes 0-0/12345"), Some(12345));
        assert_eq!(parse_content_range_total("bytes 0-0/*"), None);
        assert_eq!(parse_content_range_start("bytes 100-199/1000"), Some(100));
    }

    #[test]
    fn disposition() {
        assert_eq!(
            file_name_from_disposition(r#"attachment; filename="a b.pdf""#).as_deref(),
            Some("a b.pdf")
        );
        assert_eq!(
            file_name_from_disposition("attachment; filename=x.zip; filename*=UTF-8''%D9%85%D9%84%D9%81.zip")
                .as_deref(),
            Some("ملف.zip")
        );
    }

    #[test]
    fn url_names() {
        assert_eq!(file_name_from_url("/files/My%20Setup.exe").as_deref(), Some("My Setup.exe"));
        assert_eq!(file_name_from_url("/"), None);
        assert_eq!(sanitize("a:b?.txt").as_deref(), Some("a_b_.txt"));
    }
}
