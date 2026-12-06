//! Batch patterns, site grabber, checksums, archive extraction, saved logins.

use regex::Regex;
use sha2::Digest;
use std::collections::{HashSet, VecDeque};
use std::io::Read;
use std::path::{Path, PathBuf};

// ---------- batch download -------------------------------------------------

/// Expand `file[01-12].zip` / `img[a-f].png` (several groups allowed).
/// Zero padding follows the first number's width. At most `limit` URLs.
pub fn expand_pattern(pattern: &str, limit: usize) -> Vec<String> {
    let re = Regex::new(r"\[([0-9]+|[a-zA-Z])-([0-9]+|[a-zA-Z])\]").unwrap();
    let Some(m) = re.captures(pattern) else {
        return vec![pattern.to_owned()];
    };
    let whole = m.get(0).unwrap();
    let (a, b) = (&m[1], &m[2]);
    let values: Vec<String> = match (a.parse::<u64>(), b.parse::<u64>()) {
        (Ok(x), Ok(y)) if x <= y => {
            let width = a.len();
            (x..=y).take(limit).map(|n| format!("{n:0width$}")).collect()
        }
        (Err(_), Err(_)) => {
            let (x, y) = (a.chars().next().unwrap(), b.chars().next().unwrap());
            if x > y {
                return Vec::new();
            }
            (x..=y).filter(|c| c.is_ascii_alphabetic()).map(String::from).collect()
        }
        _ => return Vec::new(),
    };
    let (head, tail) = (&pattern[..whole.start()], &pattern[whole.end()..]);
    let mut out = Vec::new();
    for v in values {
        for rest in expand_pattern(tail, limit) {
            out.push(format!("{head}{v}{rest}"));
            if out.len() >= limit {
                return out;
            }
        }
    }
    out
}

// ---------- site grabber ---------------------------------------------------

#[derive(Debug, Clone, serde::Serialize)]
pub struct FoundLink {
    pub url: String,
    pub name: String,
    pub page: String,
}

/// Crawl from `start` up to `depth` pages deep and collect links to files
/// with one of `extensions`. Stays on the start host unless `any_host`.
pub async fn grab_site(
    client: &reqwest::Client,
    start: &str,
    depth: u32,
    extensions: &[String],
    any_host: bool,
    max_pages: usize,
) -> anyhow::Result<Vec<FoundLink>> {
    let start_url = reqwest::Url::parse(start)?;
    let host = start_url.host_str().unwrap_or_default().to_owned();
    let link_re = Regex::new(r#"(?i)(?:href|src)\s*=\s*["']([^"'#]+)["']"#).unwrap();
    let mut seen_pages = HashSet::new();
    let mut seen_files = HashSet::new();
    let mut found = Vec::new();
    let mut queue = VecDeque::from([(start_url, 0u32)]);
    let wanted = |u: &reqwest::Url| {
        let path = u.path().to_ascii_lowercase();
        extensions.iter().any(|e| path.ends_with(&format!(".{}", e.to_ascii_lowercase())))
    };

    while let Some((page, level)) = queue.pop_front() {
        if seen_pages.len() >= max_pages || !seen_pages.insert(page.to_string()) {
            continue;
        }
        let Ok(resp) = client.get(page.clone()).send().await else { continue };
        let is_html = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.contains("html"));
        if !is_html {
            continue;
        }
        let Ok(body) = resp.text().await else { continue };
        for cap in link_re.captures_iter(&body) {
            let Ok(link) = page.join(cap[1].trim()) else { continue };
            if !matches!(link.scheme(), "http" | "https" | "ftp") {
                continue;
            }
            if wanted(&link) {
                if seen_files.insert(link.to_string()) {
                    let name = link
                        .path_segments()
                        .and_then(|mut s| s.next_back())
                        .map(|n| n.to_owned())
                        .unwrap_or_default();
                    found.push(FoundLink { url: link.to_string(), name, page: page.to_string() });
                }
            } else if level < depth && (any_host || link.host_str() == Some(host.as_str())) {
                queue.push_back((link, level + 1));
            }
        }
    }
    Ok(found)
}

// ---------- checksum -------------------------------------------------------

/// `expected` is `sha256:hex`, `sha1:hex`, `md5:hex` or bare hex (length decides).
pub fn verify_checksum(path: &Path, expected: &str) -> std::io::Result<bool> {
    let expected = expected.trim().to_ascii_lowercase();
    let (algo, hex) = match expected.split_once(':') {
        Some((a, h)) => (a.to_owned(), h.to_owned()),
        None => (
            match expected.len() {
                32 => "md5",
                40 => "sha1",
                _ => "sha256",
            }
            .to_owned(),
            expected.clone(),
        ),
    };
    let mut file = std::fs::File::open(path)?;
    let mut buf = vec![0u8; 1 << 20];
    macro_rules! digest {
        ($h:expr) => {{
            let mut h = $h;
            loop {
                let n = file.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                h.update(&buf[..n]);
            }
            h.finalize().iter().map(|b| format!("{b:02x}")).collect::<String>()
        }};
    }
    let actual = match algo.as_str() {
        "md5" => digest!(md5::Md5::new()),
        "sha1" => digest!(sha1::Sha1::new()),
        _ => digest!(sha2::Sha256::new()),
    };
    Ok(actual == hex)
}

