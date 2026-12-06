//! BitTorrent / magnet downloads.

use hue_engine::Outcome;
use std::path::Path;
use tokio::sync::Notify;

/// Download a magnet link or `.torrent` URL into `dir`.
/// `report(done_bytes, total_bytes, peers)` is called about once a second;
/// `stop` pauses (the session keeps pieces on disk for a resume).
pub async fn run(
    url: &str,
    dir: &Path,
    report: impl Fn(u64, Option<u64>, usize),
    stop: &Notify,
) -> anyhow::Result<Outcome> {
    let _ = (url, dir, &report, stop);
    anyhow::bail!("torrent support is not built in this version")
}
