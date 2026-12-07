//! Runs the download list: queue pump, progress, scheduler, post-processing.

use crate::settings::Settings;
use crate::store::{Item, Kind, NewItem, Status, Store};
use crate::tools;
use hue_engine::hls::{find_ffmpeg, is_hls, HlsDownload, HlsHandle, HlsOptions};
use hue_engine::{Download, DownloadHandle, DownloadOptions, Outcome, Progress, RateLimiter, Segment};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};
use tokio::io::AsyncBufReadExt;
use tokio::sync::{broadcast, Notify};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum Start {
    #[default]
    Now,
    Later,
    Schedule,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AddRequest {
    pub url: String,
    #[serde(default)]
    pub mirrors: Vec<String>,
    pub file_name: Option<String>,
    pub dir: Option<PathBuf>,
    pub category: Option<String>,
    pub referer: Option<String>,
    pub cookies: Option<String>,
    #[serde(default)]
    pub headers: Vec<String>,
    pub checksum: Option<String>,
    pub kind: Option<Kind>,
    #[serde(default)]
    pub start: Start,
    pub page_url: Option<String>,
    pub total: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    Added { id: i64 },
    Completed { id: i64, name: String, path: PathBuf },
    Failed { id: i64, name: String, error: String },
    Picks,
    /// A browser download waits for the user to confirm it (`/api/pending/{pending}`).
    Confirm { pending: u64 },
    ShutdownScheduled { seconds: u64 },
    ShutdownCancelled,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PickRequest {
    pub page: Option<String>,
    pub links: Vec<PickLink>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PickLink {
    pub url: String,
    pub name: Option<String>,
}

/// What happened to a download sent by the browser.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum BrowserAdd {
    Added(i64),
    Pending(u64),
}

#[derive(Debug, Clone, Serialize)]
pub struct ItemView {
    #[serde(flatten)]
    pub item: Item,
    pub speed: f64,
    pub eta: Option<u64>,
    pub connections: usize,
    pub segments: Vec<Segment>,
    pub resumable: bool,
}

/// yt-dlp and other external tools report progress through this.
#[derive(Default)]
struct External {
    progress: Mutex<Progress>,
    paused: AtomicBool,
    stop: Notify,
}

#[derive(Clone)]
enum JobHandle {
    Http(DownloadHandle),
    Hls(HlsHandle),
    External(Arc<External>),
}

impl JobHandle {
    fn progress(&self) -> Progress {
        match self {
            JobHandle::Http(h) => h.progress(),
            JobHandle::Hls(h) => h.progress(),
            JobHandle::External(e) => e.progress.lock().unwrap().clone(),
        }
    }
    fn pause(&self) {
        match self {
            JobHandle::Http(h) => h.pause(),
            JobHandle::Hls(h) => h.pause(),
            JobHandle::External(e) => {
                e.paused.store(true, Ordering::SeqCst);
                // notify_one keeps a permit, so a pause during start-up is not lost.
                e.stop.notify_one();
            }
        }
    }
}

struct Job {
    handle: JobHandle,
    last_bytes: u64,
    last_at: Instant,
    speed: f64,
    saved_at: Instant,
}

#[derive(Default)]
struct SchedState {
    started_day: Option<String>,
    stopped_day: Option<String>,
    started_by_scheduler: bool,
    shutdown_at: Option<Instant>,
}

pub struct Inner {
    pub data_dir: PathBuf,
    pub token: String,
    store: Store,
    settings: RwLock<Settings>,
    jobs: Mutex<HashMap<i64, Job>>,
    limiter: Arc<RateLimiter>,
    events: broadcast::Sender<Event>,
    picks: Mutex<Vec<PickRequest>>,
    pending: Mutex<(u64, HashMap<u64, AddRequest>)>,
    sched: Mutex<SchedState>,
    wake: Notify,
    pub client: reqwest::Client,
}

#[derive(Clone)]
pub struct Manager(pub Arc<Inner>);

fn random_token() -> String {
    let mut b = [0u8; 16];
    getrandom::getrandom(&mut b).expect("system randomness");
    b.iter().map(|x| format!("{x:02x}")).collect()
}

impl Manager {
    /// Open (or create) the data folder and start the queue pump.
    /// Must be called inside a tokio runtime.
    pub fn start(data_dir: PathBuf) -> anyhow::Result<Self> {
        std::fs::create_dir_all(&data_dir)?;
        let settings = Settings::load(&data_dir.join("settings.json"));
        let store = Store::open(&data_dir.join("hue.db"))?;
        store.requeue_interrupted();
        let token = std::fs::read_to_string(data_dir.join("api.json"))
            .ok()
            .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
            .and_then(|v| v["token"].as_str().map(str::to_owned))
            .unwrap_or_else(random_token);
        let limiter = Arc::new(RateLimiter::new(settings.speed_limit));
        let client = reqwest::Client::builder()
            .user_agent(hue_engine::USER_AGENT)
            .timeout(Duration::from_secs(30))
            .build()?;
        let mgr = Manager(Arc::new(Inner {
            data_dir,
            token,
            store,
            settings: RwLock::new(settings),
            jobs: Mutex::new(HashMap::new()),
            limiter,
            events: broadcast::channel(256).0,
            picks: Mutex::new(Vec::new()),
            pending: Mutex::new((0, HashMap::new())),
            sched: Mutex::new(SchedState::default()),
            wake: Notify::new(),
            client,
        }));
        let _ = mgr.save_settings();
        let pump = mgr.clone();
        tokio::spawn(async move { pump.pump().await });
        Ok(mgr)
    }

    /// Where the browser host and CLI find the API.
    pub fn write_api_info(&self, port: u16, exe: Option<&Path>) -> std::io::Result<()> {
        let info = serde_json::json!({ "port": port, "token": self.0.token, "exe": exe });
        std::fs::write(self.0.data_dir.join("api.json"), info.to_string())
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.0.events.subscribe()
    }

    fn emit(&self, e: Event) {
        let _ = self.0.events.send(e);
    }

    pub fn settings(&self) -> Settings {
        self.0.settings.read().unwrap().clone()
    }

    fn save_settings(&self) -> std::io::Result<()> {
        self.settings().save(&self.0.data_dir.join("settings.json"))
    }

    pub fn update_settings(&self, new: Settings) -> std::io::Result<()> {
        self.0.limiter.set_rate(new.speed_limit);
        *self.0.settings.write().unwrap() = new;
        self.0.wake.notify_one();
        self.save_settings()
    }

    // ----- adding ---------------------------------------------------------

    pub fn add(&self, req: AddRequest) -> anyhow::Result<i64> {
        let url = req.url.trim().to_owned();
        anyhow::ensure!(
            url.starts_with("http://")
                || url.starts_with("https://")
                || url.starts_with("magnet:")
                || url.starts_with("ftp://"),
            "unsupported link: {url}"
        );
        let s = self.settings();
        let kind = req.kind.unwrap_or_else(|| {
            if url.starts_with("magnet:") || url.split('?').next().unwrap_or("").ends_with(".torrent") {
                Kind::Torrent
            } else if is_hls(&url) {
                Kind::Hls
            } else {
                Kind::Http
            }
        });
        let probe_name = req.file_name.clone().unwrap_or_else(|| url.clone());
        let category = req.category.clone().unwrap_or_else(|| match kind {
            Kind::Hls | Kind::Ytdlp => "video".into(),
            _ => s.category_for(&probe_name),
        });
        let dir = req
            .dir
            .clone()
            .unwrap_or_else(|| s.folder_for(&url, req.file_name.as_deref(), &category));
        let mut headers = req.headers.clone();
        if let Some(r) = req.referer.as_ref().filter(|r| !r.is_empty()) {
            headers.push(format!("Referer: {r}"));
        }
        if let Some(c) = req.cookies.as_ref().filter(|c| !c.is_empty()) {
            headers.push(format!("Cookie: {c}"));
        }
        let (status, queue) = match req.start {
            Start::Now => (Status::Queued, "main"),
            Start::Later => (Status::Paused, "main"),
            Start::Schedule => (Status::Paused, "scheduled"),
        };
        let id = self.0.store.insert(
            &NewItem {
                url,
                mirrors: req.mirrors,
                page_url: req.page_url,
                headers,
                dir,
                file_name: req.file_name,
                category,
                kind,
                checksum: req.checksum.filter(|c| !c.trim().is_empty()),
                queue: queue.into(),
                total: req.total,
            },
            status,
        )?;
        self.emit(Event::Added { id });
        self.0.wake.notify_one();
        Ok(id)
    }

    /// From the browser: if a download is waiting for a fresh link with the
    /// same file name, give it the new URL instead of adding a duplicate.
    /// A download caught by the browser extension. It refreshes an expired
    /// download waiting for a new link, waits for the user's confirmation
    /// (when that is on), or starts right away.
    pub fn add_from_browser(&self, req: AddRequest) -> anyhow::Result<BrowserAdd> {
        if let Some(id) = self.refresh_waiting(&req) {
            return Ok(BrowserAdd::Added(id));
        }
        if self.settings().browser_confirm {
            let mut p = self.0.pending.lock().unwrap();
            p.0 += 1;
            let key = p.0;
            p.1.insert(key, req);
            drop(p);
            self.emit(Event::Confirm { pending: key });
            return Ok(BrowserAdd::Pending(key));
        }
        self.add(req).map(BrowserAdd::Added)
    }

    pub fn pending(&self, key: u64) -> Option<AddRequest> {
        self.0.pending.lock().unwrap().1.get(&key).cloned()
    }

    pub fn take_pending(&self, key: u64) -> Option<AddRequest> {
        self.0.pending.lock().unwrap().1.remove(&key)
    }

    fn refresh_waiting(&self, req: &AddRequest) -> Option<i64> {
        if let Some(name) = req.file_name.as_deref() {
            let waiting = self.0.store.list().into_iter().find(|i| {
                i.status == Status::WaitingRefresh
                    && i.file_name.as_deref().is_some_and(|n| n.eq_ignore_ascii_case(name))
            });
            if let Some(item) = waiting {
                self.0.store.set_url(item.id, &req.url);
                self.0.store.set_status(item.id, Status::Queued, None);
                self.0.wake.notify_one();
                return Some(item.id);
            }
        }
        None
    }

    pub async fn probe(&self, url: &str, headers: &[String]) -> anyhow::Result<serde_json::Value> {
        let s = self.settings();
        if is_hls(url) || url.starts_with("magnet:") {
            let kind = if is_hls(url) { "hls" } else { "torrent" };
            return Ok(serde_json::json!({ "kind": kind, "category": "video",
                "dir": s.folder_for(url, None, "video") }));
        }
        let mut map = reqwest::header::HeaderMap::new();
        for h in headers {
            if let Some((k, v)) = h.split_once(':') {
                if let (Ok(k), Ok(v)) = (
                    reqwest::header::HeaderName::from_bytes(k.trim().as_bytes()),
                    reqwest::header::HeaderValue::from_str(v.trim()),
                ) {
                    map.append(k, v);
                }
            }
        }
        let info = hue_engine::probe(&self.0.client, url, &map).await?;
        let name = info.file_name.clone().unwrap_or_else(|| "download".into());
        let category = s.category_for(&name);
        Ok(serde_json::json!({
            "kind": "http",
            "file_name": name,
            "total": info.total,
            "resumable": info.ranges,
            "category": category,
            "dir": s.folder_for(url, Some(&name), &category),
        }))
    }

    // ----- control --------------------------------------------------------

    pub fn list(&self) -> Vec<ItemView> {
        let jobs = self.0.jobs.lock().unwrap();
        self.0
            .store
            .list()
            .into_iter()
            .map(|mut item| match jobs.get(&item.id) {
                Some(job) => {
                    let p = job.handle.progress();
                    item.downloaded = p.downloaded;
                    item.total = p.total.or(item.total);
                    if p.file_name.is_some() {
                        item.file_name = p.file_name.clone();
                    }
                    let eta = match (item.total, job.speed) {
                        (Some(t), s) if s > 1.0 => Some((t.saturating_sub(p.downloaded) as f64 / s) as u64),
                        _ => None,
                    };
                    ItemView {
                        item,
                        speed: job.speed,
                        eta,
                        connections: p.active_connections,
                        segments: p.segments,
                        resumable: p.resumable,
                    }
                }
                None => ItemView {
                    item,
                    speed: 0.0,
                    eta: None,
                    connections: 0,
                    segments: Vec::new(),
                    resumable: true,
                },
            })
            .collect()
    }

    pub fn get(&self, id: i64) -> Option<ItemView> {
        self.list().into_iter().find(|v| v.item.id == id)
    }

    pub fn pause(&self, id: i64) {
        if let Some(job) = self.0.jobs.lock().unwrap().get(&id) {
            job.handle.pause();
        }
        if let Some(item) = self.0.store.get(id) {
            if matches!(item.status, Status::Queued | Status::Active) {
                self.0.store.set_status(id, Status::Paused, None);
            }
        }
    }

    pub fn resume(&self, id: i64) {
        if let Some(item) = self.0.store.get(id) {
            if item.status != Status::Done {
                self.0.store.set_status(id, Status::Queued, None);
                self.0.wake.notify_one();
            }
        }
    }

    pub fn pause_all(&self) {
        for item in self.0.store.list() {
            if matches!(item.status, Status::Queued | Status::Active) {
                self.pause(item.id);
            }
        }
    }

    pub fn resume_all(&self) {
        for item in self.0.store.list() {
            if matches!(item.status, Status::Paused | Status::Error) {
                self.resume(item.id);
            }
        }
    }

    pub fn remove(&self, id: i64, delete_files: bool) {
        self.pause(id);
        if let Some(item) = self.0.store.get(id) {
            if delete_files {
                if let Some(p) = &item.path {
                    let _ = std::fs::remove_file(p);
                }
                if let Some(name) = &item.file_name {
                    let base = item.dir.join(name);
                    for suffix in [".hue.part", ".hue.json"] {
                        let mut s = base.as_os_str().to_owned();
                        s.push(suffix);
                        let _ = std::fs::remove_file(PathBuf::from(s));
                    }
                    let mut s = base.as_os_str().to_owned();
                    s.push(".hue.parts");
                    let _ = std::fs::remove_dir_all(PathBuf::from(s));
                }
            }
        }
        self.0.store.delete(id);
    }

    pub fn clear_finished(&self) -> usize {
        self.0.store.delete_finished()
    }

    /// Give an expired download a new link and restart it.
    pub fn refresh(&self, id: i64, url: &str) {
        self.0.store.set_url(id, url);
        self.resume(id);
    }

    /// Wait for a fresh link: opens the page so the browser extension can
    /// hand the new URL back (matched by file name).
    pub fn request_refresh(&self, id: i64) {
        self.pause(id);
        self.0.store.set_status(id, Status::WaitingRefresh, None);
        if let Some(page) = self.0.store.get(id).and_then(|i| i.page_url) {
            let _ = opener::open_browser(page);
        }
    }

    pub fn move_to_queue(&self, id: i64, queue: &str) {
        self.0.store.set_queue(id, queue);
    }

    pub fn open_file(&self, id: i64) -> bool {
        self.0.store.get(id).and_then(|i| i.path).is_some_and(|p| opener::open(p).is_ok())
    }

    pub fn open_folder(&self, id: i64) -> bool {
        match self.0.store.get(id) {
            Some(Item { path: Some(p), .. }) => opener::reveal(p).is_ok(),
            Some(item) => opener::open(item.dir).is_ok(),
            None => false,
        }
    }

    pub fn traffic(&self, days: i64) -> Vec<(String, u64)> {
        self.0.store.traffic(days)
    }

    // ----- browser "download all links" picker ----------------------------

    pub fn push_picks(&self, req: PickRequest) {
        self.0.picks.lock().unwrap().push(req);
        self.emit(Event::Picks);
    }

    pub fn take_picks(&self) -> Vec<PickRequest> {
        std::mem::take(&mut *self.0.picks.lock().unwrap())
    }

    // ----- scheduler ------------------------------------------------------

    pub fn start_scheduled(&self) {
        for item in self.0.store.list() {
            if item.queue == "scheduled" && matches!(item.status, Status::Paused | Status::Error) {
                self.resume(item.id);
            }
        }
        self.0.sched.lock().unwrap().started_by_scheduler = true;
    }

    pub fn stop_scheduled(&self) {
        for item in self.0.store.list() {
            if item.queue == "scheduled" && matches!(item.status, Status::Queued | Status::Active) {
                self.pause(item.id);
            }
        }
        self.0.sched.lock().unwrap().started_by_scheduler = false;
    }

    pub fn cancel_shutdown(&self) {
        let mut s = self.0.sched.lock().unwrap();
        s.shutdown_at = None;
        s.started_by_scheduler = false;
        drop(s);
        self.emit(Event::ShutdownCancelled);
    }

    fn scheduler_tick(&self) {
        let s = self.settings().schedule;
        let now = chrono::Local::now();
        let today = now.format("%Y-%m-%d").to_string();
        let hhmm = now.format("%H:%M").to_string();
        let weekday = chrono::Datelike::weekday(&now).num_days_from_sunday() as u8;
        let mut st = self.0.sched.lock().unwrap();

        if let Some(at) = st.shutdown_at {
            if Instant::now() >= at {
                st.shutdown_at = None;
                drop(st);
                shutdown_computer();
                return;
            }
        }
        if !s.enabled || !(s.days.is_empty() || s.days.contains(&weekday)) {
            return;
        }
        if hhmm == s.start && st.started_day.as_deref() != Some(&today) {
            st.started_day = Some(today.clone());
            drop(st);
            self.start_scheduled();
            return;
        }
        if s.stop.as_deref() == Some(hhmm.as_str()) && st.stopped_day.as_deref() != Some(&today) {
            st.stopped_day = Some(today);
            drop(st);
            self.stop_scheduled();
            return;
        }
        if s.shutdown_when_done && st.started_by_scheduler && st.shutdown_at.is_none() {
            let pending = self.0.store.list().into_iter().any(|i| {
                i.queue == "scheduled" && matches!(i.status, Status::Queued | Status::Active)
            });
            if !pending {
                st.shutdown_at = Some(Instant::now() + Duration::from_secs(60));
                st.started_by_scheduler = false;
                drop(st);
                self.emit(Event::ShutdownScheduled { seconds: 60 });
            }
        }
    }

    // ----- the pump -------------------------------------------------------

    async fn pump(self) {
        let mut last_sched = Instant::now() - Duration::from_secs(60);
        loop {
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_millis(500)) => {}
                _ = self.0.wake.notified() => {}
            }
            self.update_speeds();
            self.start_queued();
            if last_sched.elapsed() >= Duration::from_secs(5) {
                last_sched = Instant::now();
                self.scheduler_tick();
            }
        }
    }

    fn update_speeds(&self) {
        let mut traffic = 0;
        let mut jobs = self.0.jobs.lock().unwrap();
        for (id, job) in jobs.iter_mut() {
            let p = job.handle.progress();
            let dt = job.last_at.elapsed().as_secs_f64();
            if dt >= 0.4 {
                let delta = p.downloaded.saturating_sub(job.last_bytes);
                traffic += delta;
                let instant = delta as f64 / dt;
                job.speed = if job.speed == 0.0 { instant } else { job.speed * 0.6 + instant * 0.4 };
                job.last_bytes = p.downloaded;
                job.last_at = Instant::now();
            }
            if job.saved_at.elapsed() >= Duration::from_secs(2) {
                job.saved_at = Instant::now();
                self.0.store.set_progress(*id, p.file_name.as_deref(), p.total, p.downloaded);
            }
        }
        drop(jobs);
        self.0.store.add_traffic(traffic);
    }

    fn start_queued(&self) {
        let max = self.settings().max_active.max(1);
        for item in self.0.store.queued() {
            let running = self.0.jobs.lock().unwrap().len();
            if running >= max {
                break;
            }
            if self.0.jobs.lock().unwrap().contains_key(&item.id) {
                continue;
            }
            self.launch(item);
        }
    }

    fn launch(&self, item: Item) {
        let s = self.settings();
        let mut headers = item.headers.clone();
        if let Some(auth) = tools::auth_header_for(&item.url, &s.login_hosts) {
            headers.push(auth);
        }
        let header_map = to_header_map(&headers);
        let (handle, fut): (JobHandle, std::pin::Pin<Box<dyn std::future::Future<Output = anyhow::Result<Outcome>> + Send>>) =
            match item.kind {
                Kind::Http => {
                    let mut o = DownloadOptions::new(&item.url, &item.dir);
                    o.file_name = item.file_name.clone();
                    o.connections = s.connections.clamp(1, 32);
                    o.headers = header_map;
                    o.proxy = s.proxy.clone().filter(|p| !p.is_empty());
                    o.limiter = self.0.limiter.clone();
                    o.mirrors = item.mirrors.clone();
                    let dl = Download::new(o);
                    let h = JobHandle::Http(dl.handle());
                    (h, Box::pin(async move { Ok(dl.run().await?) }))
                }
                Kind::Hls => {
                    let mut o = HlsOptions::new(&item.url, &item.dir);
                    o.file_name = item.file_name.clone();
                    o.connections = s.connections.clamp(1, 16);
                    o.headers = header_map;
                    o.proxy = s.proxy.clone().filter(|p| !p.is_empty());
                    o.limiter = self.0.limiter.clone();
                    o.ffmpeg = find_ffmpeg();
                    let dl = HlsDownload::new(o);
                    let h = JobHandle::Hls(dl.handle());
                    (h, Box::pin(async move { Ok(dl.run().await?) }))
                }
                Kind::Ytdlp => {
                    let ext = Arc::new(External::default());
                    let exe = s.ytdlp_path.clone().or_else(find_ytdlp);
                    let (url, dir, hdrs, e2) = (item.url.clone(), item.dir.clone(), headers.clone(), ext.clone());
                    (
                        JobHandle::External(ext),
                        Box::pin(async move {
                            let exe = exe.ok_or_else(|| anyhow::anyhow!("yt-dlp is not installed"))?;
                            run_ytdlp(&exe, &url, &dir, &hdrs, &e2).await
                        }),
                    )
                }
                Kind::Torrent => {
                    let ext = Arc::new(External::default());
                    let (url, dir, e2) = (item.url.clone(), item.dir.clone(), ext.clone());
                    (
                        JobHandle::External(ext),
                        Box::pin(async move {
                            let report = |done: u64, total: Option<u64>, peers: usize| {
                                let mut p = e2.progress.lock().unwrap();
                                p.downloaded = done;
                                p.total = total;
                                p.resumable = true;
                                p.active_connections = peers;
                            };
                            crate::torrent::run(&url, &dir, report, &e2.stop).await
                        }),
                    )
                }
            };

        self.0.store.set_status(item.id, Status::Active, None);
        self.0.jobs.lock().unwrap().insert(
            item.id,
            Job {
                handle,
                // Resumed downloads start from what is already on disk.
                last_bytes: item.downloaded,
                last_at: Instant::now(),
                speed: 0.0,
                saved_at: Instant::now(),
            },
        );
        let mgr = self.clone();
        let id = item.id;
        tokio::spawn(async move {
            let result = fut.await;
            let finished_job = mgr.0.jobs.lock().unwrap().remove(&id);
            if let Some(job) = finished_job {
                let p = job.handle.progress();
                // Bytes since the last speed tick still count as traffic.
                mgr.0.store.add_traffic(p.downloaded.saturating_sub(job.last_bytes));
                mgr.0.store.set_progress(id, p.file_name.as_deref(), p.total, p.downloaded);
            }
            mgr.finish(id, result).await;
            mgr.0.wake.notify_one();
        });
    }

    async fn finish(&self, id: i64, result: anyhow::Result<Outcome>) {
        let Some(item) = self.0.store.get(id) else { return };
        let name = item.file_name.clone().unwrap_or_else(|| item.url.clone());
        match result {
            Ok(Outcome::Completed(path)) => {
                let s = self.settings();
                let checksum = item.checksum.clone();
                let p2 = path.clone();
                let verified = tokio::task::spawn_blocking(move || match checksum {
                    Some(c) => tools::verify_checksum(&p2, &c).unwrap_or(false),
                    None => true,
                })
                .await
                .unwrap_or(false);
                if !verified {
                    let msg = "checksum mismatch";
                    self.0.store.set_status(id, Status::Error, Some(msg));
                    self.emit(Event::Failed { id, name, error: msg.into() });
                    return;
                }
                let size = disk_size(&path);
                self.0.store.set_done(id, &path, size);
                if s.auto_extract {
                    let (p2, del) = (path.clone(), s.delete_archive_after_extract);
                    tokio::task::spawn_blocking(move || {
                        if let Ok(Some(_)) = tools::extract_zip(&p2) {
                            if del {
                                let _ = std::fs::remove_file(&p2);
                            }
                        }
                    });
                }
                if let Some(cmd) = s.scan_command.as_ref().filter(|c| !c.trim().is_empty()) {
                    run_scan(cmd, &path);
                }
                let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or(name);
                self.emit(Event::Completed { id, name, path });
            }
            Ok(Outcome::Paused) => {
                if self.0.store.get(id).is_some_and(|i| i.status == Status::Active) {
                    self.0.store.set_status(id, Status::Paused, None);
                }
            }
            Err(e) => {
                let msg = e.to_string();
                tracing::warn!(id, error = %msg, "download failed");
                self.0.store.set_status(id, Status::Error, Some(&msg));
                self.emit(Event::Failed { id, name, error: msg });
            }
        }
    }
}

