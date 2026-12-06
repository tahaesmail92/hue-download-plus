//! SQLite list of downloads plus daily traffic totals.

use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Queued,
    Active,
    Paused,
    Done,
    Error,
    /// Link expired; waiting for the browser to hand over a fresh one.
    WaitingRefresh,
}

impl Status {
    fn as_str(self) -> &'static str {
        match self {
            Status::Queued => "queued",
            Status::Active => "active",
            Status::Paused => "paused",
            Status::Done => "done",
            Status::Error => "error",
            Status::WaitingRefresh => "waiting_refresh",
        }
    }
    fn parse(s: &str) -> Self {
        match s {
            "queued" => Status::Queued,
            "active" => Status::Active,
            "done" => Status::Done,
            "error" => Status::Error,
            "waiting_refresh" => Status::WaitingRefresh,
            _ => Status::Paused,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    #[default]
    Http,
    Hls,
    /// Handed to yt-dlp (DASH and sites with their own players).
    Ytdlp,
    Torrent,
}

impl Kind {
    fn as_str(self) -> &'static str {
        match self {
            Kind::Http => "http",
            Kind::Hls => "hls",
            Kind::Ytdlp => "ytdlp",
            Kind::Torrent => "torrent",
        }
    }
    fn parse(s: &str) -> Self {
        match s {
            "hls" => Kind::Hls,
            "ytdlp" => Kind::Ytdlp,
            "torrent" => Kind::Torrent,
            _ => Kind::Http,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct NewItem {
    pub url: String,
    #[serde(default)]
    pub mirrors: Vec<String>,
    pub page_url: Option<String>,
    /// Raw `Name: value` header lines (cookies, referer, auth).
    #[serde(default)]
    pub headers: Vec<String>,
    pub dir: PathBuf,
    pub file_name: Option<String>,
    pub category: String,
    #[serde(default)]
    pub kind: Kind,
    /// `sha256:…`, `sha1:…` or `md5:…`
    pub checksum: Option<String>,
    /// "main" starts by itself, "scheduled" waits for the scheduler.
    pub queue: String,
    pub total: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Item {
    pub id: i64,
    pub url: String,
    pub mirrors: Vec<String>,
    pub page_url: Option<String>,
    pub headers: Vec<String>,
    pub dir: PathBuf,
    pub file_name: Option<String>,
    pub category: String,
    pub kind: Kind,
    pub checksum: Option<String>,
    pub queue: String,
    pub status: Status,
    pub total: Option<u64>,
    pub downloaded: u64,
    pub error: Option<String>,
    pub path: Option<PathBuf>,
    pub created_at: i64,
    pub finished_at: Option<i64>,
}

pub struct Store {
    db: Mutex<Connection>,
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

fn row_to_item(r: &Row) -> rusqlite::Result<Item> {
    let json_list = |s: String| serde_json::from_str::<Vec<String>>(&s).unwrap_or_default();
    Ok(Item {
        id: r.get("id")?,
        url: r.get("url")?,
        mirrors: json_list(r.get("mirrors")?),
        page_url: r.get("page_url")?,
        headers: json_list(r.get("headers")?),
        dir: PathBuf::from(r.get::<_, String>("dir")?),
        file_name: r.get("file_name")?,
        category: r.get("category")?,
        kind: Kind::parse(&r.get::<_, String>("kind")?),
        checksum: r.get("checksum")?,
        queue: r.get("queue")?,
        status: Status::parse(&r.get::<_, String>("status")?),
        total: r.get::<_, Option<i64>>("total")?.map(|v| v as u64),
        downloaded: r.get::<_, i64>("downloaded")? as u64,
        error: r.get("error")?,
        path: r.get::<_, Option<String>>("path")?.map(PathBuf::from),
        created_at: r.get("created_at")?,
        finished_at: r.get("finished_at")?,
    })
}

impl Store {
    pub fn open(path: &Path) -> rusqlite::Result<Self> {
        let db = Connection::open(path)?;
        Self::init(db)
    }

    pub fn in_memory() -> rusqlite::Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(db: Connection) -> rusqlite::Result<Self> {
        db.execute_batch(
            "PRAGMA journal_mode=WAL;
             CREATE TABLE IF NOT EXISTS downloads (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                url TEXT NOT NULL,
                mirrors TEXT NOT NULL DEFAULT '[]',
                page_url TEXT,
                headers TEXT NOT NULL DEFAULT '[]',
                dir TEXT NOT NULL,
                file_name TEXT,
                category TEXT NOT NULL DEFAULT 'other',
                kind TEXT NOT NULL DEFAULT 'http',
                checksum TEXT,
                queue TEXT NOT NULL DEFAULT 'main',
                status TEXT NOT NULL,
                total INTEGER,
                downloaded INTEGER NOT NULL DEFAULT 0,
                error TEXT,
                path TEXT,
                created_at INTEGER NOT NULL,
                finished_at INTEGER
             );
             CREATE TABLE IF NOT EXISTS traffic (day TEXT PRIMARY KEY, bytes INTEGER NOT NULL);",
        )?;
        Ok(Self { db: Mutex::new(db) })
    }

    pub fn insert(&self, item: &NewItem, status: Status) -> rusqlite::Result<i64> {
        let db = self.db.lock().unwrap();
        db.execute(
            "INSERT INTO downloads (url, mirrors, page_url, headers, dir, file_name, category, kind, checksum, queue, status, total, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            params![
                item.url,
                serde_json::to_string(&item.mirrors).unwrap(),
                item.page_url,
                serde_json::to_string(&item.headers).unwrap(),
                item.dir.to_string_lossy(),
                item.file_name,
                item.category,
                item.kind.as_str(),
                item.checksum,
                item.queue,
                status.as_str(),
                item.total.map(|v| v as i64),
                now(),
            ],
        )?;
        Ok(db.last_insert_rowid())
    }

    pub fn list(&self) -> Vec<Item> {
        let db = self.db.lock().unwrap();
        let mut stmt = db.prepare("SELECT * FROM downloads ORDER BY id DESC").unwrap();
        stmt.query_map([], row_to_item).unwrap().filter_map(Result::ok).collect()
    }

    pub fn get(&self, id: i64) -> Option<Item> {
        let db = self.db.lock().unwrap();
        db.query_row("SELECT * FROM downloads WHERE id = ?1", [id], row_to_item)
            .optional()
            .ok()
            .flatten()
    }

    pub fn set_status(&self, id: i64, status: Status, error: Option<&str>) {
        let db = self.db.lock().unwrap();
        let _ = db.execute(
            "UPDATE downloads SET status = ?2, error = ?3 WHERE id = ?1",
            params![id, status.as_str(), error],
        );
    }

    pub fn set_progress(&self, id: i64, file_name: Option<&str>, total: Option<u64>, downloaded: u64) {
        let db = self.db.lock().unwrap();
        let _ = db.execute(
            "UPDATE downloads SET file_name = COALESCE(?2, file_name), total = COALESCE(?3, total), downloaded = ?4 WHERE id = ?1",
            params![id, file_name, total.map(|v| v as i64), downloaded as i64],
        );
    }

    pub fn set_done(&self, id: i64, path: &Path, size: u64) {
        let db = self.db.lock().unwrap();
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned());
        let _ = db.execute(
            "UPDATE downloads SET status = 'done', error = NULL, path = ?2, file_name = ?3, total = ?4, downloaded = ?4, finished_at = ?5 WHERE id = ?1",
            params![id, path.to_string_lossy(), name, size as i64, now()],
        );
    }

    pub fn set_url(&self, id: i64, url: &str) {
        let db = self.db.lock().unwrap();
        let _ = db.execute("UPDATE downloads SET url = ?2 WHERE id = ?1", params![id, url]);
    }

    pub fn set_queue(&self, id: i64, queue: &str) {
        let db = self.db.lock().unwrap();
        let _ = db.execute("UPDATE downloads SET queue = ?2 WHERE id = ?1", params![id, queue]);
    }

    pub fn delete(&self, id: i64) {
        let db = self.db.lock().unwrap();
        let _ = db.execute("DELETE FROM downloads WHERE id = ?1", [id]);
    }

    pub fn delete_finished(&self) -> usize {
        let db = self.db.lock().unwrap();
        db.execute("DELETE FROM downloads WHERE status = 'done'", []).unwrap_or(0)
    }

    /// Oldest queued items first.
    pub fn queued(&self) -> Vec<Item> {
        let db = self.db.lock().unwrap();
        let mut stmt = db
            .prepare("SELECT * FROM downloads WHERE status = 'queued' ORDER BY id ASC")
            .unwrap();
        stmt.query_map([], row_to_item).unwrap().filter_map(Result::ok).collect()
    }

    /// Items that were running when the app closed go back to the queue.
    pub fn requeue_interrupted(&self) {
        let db = self.db.lock().unwrap();
        let _ = db.execute("UPDATE downloads SET status = 'queued' WHERE status = 'active'", []);
    }

    pub fn add_traffic(&self, bytes: u64) {
        if bytes == 0 {
            return;
        }
        let day = chrono::Local::now().format("%Y-%m-%d").to_string();
        let db = self.db.lock().unwrap();
        let _ = db.execute(
            "INSERT INTO traffic (day, bytes) VALUES (?1, ?2)
             ON CONFLICT(day) DO UPDATE SET bytes = bytes + excluded.bytes",
            params![day, bytes as i64],
        );
    }

    /// Last `days` days, oldest first.
    pub fn traffic(&self, days: i64) -> Vec<(String, u64)> {
        let since = (chrono::Local::now() - chrono::Duration::days(days - 1))
            .format("%Y-%m-%d")
            .to_string();
        let db = self.db.lock().unwrap();
        let mut stmt = db
            .prepare("SELECT day, bytes FROM traffic WHERE day >= ?1 ORDER BY day ASC")
            .unwrap();
        stmt.query_map([since], |r| Ok((r.get(0)?, r.get::<_, i64>(1)? as u64)))
            .unwrap()
            .filter_map(Result::ok)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let s = Store::in_memory().unwrap();
        let id = s
            .insert(
                &NewItem {
                    url: "https://x/a.zip".into(),
                    mirrors: vec!["https://y/a.zip".into()],
                    dir: "/tmp".into(),
                    category: "compressed".into(),
                    queue: "main".into(),
                    ..Default::default()
                },
                Status::Queued,
            )
            .unwrap();
        assert_eq!(s.queued().len(), 1);
        s.set_progress(id, Some("a.zip"), Some(100), 40);
        s.set_status(id, Status::Active, None);
        s.requeue_interrupted();
        let it = s.get(id).unwrap();
        assert_eq!(it.status, Status::Queued);
        assert_eq!(it.mirrors, vec!["https://y/a.zip".to_string()]);
        assert_eq!((it.total, it.downloaded), (Some(100), 40));
        s.add_traffic(500);
        s.add_traffic(250);
        assert_eq!(s.traffic(7).last().unwrap().1, 750);
    }
}
