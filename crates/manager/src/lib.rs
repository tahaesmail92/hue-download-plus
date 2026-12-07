//! HUE Download+ manager: the download list (SQLite), queue pump, scheduler,
//! post-processing (checksum, unzip, virus scan) and the local HTTP API.

pub mod api;
pub mod bridge;
pub mod manager;
pub mod native_host;
pub mod settings;
pub mod store;
pub mod tools;
pub mod torrent;

pub use manager::{AddRequest, Event, ItemView, Manager, PickLink, PickRequest, Start};
pub use settings::Settings;
pub use store::{Item, Kind, Status};

/// Data folder: `<exe dir>/data` when a `portable` file sits next to the
/// executable, otherwise the per-user app data folder.
pub fn default_data_dir() -> std::path::PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            if dir.join("portable").exists() {
                return dir.join("data");
            }
        }
    }
    dirs::data_dir()
        .unwrap_or_else(|| std::path::PathBuf::from("."))
        .join("HUE Download+")
}
