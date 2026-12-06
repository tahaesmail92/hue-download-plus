//! The download itself: dynamic segmentation, resume, retries, speed limit.
//!
//! Dynamic segmentation: the file starts as N equal segments, one per
//! connection. When a connection finishes its segment it takes the segment
//! with the most bytes left, cuts it in half at its current position and
//! downloads the second half. The connection that owned the original segment
//! simply stops at the new, earlier end. No bytes are fetched twice and fast
//! connections keep working until the very end.

use crate::error::{Error, Result};
use crate::limiter::RateLimiter;
use crate::probe::{parse_content_range_start, probe, sanitize, ProbeInfo};
use crate::state::{initial_segments, SavedState, Segment};
use futures::StreamExt;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue, CONTENT_RANGE, RANGE, RETRY_AFTER};
use reqwest::{Client, StatusCode};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncSeekExt, AsyncWriteExt};
use tokio::task::JoinSet;

#[derive(Clone)]
pub struct DownloadOptions {
    pub url: String,
    /// Folder to save into.
    pub dir: PathBuf,
    /// Overrides the name the server suggests.
    pub file_name: Option<String>,
    /// Parallel connections (IDM default is 8).
    pub connections: usize,
    /// A segment is only cut in two when both halves get at least this many bytes.
    pub min_split: u64,
    /// Failed attempts in a row before a segment gives up.
    pub max_retries: u32,
    pub headers: HeaderMap,
    /// `http://`, `https://` or `socks5://` proxy.
    pub proxy: Option<String>,
    pub limiter: Arc<RateLimiter>,
    /// Other URLs of the very same file; segments are spread over all of them.
    pub mirrors: Vec<String>,
}

impl DownloadOptions {
    pub fn new(url: impl Into<String>, dir: impl Into<PathBuf>) -> Self {
        Self {
            url: url.into(),
            dir: dir.into(),
            file_name: None,
            connections: 8,
            min_split: 512 * 1024,
            max_retries: 10,
            headers: HeaderMap::new(),
            proxy: None,
            limiter: Arc::new(RateLimiter::unlimited()),
            mirrors: Vec::new(),
        }
    }

    /// Add a raw `Name: value` header (cookies, referer, auth...).
    pub fn header(mut self, line: &str) -> Result<Self> {
        let (name, value) = line
            .split_once(':')
            .ok_or_else(|| Error::Header(line.to_owned()))?;
        let name = HeaderName::from_bytes(name.trim().as_bytes())
            .map_err(|_| Error::Header(line.to_owned()))?;
        let value = HeaderValue::from_str(value.trim()).map_err(|_| Error::Header(line.to_owned()))?;
        self.headers.append(name, value);
        Ok(self)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Completed(PathBuf),
    /// Stopped by [`DownloadHandle::pause`]; run the same download again to resume.
    Paused,
}

#[derive(Debug, Clone, Default)]
pub struct Progress {
    pub file_name: Option<String>,
    pub total: Option<u64>,
    pub downloaded: u64,
    pub resumable: bool,
    pub active_connections: usize,
    pub segments: Vec<Segment>,
    /// How many times a running segment was cut in two.
    pub splits: u32,
}

#[derive(Default)]
struct Inner {
    file_name: Option<String>,
    total: Option<u64>,
    resumable: bool,
    segments: Vec<Segment>,
    active: Vec<bool>,
    splits: u32,
    /// Bytes written when the server does not support ranges.
    streamed: u64,
}

#[derive(Default)]
struct Shared {
    inner: Mutex<Inner>,
    paused: AtomicBool,
    /// Connections the server tolerates; lowered when it answers 429/503.
    max_conns: AtomicUsize,
}

/// Cheap clone to watch or pause a running download from another task.
#[derive(Clone)]
pub struct DownloadHandle {
    shared: Arc<Shared>,
}

impl DownloadHandle {
    pub fn pause(&self) {
        self.shared.paused.store(true, Ordering::SeqCst);
    }

    pub fn progress(&self) -> Progress {
        let inner = self.shared.inner.lock().unwrap();
        let downloaded = if inner.resumable {
            inner.segments.iter().map(|s| s.done.min(s.end - s.start)).sum()
        } else {
            inner.streamed
        };
        Progress {
            file_name: inner.file_name.clone(),
            total: inner.total,
            downloaded,
            resumable: inner.resumable,
            active_connections: inner.active.iter().filter(|a| **a).count(),
            segments: inner.segments.clone(),
            splits: inner.splits,
        }
    }
}

pub struct Download {
    opts: DownloadOptions,
    shared: Arc<Shared>,
}

struct Ctx {
    client: Client,
    /// Primary URL first, then mirrors serving the same file.
    urls: Vec<String>,
    headers: HeaderMap,
    part: PathBuf,
    min_split: u64,
    max_retries: u32,
    limiter: Arc<RateLimiter>,
    shared: Arc<Shared>,
}

impl Download {
    pub fn new(opts: DownloadOptions) -> Self {
        Self {
            opts,
            shared: Arc::new(Shared::default()),
        }
    }

