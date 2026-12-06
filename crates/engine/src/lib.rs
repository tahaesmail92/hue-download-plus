//! HUE Download+ engine.
//!
//! Phase 1 fills this crate with: dynamic segmentation, resume from saved
//! segment state, pre-allocation, a token-bucket speed limiter and retries.

pub const USER_AGENT: &str = concat!("HUE-Download-Plus/", env!("CARGO_PKG_VERSION"));
