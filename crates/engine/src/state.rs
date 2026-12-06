//! Segment bookkeeping and the resume file saved next to the download.

use crate::error::Result;
use serde::{Deserialize, Serialize};
use std::path::Path;

/// One byte range `[start, end)` of the file; `done` bytes from `start` are on disk.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Segment {
    pub start: u64,
    pub end: u64,
    pub done: u64,
}

impl Segment {
    pub fn new(start: u64, end: u64) -> Self {
        Self { start, end, done: 0 }
    }
    /// Next byte to fetch.
    pub fn pos(&self) -> u64 {
        self.start + self.done
    }
    pub fn remaining(&self) -> u64 {
        self.end.saturating_sub(self.pos())
    }
}

/// Split `[0, total)` into `n` near-equal segments.
pub fn initial_segments(total: u64, n: usize) -> Vec<Segment> {
    let n = (n.max(1) as u64).min(total.max(1));
    let size = total / n;
    (0..n)
        .map(|i| {
            let start = i * size;
            let end = if i == n - 1 { total } else { start + size };
            Segment::new(start, end)
        })
        .collect()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedState {
    pub version: u32,
    pub url: String,
    pub total: u64,
    pub etag: Option<String>,
    pub segments: Vec<Segment>,
}

impl SavedState {
    pub const VERSION: u32 = 1;

    pub fn load(path: &Path) -> Option<Self> {
        let text = std::fs::read_to_string(path).ok()?;
        let state: Self = serde_json::from_str(&text).ok()?;
        (state.version == Self::VERSION).then_some(state)
    }

    /// Write atomically: temp file, then rename over the old one.
    pub fn save(&self, path: &Path) -> Result<()> {
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec(self)?)?;
        std::fs::rename(&tmp, path)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_cover_whole_file() {
        let segs = initial_segments(1003, 4);
        assert_eq!(segs.len(), 4);
        assert_eq!(segs[0].start, 0);
        assert_eq!(segs.last().unwrap().end, 1003);
        for w in segs.windows(2) {
            assert_eq!(w[0].end, w[1].start);
        }
        assert_eq!(initial_segments(3, 8).len(), 3);
    }
}
