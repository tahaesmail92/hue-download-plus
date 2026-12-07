use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Category {
    pub id: String,
    pub name_ar: String,
    pub name_en: String,
    pub extensions: Vec<String>,
    /// Sub-folder of the download folder.
    pub folder: String,
}

/// "If the URL or file name matches `pattern`, save into `folder`."
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Rule {
    pub pattern: String,
    pub folder: PathBuf,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Schedule {
    pub enabled: bool,
    /// "HH:MM", local time.
    pub start: String,
    /// Optional stop time; running scheduled downloads pause then.
    pub stop: Option<String>,
    /// 0 = Sunday ... 6 = Saturday. Empty means every day.
    pub days: Vec<u8>,
    pub shutdown_when_done: bool,
}

impl Default for Schedule {
    fn default() -> Self {
        Self {
            enabled: false,
            start: "02:00".into(),
            stop: Some("08:00".into()),
            days: Vec::new(),
            shutdown_when_done: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Settings {
    pub language: String,
    pub theme: String,
    pub download_dir: PathBuf,
    pub connections: usize,
    pub max_active: usize,
    /// Bytes per second for all downloads together; 0 = unlimited.
    pub speed_limit: u64,
    pub proxy: Option<String>,
    pub categories: Vec<Category>,
    pub rules: Vec<Rule>,
    /// Extensions the browser extension hands over to HUE.
    pub capture_extensions: Vec<String>,
    pub ignored_sites: Vec<String>,
    pub min_capture_size: u64,
    pub clipboard_monitor: bool,
    pub show_complete_dialog: bool,
    /// Ask before a download caught from the browser starts (name, size, folder).
    pub browser_confirm: bool,
    /// Open a progress window for each download started from a confirm or add window.
    pub show_progress: bool,
    pub sounds: bool,
    pub auto_extract: bool,
    pub delete_archive_after_extract: bool,
    /// Run after each finished file, `{file}` is replaced by its path.
    pub scan_command: Option<String>,
    pub schedule: Schedule,
    pub api_port: u16,
    /// Lets a phone on the same Wi-Fi open the remote page.
    pub remote_enabled: bool,
    pub start_minimized: bool,
    /// Hosts with a saved login (passwords live in the OS keychain).
    pub login_hosts: Vec<String>,
    pub ytdlp_path: Option<PathBuf>,
}

fn exts(list: &str) -> Vec<String> {
    list.split_whitespace().map(str::to_owned).collect()
}

pub fn default_categories() -> Vec<Category> {
    let c = |id: &str, ar: &str, en: &str, e: &str, folder: &str| Category {
        id: id.into(),
        name_ar: ar.into(),
        name_en: en.into(),
        extensions: exts(e),
        folder: folder.into(),
    };
    vec![
        c("video", "فيديو", "Video", "mp4 mkv avi mov wmv flv webm m4v mpg mpeg 3gp ts m3u8", "Video"),
        c("music", "موسيقى", "Music", "mp3 m4a aac wav flac ogg opus wma", "Music"),
        c("programs", "برامج", "Programs", "exe msi msix dmg pkg deb rpm appimage apk", "Programs"),
        c("documents", "مستندات", "Documents", "pdf doc docx xls xlsx ppt pptx txt epub csv odt", "Documents"),
        c("compressed", "مضغوطة", "Compressed", "zip rar 7z tar gz bz2 xz iso", "Compressed"),
        c("images", "صور", "Images", "jpg jpeg png gif webp svg psd ai", "Images"),
    ]
}

impl Default for Settings {
    fn default() -> Self {
        let download_dir = dirs::download_dir()
            .or_else(dirs::home_dir)
            .unwrap_or_else(|| PathBuf::from("."))
            .join("HUE Download+");
        Self {
            language: "en".into(),
            theme: "system".into(),
            download_dir,
            connections: 8,
            max_active: 3,
            speed_limit: 0,
            proxy: None,
            categories: default_categories(),
            rules: Vec::new(),
            capture_extensions: exts(
                "zip rar 7z gz xz tar iso exe msi msix dmg pkg deb rpm apk appimage pdf mp4 mkv avi mov webm mp3 m4a flac wav",
            ),
            ignored_sites: Vec::new(),
            min_capture_size: 0,
            clipboard_monitor: true,
            show_complete_dialog: true,
            browser_confirm: true,
            show_progress: true,
            sounds: true,
            auto_extract: false,
            delete_archive_after_extract: false,
            scan_command: None,
            schedule: Schedule::default(),
            api_port: 6801,
            remote_enabled: false,
            start_minimized: false,
            login_hosts: Vec::new(),
            ytdlp_path: None,
        }
    }
}

impl Settings {
    pub fn load(path: &Path) -> Self {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(tmp, path)
    }

    /// Category id for a file name or URL, "other" when nothing matches.
    pub fn category_for(&self, name_or_url: &str) -> String {
        let path = name_or_url.split(['?', '#']).next().unwrap_or("");
        let ext = path
            .rsplit('/')
            .next()
            .and_then(|n| n.rsplit_once('.'))
            .map(|(_, e)| e.to_ascii_lowercase())
            .unwrap_or_default();
        self.categories
            .iter()
            .find(|c| c.extensions.iter().any(|e| e.eq_ignore_ascii_case(&ext)))
            .map(|c| c.id.clone())
            .unwrap_or_else(|| "other".into())
    }

    /// Folder for a new download: first matching rule, else the category folder.
    pub fn folder_for(&self, url: &str, file_name: Option<&str>, category: &str) -> PathBuf {
        for rule in &self.rules {
            if let Ok(re) = regex::Regex::new(&rule.pattern) {
                if re.is_match(url) || file_name.is_some_and(|n| re.is_match(n)) {
                    return rule.folder.clone();
                }
            }
        }
        match self.categories.iter().find(|c| c.id == category) {
            Some(c) if !c.folder.is_empty() => self.download_dir.join(&c.folder),
            _ => self.download_dir.join("Other"),
        }
    }

    pub fn captures(&self, name_or_url: &str) -> bool {
        let lower = name_or_url.to_ascii_lowercase();
        let path = lower.split(['?', '#']).next().unwrap_or("");
        self.capture_extensions
            .iter()
            .any(|e| path.ends_with(&format!(".{}", e.to_ascii_lowercase())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn categories_and_rules() {
        let mut s = Settings::default();
        assert_eq!(s.category_for("https://x.com/a/setup.EXE?v=1"), "programs");
        assert_eq!(s.category_for("movie.mkv"), "video");
        assert_eq!(s.category_for("https://x.com/page"), "other");
        assert!(s.folder_for("https://x.com/a.mp3", None, "music").ends_with("Music"));
        s.rules.push(Rule { pattern: r"github\.com".into(), folder: PathBuf::from("/code") });
        assert_eq!(s.folder_for("https://github.com/x.zip", None, "compressed"), PathBuf::from("/code"));
        assert!(s.captures("https://x.com/file.zip?x=1"));
        assert!(!s.captures("https://x.com/index.html"));
    }
}