    pub fn handle(&self) -> DownloadHandle {
        DownloadHandle {
            shared: self.shared.clone(),
        }
    }

    pub async fn run(self) -> Result<Outcome> {
        let opts = &self.opts;
        let client = build_client(opts.proxy.as_deref())?;

        let info = probe(&client, &opts.url, &opts.headers).await?;
        let name = opts
            .file_name
            .as_deref()
            .and_then(sanitize)
            .or_else(|| info.file_name.clone())
            .unwrap_or_else(|| "download".to_owned());
        tokio::fs::create_dir_all(&opts.dir).await?;
        let out = pick_output(&opts.dir, &name);
        let part = with_suffix(&out, ".hue.part");
        let state_path = with_suffix(&out, ".hue.json");
        {
            let mut inner = self.shared.inner.lock().unwrap();
            inner.file_name = out.file_name().map(|n| n.to_string_lossy().into_owned());
            inner.total = info.total;
        }

        let ctx = Arc::new(Ctx {
            client,
            urls: std::iter::once(info.final_url.clone())
                .chain(opts.mirrors.iter().cloned())
                .collect(),
            headers: opts.headers.clone(),
            part: part.clone(),
            min_split: opts.min_split.max(1),
            max_retries: opts.max_retries,
            limiter: opts.limiter.clone(),
            shared: self.shared.clone(),
        });

        let finished = match (info.ranges, info.total) {
            (true, Some(total)) if total > 0 => {
                self.run_segmented(ctx, &info, total, &state_path).await?
            }
            _ => self.run_single(ctx).await?,
        };
        if !finished {
            return Ok(Outcome::Paused);
        }

        tokio::fs::rename(&part, &out)
            .await
            .map_err(|source| Error::Finish {
                path: out.clone(),
                source,
            })?;
        let _ = tokio::fs::remove_file(&state_path).await;
        Ok(Outcome::Completed(out))
    }

    /// Returns `false` when paused.
    async fn run_segmented(
        &self,
        ctx: Arc<Ctx>,
        info: &ProbeInfo,
        total: u64,
        state_path: &Path,
    ) -> Result<bool> {
        let saved = SavedState::load(state_path).filter(|s| {
            s.total == total && (s.etag.is_none() || info.etag.is_none() || s.etag == info.etag)
        });
        let segments = match saved {
            Some(s) if ctx.part.exists() => s.segments,
            _ => {
                let file = tokio::fs::File::create(&ctx.part).await?;
                file.set_len(total).await?;
                let by_size = (total / ctx.min_split).max(1) as usize;
                initial_segments(total, self.opts.connections.max(1).min(by_size))
            }
        };
        {
            let mut inner = self.shared.inner.lock().unwrap();
            inner.resumable = true;
            inner.active = vec![false; segments.len()];
            inner.segments = segments;
        }
        let snapshot = |shared: &Shared| SavedState {
            version: SavedState::VERSION,
            url: self.opts.url.clone(),
            total,
            etag: info.etag.clone(),
            segments: shared.inner.lock().unwrap().segments.clone(),
        };
        snapshot(&self.shared).save(state_path)?;

        self.shared
            .max_conns
            .store(self.opts.connections.max(1), Ordering::SeqCst);
        let mut workers = JoinSet::new();
        for _ in 0..self.opts.connections.max(1) {
            workers.spawn(worker(ctx.clone()));
        }

        let mut first_error = None;
        let mut ticker = tokio::time::interval(Duration::from_secs(1));
        ticker.tick().await;
        loop {
            tokio::select! {
                joined = workers.join_next() => match joined {
                    None => break,
                    Some(Ok(Ok(()))) => {}
                    Some(Ok(Err(e))) => {
                        // Stop the others too; progress is kept for a resume.
                        self.shared.paused.store(true, Ordering::SeqCst);
                        first_error.get_or_insert(e);
                    }
                    Some(Err(join)) => {
                        self.shared.paused.store(true, Ordering::SeqCst);
                        first_error.get_or_insert(Error::Io(std::io::Error::other(join.to_string())));
                    }
                },
                _ = ticker.tick() => { let _ = snapshot(&self.shared).save(state_path); }
            }
        }

        let remaining: u64 = self
            .shared
            .inner
            .lock()
            .unwrap()
            .segments
            .iter()
            .map(Segment::remaining)
            .sum();
        if remaining == 0 {
            return Ok(true);
        }
        snapshot(&self.shared).save(state_path)?;
        match first_error {
            Some(e) => Err(e),
            None if self.shared.paused.load(Ordering::SeqCst) => Ok(false),
            None => Err(Error::Incomplete),
        }
    }

