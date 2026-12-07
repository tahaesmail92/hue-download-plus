//! Registers the browser bridge (`hue-nmhost`) with Chrome, Edge, Brave,
//! Chromium and Firefox so the HUE extension can find the running app.

use std::path::{Path, PathBuf};

/// Native messaging host name, shared by every browser.
pub const HOST_NAME: &str = "agency.hue.download_plus";
/// Fixed Chromium extension ID (from the public `key` in the extension manifest).
pub const CHROME_EXTENSION_ID: &str = "eimoollbncamellhfloabkpmffcggdfo";
/// Firefox add-on ID (`browser_specific_settings.gecko.id`).
pub const FIREFOX_EXTENSION_ID: &str = "download-plus@hue.agency";

fn chromium_manifest(host: &Path) -> String {
    serde_json::json!({
        "name": HOST_NAME,
        "description": "HUE Download+ browser bridge",
        "path": host,
        "type": "stdio",
        "allowed_origins": [format!("chrome-extension://{CHROME_EXTENSION_ID}/")],
    })
    .to_string()
}

fn firefox_manifest(host: &Path) -> String {
    serde_json::json!({
        "name": HOST_NAME,
        "description": "HUE Download+ browser bridge",
        "path": host,
        "type": "stdio",
        "allowed_extensions": [FIREFOX_EXTENSION_ID],
    })
    .to_string()
}

/// Writes the host manifests and registers them. Returns the browsers that
/// were set up. Safe to call on every start.
pub fn register(host: &Path, data_dir: &Path) -> std::io::Result<Vec<&'static str>> {
    let dir = data_dir.join("native-host");
    std::fs::create_dir_all(&dir)?;
    let chromium = dir.join(format!("{HOST_NAME}.chromium.json"));
    let firefox = dir.join(format!("{HOST_NAME}.firefox.json"));
    std::fs::write(&chromium, chromium_manifest(host))?;
    std::fs::write(&firefox, firefox_manifest(host))?;
    platform::register(&chromium, &firefox)
}

#[cfg(windows)]
mod platform {
    use super::*;
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;

    pub fn register(chromium: &Path, firefox: &Path) -> std::io::Result<Vec<&'static str>> {
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let keys: [(&str, &str, &Path); 5] = [
            ("Chrome", r"Software\Google\Chrome\NativeMessagingHosts", chromium),
            ("Chromium", r"Software\Chromium\NativeMessagingHosts", chromium),
            ("Edge", r"Software\Microsoft\Edge\NativeMessagingHosts", chromium),
            ("Brave", r"Software\BraveSoftware\Brave-Browser\NativeMessagingHosts", chromium),
            ("Firefox", r"Software\Mozilla\NativeMessagingHosts", firefox),
        ];
        let mut done = Vec::new();
        for (browser, base, manifest) in keys {
            let (key, _) = hkcu.create_subkey(format!(r"{base}\{HOST_NAME}"))?;
            key.set_value("", &manifest.to_string_lossy().into_owned())?;
            done.push(browser);
        }
        Ok(done)
    }
}

#[cfg(not(windows))]
mod platform {
    use super::*;

    fn targets() -> Vec<(&'static str, PathBuf, bool)> {
        let Some(home) = dirs::home_dir() else { return Vec::new() };
        // (browser, folder, is_firefox)
        #[cfg(target_os = "macos")]
        let list = vec![
            ("Chrome", "Library/Application Support/Google/Chrome/NativeMessagingHosts", false),
            ("Edge", "Library/Application Support/Microsoft Edge/NativeMessagingHosts", false),
            ("Brave", "Library/Application Support/BraveSoftware/Brave-Browser/NativeMessagingHosts", false),
            ("Chromium", "Library/Application Support/Chromium/NativeMessagingHosts", false),
            ("Firefox", "Library/Application Support/Mozilla/NativeMessagingHosts", true),
        ];
        #[cfg(not(target_os = "macos"))]
        let list = vec![
            ("Chrome", ".config/google-chrome/NativeMessagingHosts", false),
            ("Edge", ".config/microsoft-edge/NativeMessagingHosts", false),
            ("Brave", ".config/BraveSoftware/Brave-Browser/NativeMessagingHosts", false),
            ("Chromium", ".config/chromium/NativeMessagingHosts", false),
            ("Firefox", ".mozilla/native-messaging-hosts", true),
        ];
        list.into_iter().map(|(b, p, ff)| (b, home.join(p), ff)).collect()
    }

    pub fn register(chromium: &Path, firefox: &Path) -> std::io::Result<Vec<&'static str>> {
        let mut done = Vec::new();
        for (browser, dir, is_firefox) in targets() {
            // Only browsers that are installed (their config folder exists).
            if !dir.parent().is_some_and(|p| p.exists()) {
                continue;
            }
            std::fs::create_dir_all(&dir)?;
            let src = if is_firefox { firefox } else { chromium };
            std::fs::copy(src, dir.join(format!("{HOST_NAME}.json")))?;
            done.push(browser);
        }
        Ok(done)
    }
}

/// The host program next to the running executable.
pub fn host_next_to_exe() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let name = if cfg!(windows) { "hue-nmhost.exe" } else { "hue-nmhost" };
    let path = exe.parent()?.join(name);
    path.exists().then_some(path)
}
