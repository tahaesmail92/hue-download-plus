//! HLS (m3u8) video downloads: picks the best variant, fetches the media
//! segments in parallel, decrypts AES-128, joins them and (when ffmpeg is
//! available) remuxes to MP4. Finished segments stay on disk, so a paused
//! download resumes where it stopped.

use crate::download::{build_client, pick_output, with_suffix, Outcome, Progress};
use crate::error::{Error, Result};
use crate::limiter::RateLimiter;
use crate::probe::sanitize;
use aes::cipher::{block_padding::Pkcs7, BlockDecryptMut, KeyIvInit};
use futures::StreamExt;
use reqwest::header::HeaderMap;
use reqwest::{Client, Url};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::AsyncWriteExt;

type Aes128CbcDec = cbc::Decryptor<aes::Aes128>;

#[derive(Clone)]
pub struct HlsOptions {
    pub url: String,
    pub dir: PathBuf,
    /// Name without extension is fine; `.mp4` / `.ts` is added.
    pub file_name: Option<String>,
    pub connections: usize,
    pub headers: HeaderMap,
    pub proxy: Option<String>,
    pub limiter: Arc<RateLimiter>,
    /// ffmpeg binary used to remux to MP4; `None` keeps the joined `.ts`.
    pub ffmpeg: Option<PathBuf>,
}

impl HlsOptions {
    pub fn new(url: impl Into<String>, dir: impl Into<PathBuf>) -> Self {
        Self {
            url: url.into(),
            dir: dir.into(),
            file_name: None,
            connections: 8,
            headers: HeaderMap::new(),
            proxy: None,
            limiter: Arc::new(RateLimiter::unlimited()),
            ffmpeg: find_ffmpeg(),
        }
    }
}

/// ffmpeg from PATH, if installed.
pub fn find_ffmpeg() -> Option<PathBuf> {
    let exe = if cfg!(windows) { "ffmpeg.exe" } else { "ffmpeg" };
    std::env::var_os("PATH").and_then(|paths| {
        std::env::split_paths(&paths)
            .map(|p| p.join(exe))
            .find(|p| p.is_file())
    })
}

#[derive(Debug, Clone, PartialEq)]
struct Key {
    uri: String,
    iv: Option<[u8; 16]>,
}

#[derive(Debug, Clone, PartialEq)]
struct MediaSegment {
    uri: String,
    seq: u64,
    key: Option<Key>,
}

#[derive(Debug, Default)]
struct MediaPlaylist {
    init: Option<String>,
    segments: Vec<MediaSegment>,
}

#[derive(Default)]
struct HlsShared {
    paused: AtomicBool,
    progress: Mutex<HlsProgress>,
}

#[derive(Default, Clone)]
struct HlsProgress {
    file_name: Option<String>,
    total_segments: usize,
    done_segments: usize,
    bytes: u64,
    active: usize,
}

#[derive(Clone)]
pub struct HlsHandle {
    shared: Arc<HlsShared>,
}

impl HlsHandle {
    pub fn pause(&self) {
        self.shared.paused.store(true, Ordering::SeqCst);
    }

    /// Size is estimated from the average segment until all are in.
    pub fn progress(&self) -> Progress {
        let p = self.shared.progress.lock().unwrap().clone();
        let total = (p.done_segments > 0 && p.total_segments > 0)
            .then(|| p.bytes * p.total_segments as u64 / p.done_segments as u64);
        Progress {
            file_name: p.file_name,
            total: if p.done_segments == p.total_segments && p.total_segments > 0 {
                Some(p.bytes)
            } else {
                total
            },
            downloaded: p.bytes,
            resumable: true,
            active_connections: p.active,
            segments: Vec::new(),
            splits: 0,
        }
    }
}

pub struct HlsDownload {
    opts: HlsOptions,
    shared: Arc<HlsShared>,
}

impl HlsDownload {
    pub fn new(opts: HlsOptions) -> Self {
        Self {
            opts,
            shared: Arc::new(HlsShared::default()),
        }
    }

    pub fn handle(&self) -> HlsHandle {
        HlsHandle {
            shared: self.shared.clone(),
        }
    }