// ---------- extraction -----------------------------------------------------

/// Unzip next to the archive into a folder named after it. Other formats are skipped.
pub fn extract_zip(path: &Path) -> anyhow::Result<Option<PathBuf>> {
    if !path.extension().is_some_and(|e| e.eq_ignore_ascii_case("zip")) {
        return Ok(None);
    }
    let target = path.with_extension("");
    let mut archive = zip::ZipArchive::new(std::fs::File::open(path)?)?;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i)?;
        // enclosed_name rejects "../" tricks.
        let Some(rel) = entry.enclosed_name() else { continue };
        let out = target.join(rel);
        if entry.is_dir() {
            std::fs::create_dir_all(&out)?;
        } else {
            if let Some(parent) = out.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::io::copy(&mut entry, &mut std::fs::File::create(&out)?)?;
        }
    }
    Ok(Some(target))
}

// ---------- saved site logins (OS keychain) --------------------------------

const KEYRING_SERVICE: &str = "HUE Download+";

pub fn save_login(host: &str, user: &str, password: &str) -> keyring::Result<()> {
    keyring::Entry::new(KEYRING_SERVICE, host)?.set_password(&format!("{user}\n{password}"))
}

pub fn load_login(host: &str) -> Option<(String, String)> {
    let secret = keyring::Entry::new(KEYRING_SERVICE, host).ok()?.get_password().ok()?;
    let (u, p) = secret.split_once('\n')?;
    Some((u.to_owned(), p.to_owned()))
}

pub fn delete_login(host: &str) {
    if let Ok(e) = keyring::Entry::new(KEYRING_SERVICE, host) {
        let _ = e.delete_credential();
    }
}

/// `Authorization: Basic …` for a URL whose host has a saved login.
pub fn auth_header_for(url: &str, hosts: &[String]) -> Option<String> {
    let host = reqwest::Url::parse(url).ok()?.host_str()?.to_ascii_lowercase();
    let saved = hosts
        .iter()
        .find(|h| host == h.to_ascii_lowercase() || host.ends_with(&format!(".{}", h.to_ascii_lowercase())))?;
    let (user, pass) = load_login(saved)?;
    Some(format!("Authorization: Basic {}", base64(format!("{user}:{pass}").as_bytes())))
}

fn base64(input: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in input.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = ((b[0] as u32) << 16) | ((b[1] as u32) << 8) | b[2] as u32;
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(T[((n >> (18 - 6 * i)) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn batch_patterns() {
        assert_eq!(
            expand_pattern("http://x/f[08-11].zip", 100),
            vec!["http://x/f08.zip", "http://x/f09.zip", "http://x/f10.zip", "http://x/f11.zip"]
        );
        assert_eq!(expand_pattern("http://x/[a-c].png", 100).len(), 3);
        assert_eq!(expand_pattern("http://x/[1-3]/[1-2].jpg", 100).len(), 6);
        assert_eq!(expand_pattern("http://x/[1-1000].jpg", 50).len(), 50);
        assert_eq!(expand_pattern("http://x/plain.zip", 10), vec!["http://x/plain.zip"]);
    }

    #[test]
    fn checksums() {
        let p = std::env::temp_dir().join("hue-sum-test.txt");
        std::fs::write(&p, b"abc").unwrap();
        assert!(verify_checksum(&p, "md5:900150983cd24fb0d6963f7d28e17f72").unwrap());
        assert!(verify_checksum(&p, "a9993e364706816aba3e25717850c26c9cd0d89d").unwrap());
        assert!(verify_checksum(
            &p,
            "SHA256:BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD"
        )
        .unwrap());
        assert!(!verify_checksum(&p, "md5:00000000000000000000000000000000").unwrap());
    }

    #[test]
    fn base64_encoding() {
        assert_eq!(base64(b"user:pass"), "dXNlcjpwYXNz");
        assert_eq!(base64(b"a"), "YQ==");
    }

    #[test]
    fn unzip_is_safe() {
        use std::io::Write;
        let dir = std::env::temp_dir().join(format!("hue-zip-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let zpath = dir.join("pack.zip");
        let mut w = zip::ZipWriter::new(std::fs::File::create(&zpath).unwrap());
        let o = zip::write::SimpleFileOptions::default();
        w.start_file("inner/a.txt", o).unwrap();
        w.write_all(b"hello").unwrap();
        w.start_file("../evil.txt", o).unwrap();
        w.write_all(b"x").unwrap();
        w.finish().unwrap();
        let out = extract_zip(&zpath).unwrap().unwrap();
        assert_eq!(std::fs::read(out.join("inner/a.txt")).unwrap(), b"hello");
        assert!(!dir.join("evil.txt").exists());
    }
}