/// Size of a file, or of everything inside a folder (multi-file torrents).
fn disk_size(path: &Path) -> u64 {
    match std::fs::metadata(path) {
        Ok(m) if m.is_dir() => std::fs::read_dir(path)
            .map(|rd| rd.flatten().map(|e| disk_size(&e.path())).sum())
            .unwrap_or(0),
        Ok(m) => m.len(),
        Err(_) => 0,
    }
}

fn to_header_map(lines: &[String]) -> reqwest::header::HeaderMap {
    let mut map = reqwest::header::HeaderMap::new();
    for h in lines {
        if let Some((k, v)) = h.split_once(':') {
            if let (Ok(k), Ok(v)) = (
                reqwest::header::HeaderName::from_bytes(k.trim().as_bytes()),
                reqwest::header::HeaderValue::from_str(v.trim()),
            ) {
                map.append(k, v);
            }
        }
    }
    map
}

pub fn find_ytdlp() -> Option<PathBuf> {
    let exe = if cfg!(windows) { "yt-dlp.exe" } else { "yt-dlp" };
    std::env::var_os("PATH").and_then(|paths| {
        std::env::split_paths(&paths).map(|p| p.join(exe)).find(|p| p.is_file())
    })
}

fn no_window(cmd: &mut tokio::process::Command) {
    #[cfg(windows)]
    {
        cmd.creation_flags(0x0800_0000);
    }
    let _ = cmd;
}