    pub async fn run(self) -> Result<Outcome> {
        let opts = &self.opts;
        let client = build_client(opts.proxy.as_deref())?;
        let (playlist_url, text) = fetch_text(&client, &opts.url, &opts.headers).await?;
        let (playlist_url, text) = if text.contains("#EXT-X-STREAM-INF") {
            let best = best_variant(&playlist_url, &text).ok_or(Error::Status(404))?;
            fetch_text(&client, best.as_str(), &opts.headers).await?
        } else {
            (playlist_url, text)
        };
        let playlist = parse_media(&playlist_url, &text);
        if playlist.segments.is_empty() {
            return Err(Error::Status(404));
        }

        let base = opts
            .file_name
            .as_deref()
            .and_then(sanitize)
            .or_else(|| {
                playlist_url
                    .path_segments()
                    .and_then(|mut s| s.next_back())
                    .and_then(|n| sanitize(n.trim_end_matches(".m3u8")))
            })
            .unwrap_or_else(|| "video".into());
        let base = base
            .trim_end_matches(".mp4")
            .trim_end_matches(".ts")
            .to_owned();
        let fmp4 = playlist.init.is_some();
        let want_mp4 = fmp4 || opts.ffmpeg.is_some();
        let final_name = format!("{base}.{}", if want_mp4 { "mp4" } else { "ts" });
        tokio::fs::create_dir_all(&opts.dir).await?;
        let out = pick_output_hls(&opts.dir, &final_name);
        let parts = with_suffix(&out, ".hue.parts");
        tokio::fs::create_dir_all(&parts).await?;
        {
            let mut p = self.shared.progress.lock().unwrap();
            p.file_name = out.file_name().map(|n| n.to_string_lossy().into_owned());
            p.total_segments = playlist.segments.len();
        }

        // Keys are tiny and shared by many segments: fetch each once.
        let mut keys: HashMap<String, [u8; 16]> = HashMap::new();
        for seg in &playlist.segments {
            if let Some(k) = &seg.key {
                if !keys.contains_key(&k.uri) {
                    let bytes = fetch_bytes(&client, &k.uri, &opts.headers).await?;
                    let key: [u8; 16] = bytes
                        .as_slice()
                        .try_into()
                        .map_err(|_| Error::SizeMismatch { expected: 16, got: bytes.len() as u64 })?;
                    keys.insert(k.uri.clone(), key);
                }
            }
        }
        let keys = Arc::new(keys);

        if let Some(init) = &playlist.init {
            let path = parts.join("init.mp4");
            if !path.exists() {
                let bytes = fetch_bytes(&client, init, &opts.headers).await?;
                write_atomic(&path, &bytes).await?;
            }
        }

        let jobs = playlist.segments.iter().cloned().enumerate().map(|(i, seg)| {
            let client = client.clone();
            let headers = opts.headers.clone();
            let keys = keys.clone();
            let limiter = opts.limiter.clone();
            let shared = self.shared.clone();
            let path = parts.join(format!("{i:06}.seg"));
            async move {
                if shared.paused.load(Ordering::SeqCst) {
                    return Ok(false);
                }
                if let Ok(meta) = tokio::fs::metadata(&path).await {
                    let mut p = shared.progress.lock().unwrap();
                    p.done_segments += 1;
                    p.bytes += meta.len();
                    return Ok(true);
                }
                shared.progress.lock().unwrap().active += 1;
                let result = fetch_segment(&client, &seg, &headers, &keys, &limiter).await;
                shared.progress.lock().unwrap().active -= 1;
                let data = result?;
                write_atomic(&path, &data).await?;
                let mut p = shared.progress.lock().unwrap();
                p.done_segments += 1;
                p.bytes += data.len() as u64;
                Ok::<bool, Error>(true)
            }
        });
        let results: Vec<Result<bool>> = futures::stream::iter(jobs)
            .buffer_unordered(opts.connections.max(1))
            .collect()
            .await;
        let mut all_done = true;
        for r in results {
            all_done &= r?;
        }
        if !all_done || self.shared.paused.load(Ordering::SeqCst) {
            return Ok(Outcome::Paused);
        }

        // Join everything into one stream file.
        let joined = with_suffix(&out, if fmp4 { ".joined.mp4" } else { ".joined.ts" });
        {
            let mut file = tokio::fs::File::create(&joined).await?;
            if playlist.init.is_some() {
                file.write_all(&tokio::fs::read(parts.join("init.mp4")).await?).await?;
            }
            for i in 0..playlist.segments.len() {
                let data = tokio::fs::read(parts.join(format!("{i:06}.seg"))).await?;
                file.write_all(&data).await?;
            }
            file.flush().await?;
        }

        let remuxed = match (&opts.ffmpeg, want_mp4) {
            (Some(ffmpeg), true) => remux(ffmpeg, &joined, &out).await,
            _ => false,
        };
        if !remuxed {
            tokio::fs::rename(&joined, &out).await?;
        } else {
            let _ = tokio::fs::remove_file(&joined).await;
        }
        let _ = tokio::fs::remove_dir_all(&parts).await;
        Ok(Outcome::Completed(out))
    }
}

