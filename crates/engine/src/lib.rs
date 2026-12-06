//! HUE Download+ engine.
//!
//! Multi-connection downloads with dynamic segmentation, resume from a saved
//! segment map, pre-allocation, a shared token-bucket speed limiter and retries.
//!
//! ```no_run
//! # async fn demo() -> hue_engine::Result<()> {
//! use hue_engine::{Download, DownloadOptions, Outcome};
//! let dl = Download::new(DownloadOptions::new("https://example.com/big.iso", "."));
//! let handle = dl.handle(); // progress() / pause() from another task
//! match dl.run().await? {
//!     Outcome::Completed(path) => println!("saved {}", path.display()),
//!     Outcome::Paused => println!("paused, run again to resume"),
//! }
//! # Ok(()) }
//! ```

mod download;
mod error;
pub mod hls;
mod limiter;
mod probe;
mod state;

pub use download::{Download, DownloadHandle, DownloadOptions, Outcome, Progress};
pub use error::{Error, Result};
pub use limiter::RateLimiter;
pub use probe::{probe, sanitize, ProbeInfo};
pub use state::{SavedState, Segment};

pub const USER_AGENT: &str = concat!("HUE-Download-Plus/", env!("CARGO_PKG_VERSION"));