async fn run_ytdlp(exe: &Path, url: &str, dir: &Path, headers: &[String], ext: &External) -> anyhow::Result<Outcome> {
    tokio::fs::create_dir_all(dir).await?;
    let mut cmd = tokio::process::Command::new(exe);
    cmd.args(["--newline", "--no-colors", "--quiet", "--progress", "--no-simulate", "--no-playlist"])
        .arg("-o")
        .arg(dir.join("%(title).150B.%(ext)s"))
        .args([
            "--progress-template",
            "download:HUEPROG %(progress.downloaded_bytes)s %(progress.total_bytes)s %(progress.total_bytes_estimate)s",
            "--print",
            "after_move:HUEFILE %(filepath)s",
        ]);
    for h in headers {
        cmd.arg("--add-header").arg(h);
    }
    cmd.arg(url)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    no_window(&mut cmd);
    let mut child = cmd.spawn()?;
    let mut lines = tokio::io::BufReader::new(child.stdout.take().unwrap()).lines();
    let mut stderr = child.stderr.take().unwrap();
    let mut file = None;
    loop {
        tokio::select! {
            line = lines.next_line() => match line? {
                Some(l) => {
                    if let Some(rest) = l.strip_prefix("HUEPROG ") {
                        let nums: Vec<Option<u64>> = rest.split_whitespace().map(|v| v.parse::<f64>().ok().map(|f| f as u64)).collect();
                        let mut p = ext.progress.lock().unwrap();
                        p.downloaded = nums.first().copied().flatten().unwrap_or(p.downloaded);
                        p.total = nums.get(1).copied().flatten().or(nums.get(2).copied().flatten());
                        p.resumable = true;
                        p.active_connections = 1;
                    } else if let Some(rest) = l.strip_prefix("HUEFILE ") {
                        file = Some(PathBuf::from(rest.trim()));
                    }
                }
                None => break,
            },
            _ = ext.stop.notified() => {
                let _ = child.kill().await;
                return Ok(Outcome::Paused);
            }
        }
    }
    let status = child.wait().await?;
    if ext.paused.load(Ordering::SeqCst) {
        return Ok(Outcome::Paused);
    }
    match (status.success(), file) {
        (true, Some(f)) => Ok(Outcome::Completed(f)),
        _ => {
            let mut err = String::new();
            let _ = tokio::io::AsyncReadExt::read_to_string(&mut stderr, &mut err).await;
            let last = err.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("yt-dlp failed");
            anyhow::bail!("{last}")
        }
    }
}

fn run_scan(template: &str, file: &Path) {
    let cmdline = template.replace("{file}", &format!("\"{}\"", file.display()));
    let mut cmd = if cfg!(windows) {
        let mut c = tokio::process::Command::new("cmd");
        c.arg("/C").arg(cmdline);
        c
    } else {
        let mut c = tokio::process::Command::new("sh");
        c.arg("-c").arg(cmdline);
        c
    };
    no_window(&mut cmd);
    let _ = cmd.spawn();
}

fn shutdown_computer() {
    let mut cmd = if cfg!(windows) {
        let mut c = std::process::Command::new("shutdown");
        c.args(["/s", "/t", "0"]);
        c
    } else if cfg!(target_os = "macos") {
        let mut c = std::process::Command::new("osascript");
        c.args(["-e", "tell application \"System Events\" to shut down"]);
        c
    } else {
        let mut c = std::process::Command::new("systemctl");
        c.arg("poweroff");
        c
    };
    let _ = cmd.spawn();
}