    /// One plain stream for servers without range support. Not resumable.
    async fn run_single(&self, ctx: Arc<Ctx>) -> Result<bool> {
        let resp = ctx
            .client
            .get(&ctx.urls[0])
            .headers(ctx.headers.clone())
            .send()
            .await?;
        if !resp.status().is_success() {
            return Err(Error::Status(resp.status().as_u16()));
        }
        let expected = resp.content_length();
        let mut file = tokio::fs::File::create(&ctx.part).await?;
        let mut stream = resp.bytes_stream();
        let mut written = 0u64;
        while let Some(chunk) = stream.next().await {
            if self.shared.paused.load(Ordering::SeqCst) {
                file.flush().await?;
                return Ok(false);
            }
            let chunk = chunk?;
            ctx.limiter.acquire(chunk.len()).await;
            file.write_all(&chunk).await?;
            written += chunk.len() as u64;
            self.shared.inner.lock().unwrap().streamed = written;
        }
        file.flush().await?;
        if let Some(expected) = expected {
            if expected != written {
                return Err(Error::SizeMismatch { expected, got: written });
            }
        }
        Ok(true)
    }
}

/// One connection: claim a segment (or split the biggest one), fetch it, repeat.
async fn worker(ctx: Arc<Ctx>) -> Result<()> {
    loop {
        if ctx.shared.paused.load(Ordering::SeqCst) {
            return Ok(());
        }
        let Some(idx) = claim(&ctx) else {
            return Ok(());
        };
        let result = fetch_segment(&ctx, idx).await;
        ctx.shared.inner.lock().unwrap().active[idx] = false;
        match result {
            // The server wants fewer connections: this one retires and the
            // others pick its segment up.
            Err(Error::Throttled { .. }) if others_active(&ctx, idx) => {
                {
                    // Under the segment lock so two retiring workers can't race.
                    let _inner = ctx.shared.inner.lock().unwrap();
                    let m = ctx.shared.max_conns.load(Ordering::SeqCst);
                    ctx.shared.max_conns.store(m.saturating_sub(1).max(1), Ordering::SeqCst);
                }
                tracing::debug!("server throttled us, dropping one connection");
                return Ok(());
            }
            other => other?,
        }
    }
}

fn others_active(ctx: &Ctx, idx: usize) -> bool {
    let inner = ctx.shared.inner.lock().unwrap();
    inner.active.iter().enumerate().any(|(i, a)| *a && i != idx)
}

fn claim(ctx: &Ctx) -> Option<usize> {
    let mut guard = ctx.shared.inner.lock().unwrap();
    let inner = &mut *guard;
    if inner.active.iter().filter(|a| **a).count() >= ctx.shared.max_conns.load(Ordering::SeqCst) {
        return None;
    }
    if let Some(idx) =
        (0..inner.segments.len()).find(|&i| !inner.active[i] && inner.segments[i].remaining() > 0)
    {
        inner.active[idx] = true;
        return Some(idx);
    }
    // Nothing idle left: cut the busiest segment in half.
    let (big, remaining) = inner
        .segments
        .iter()
        .enumerate()
        .map(|(i, s)| (i, s.remaining()))
        .max_by_key(|(_, r)| *r)?;
    if remaining < ctx.min_split * 2 {
        return None;
    }
    let mid = inner.segments[big].pos() + remaining / 2;
    let end = inner.segments[big].end;
    inner.segments[big].end = mid;
    inner.segments.push(Segment::new(mid, end));
    inner.active.push(true);
    inner.splits += 1;
    Some(inner.segments.len() - 1)
}

async fn fetch_segment(ctx: &Ctx, idx: usize) -> Result<()> {
    let mut failures = 0u32;
    loop {
        let before = {
            let inner = ctx.shared.inner.lock().unwrap();
            inner.segments[idx].pos()
        };
        if ctx.shared.paused.load(Ordering::SeqCst) {
            return Ok(());
        }
        // Spread segments over mirrors; move to the next one after a failure.
        let url = &ctx.urls[(idx + failures as usize) % ctx.urls.len()];
        match fetch_range(ctx, idx, url).await {
            Ok(()) => return Ok(()),
            Err(e @ Error::Throttled { .. }) if others_active(ctx, idx) => return Err(e),
            Err(e) if e.is_transient() => {
                let after = ctx.shared.inner.lock().unwrap().segments[idx].pos();
                failures = if after > before { 1 } else { failures + 1 };
                if failures > ctx.max_retries {
                    return Err(e);
                }
                tracing::debug!(segment = idx, attempt = failures, error = %e, "retrying");
                let backoff = match e {
                    Error::Throttled { retry_after: Some(secs) } => Duration::from_secs(secs.min(60)),
                    _ => Duration::from_millis(250 * 2u64.pow(failures.min(6))).min(Duration::from_secs(10)),
                };
                tokio::time::sleep(backoff).await;
            }
            Err(e) => return Err(e),
        }
    }
}

/// Fetch from the segment's current position until its (possibly shrinking) end.
async fn fetch_range(ctx: &Ctx, idx: usize, url: &str) -> Result<()> {
    let (pos, end) = {
        let inner = ctx.shared.inner.lock().unwrap();
        let s = &inner.segments[idx];
        (s.pos(), s.end)
    };
    if pos >= end {
        return Ok(());
    }
    let resp = ctx
        .client
        .get(url)
        .headers(ctx.headers.clone())
        .header(RANGE, format!("bytes={}-{}", pos, end - 1))
        .send()
        .await?;
    let status = resp.status();
    if status == StatusCode::TOO_MANY_REQUESTS || status == StatusCode::SERVICE_UNAVAILABLE {
        let retry_after = resp
            .headers()
            .get(RETRY_AFTER)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.trim().parse().ok());
        return Err(Error::Throttled { retry_after });
    }
    if status != StatusCode::PARTIAL_CONTENT {
        return Err(if resp.status().is_success() {
            Error::RangeIgnored
        } else {
            Error::Status(resp.status().as_u16())
        });
    }
    let start = resp
        .headers()
        .get(CONTENT_RANGE)
        .and_then(|v| v.to_str().ok())
        .and_then(parse_content_range_start);
    if start != Some(pos) {
        return Err(Error::RangeIgnored);
    }