fn pick_output_hls(dir: &Path, name: &str) -> PathBuf {
    // An unfinished download keeps its name so it can resume.
    let first = dir.join(name);
    if with_suffix(&first, ".hue.parts").exists() {
        return first;
    }
    pick_output(dir, name)
}

async fn remux(ffmpeg: &Path, input: &Path, output: &Path) -> bool {
    let mut cmd = tokio::process::Command::new(ffmpeg);
    cmd.args(["-y", "-loglevel", "error", "-i"])
        .arg(input)
        .args(["-c", "copy", "-bsf:a", "aac_adtstoasc"])
        .arg(output)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    matches!(cmd.status().await, Ok(s) if s.success())
}

async fn write_atomic(path: &Path, data: &[u8]) -> Result<()> {
    let tmp = path.with_extension("tmp");
    tokio::fs::write(&tmp, data).await?;
    tokio::fs::rename(&tmp, path).await?;
    Ok(())
}

async fn fetch_segment(
    client: &Client,
    seg: &MediaSegment,
    headers: &HeaderMap,
    keys: &HashMap<String, [u8; 16]>,
    limiter: &RateLimiter,
) -> Result<Vec<u8>> {
    let mut attempt = 0;
    let data = loop {
        let result = async {
            let resp = client.get(&seg.uri).headers(headers.clone()).send().await?;
            if !resp.status().is_success() {
                return Err(Error::Status(resp.status().as_u16()));
            }
            let mut data = Vec::new();
            let mut stream = resp.bytes_stream();
            while let Some(chunk) = stream.next().await {
                let chunk = chunk?;
                limiter.acquire(chunk.len()).await;
                data.extend_from_slice(&chunk);
            }
            Ok(data)
        }
        .await;
        match result {
            Ok(d) => break d,
            Err(e) if e.is_transient() && attempt < 6 => {
                attempt += 1;
                tokio::time::sleep(Duration::from_millis(300 * 2u64.pow(attempt))).await;
            }
            Err(e) => return Err(e),
        }
    };
    match &seg.key {
        None => Ok(data),
        Some(k) => {
            let key = keys.get(&k.uri).expect("key fetched up front");
            let iv = k.iv.unwrap_or_else(|| {
                let mut iv = [0u8; 16];
                iv[8..].copy_from_slice(&seg.seq.to_be_bytes());
                iv
            });
            Aes128CbcDec::new(key.into(), &iv.into())
                .decrypt_padded_vec_mut::<Pkcs7>(&data)
                .map_err(|_| Error::Io(std::io::Error::other("could not decrypt HLS segment")))
        }
    }
}

async fn fetch_text(client: &Client, url: &str, headers: &HeaderMap) -> Result<(Url, String)> {
    let resp = client.get(url).headers(headers.clone()).send().await?;
    if !resp.status().is_success() {
        return Err(Error::Status(resp.status().as_u16()));
    }
    let final_url = resp.url().clone();
    Ok((final_url, resp.text().await?))
}

async fn fetch_bytes(client: &Client, url: &str, headers: &HeaderMap) -> Result<Vec<u8>> {
    let resp = client.get(url).headers(headers.clone()).send().await?;
    if !resp.status().is_success() {
        return Err(Error::Status(resp.status().as_u16()));
    }
    Ok(resp.bytes().await?.to_vec())
}

/// Attribute value from `#TAG:A=1,B="x,y"`.
fn attr(line: &str, name: &str) -> Option<String> {
    let body = line.split_once(':')?.1;
    let mut rest = body;
    while !rest.is_empty() {
        let (key, after) = rest.split_once('=')?;
        let (value, next) = if let Some(quoted) = after.strip_prefix('"') {
            let end = quoted.find('"')?;
            (&quoted[..end], quoted[end + 1..].trim_start_matches(','))
        } else {
            match after.split_once(',') {
                Some((v, n)) => (v, n),
                None => (after, ""),
            }
        };
        if key.trim().eq_ignore_ascii_case(name) {
            return Some(value.to_owned());
        }
        rest = next;
    }
    None
}