    let mut file = tokio::fs::OpenOptions::new().write(true).open(&ctx.part).await?;
    file.seek(std::io::SeekFrom::Start(pos)).await?;
    let mut stream = resp.bytes_stream();
    loop {
        if ctx.shared.paused.load(Ordering::SeqCst) {
            file.flush().await?;
            return Ok(());
        }
        let Some(chunk) = stream.next().await else {
            file.flush().await?;
            let inner = ctx.shared.inner.lock().unwrap();
            return if inner.segments[idx].remaining() == 0 {
                Ok(())
            } else {
                Err(Error::Incomplete)
            };
        };
        let chunk = match chunk {
            Ok(c) => c,
            Err(e) => {
                file.flush().await?;
                return Err(e.into());
            }
        };
        ctx.limiter.acquire(chunk.len()).await;
        // Claim the bytes under the lock, so a split never lands inside them.
        let (take, reached_end) = {
            let mut inner = ctx.shared.inner.lock().unwrap();
            let seg = &mut inner.segments[idx];
            let take = (chunk.len() as u64).min(seg.remaining()) as usize;
            seg.done += take as u64;
            (take, seg.remaining() == 0)
        };
        if let Err(e) = file.write_all(&chunk[..take]).await {
            ctx.shared.inner.lock().unwrap().segments[idx].done -= take as u64;
            return Err(e.into());
        }
        if reached_end {
            file.flush().await?;
            return Ok(());
        }
    }
}

pub(crate) fn build_client(proxy: Option<&str>) -> Result<Client> {
    let mut builder = Client::builder()
        .user_agent(crate::USER_AGENT)
        .connect_timeout(Duration::from_secs(15))
        .read_timeout(Duration::from_secs(30));
    if let Some(proxy) = proxy {
        builder = builder.proxy(reqwest::Proxy::all(proxy)?);
    }
    Ok(builder.build()?)
}

pub(crate) fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(suffix);
    PathBuf::from(s)
}

/// Keep the name if it is free or has an unfinished download to resume;
/// otherwise `name (1).ext`, `name (2).ext`, ...
pub(crate) fn pick_output(dir: &Path, name: &str) -> PathBuf {
    let taken = |p: &Path| p.exists() && !with_suffix(p, ".hue.part").exists();
    let first = dir.join(name);
    if !taken(&first) {
        return first;
    }
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s, format!(".{e}")),
        _ => (name, String::new()),
    };
    (1..)
        .map(|i| dir.join(format!("{stem} ({i}){ext}")))
        .find(|p| !taken(p))
        .unwrap()
}