fn best_variant(base: &Url, text: &str) -> Option<Url> {
    let mut best: Option<(u64, Url)> = None;
    let mut lines = text.lines().map(str::trim);
    while let Some(line) = lines.next() {
        if line.starts_with("#EXT-X-STREAM-INF") {
            let bw = attr(line, "BANDWIDTH").and_then(|v| v.parse().ok()).unwrap_or(0);
            if let Some(uri) = lines.by_ref().find(|l| !l.is_empty() && !l.starts_with('#')) {
                if let Ok(url) = base.join(uri) {
                    if best.as_ref().is_none_or(|(b, _)| bw > *b) {
                        best = Some((bw, url));
                    }
                }
            }
        }
    }
    best.map(|(_, u)| u)
}

fn parse_iv(v: &str) -> Option<[u8; 16]> {
    let hex = v.trim_start_matches("0x").trim_start_matches("0X");
    if hex.len() != 32 {
        return None;
    }
    let mut iv = [0u8; 16];
    for (i, byte) in iv.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(iv)
}

fn parse_media(base: &Url, text: &str) -> MediaPlaylist {
    let mut out = MediaPlaylist::default();
    let mut seq = 0u64;
    let mut key: Option<Key> = None;
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if let Some(v) = line.strip_prefix("#EXT-X-MEDIA-SEQUENCE:") {
            seq = v.trim().parse().unwrap_or(0);
        } else if line.starts_with("#EXT-X-KEY") {
            let method = attr(line, "METHOD").unwrap_or_default();
            key = if method.eq_ignore_ascii_case("AES-128") {
                attr(line, "URI").and_then(|u| base.join(&u).ok()).map(|u| Key {
                    uri: u.to_string(),
                    iv: attr(line, "IV").and_then(|v| parse_iv(&v)),
                })
            } else {
                None
            };
        } else if line.starts_with("#EXT-X-MAP") {
            out.init = attr(line, "URI").and_then(|u| base.join(&u).ok()).map(|u| u.to_string());
        } else if !line.starts_with('#') {
            if let Ok(u) = base.join(line) {
                out.segments.push(MediaSegment {
                    uri: u.to_string(),
                    seq,
                    key: key.clone(),
                });
            }
            seq += 1;
        }
    }
    out
}

/// True when a URL or content type looks like an HLS playlist.
pub fn is_hls(url_or_type: &str) -> bool {
    let s = url_or_type.to_ascii_lowercase();
    s.contains(".m3u8") || s.contains("mpegurl")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_attributes_and_playlists() {
        assert_eq!(
            attr(r#"#EXT-X-KEY:METHOD=AES-128,URI="k.bin?a=1,b=2",IV=0x01"#, "URI").as_deref(),
            Some("k.bin?a=1,b=2")
        );
        let base = Url::parse("https://cdn.test/v/master.m3u8").unwrap();
        let master = "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=800000\nlow.m3u8\n#EXT-X-STREAM-INF:BANDWIDTH=2400000,RESOLUTION=1280x720\nhd/index.m3u8\n";
        assert_eq!(best_variant(&base, master).unwrap().as_str(), "https://cdn.test/v/hd/index.m3u8");

        let media = "#EXTM3U\n#EXT-X-MEDIA-SEQUENCE:7\n#EXT-X-KEY:METHOD=AES-128,URI=\"key\"\n#EXTINF:4,\na.ts\n#EXTINF:4,\nhttps://other/b.ts\n#EXT-X-KEY:METHOD=NONE\nc.ts\n#EXT-X-ENDLIST\n";
        let p = parse_media(&base, media);
        assert_eq!(p.segments.len(), 3);
        assert_eq!(p.segments[0].seq, 7);
        assert_eq!(p.segments[0].key.as_ref().unwrap().uri, "https://cdn.test/v/key");
        assert_eq!(p.segments[1].uri, "https://other/b.ts");
        assert!(p.segments[2].key.is_none());
        assert_eq!(parse_iv("0x000102030405060708090a0b0c0d0e0f").unwrap()[15], 15);
    }
}
