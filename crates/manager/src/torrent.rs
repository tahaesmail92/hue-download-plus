//! BitTorrent / magnet downloads (librqbit, behind the `torrent` feature).

use hue_engine::Outcome;
use std::path::Path;
use tokio::sync::Notify;

/// Download a magnet link or `.torrent` URL into `dir`.
/// `report(done_bytes, total_bytes, peers)` is called about once a second;
/// `stop` pauses (pieces stay on disk and are re-checked on resume).
#[cfg(feature = "torrent")]
pub async fn run(
    url: &str,
    dir: &Path,
    report: impl Fn(u64, Option<u64>, usize),
    stop: &Notify,
) -> anyhow::Result<Outcome> {
    use librqbit::{AddTorrent, AddTorrentOptions, Session, SessionOptions};
    use std::time::Duration;

    std::fs::create_dir_all(dir)?;
    let opts = SessionOptions {
        client_name_and_version: Some(format!("HUE Download+ {}", env!("CARGO_PKG_VERSION"))),
        ..Default::default()
    };
    let session = Session::new_with_opts(dir.to_path_buf(), opts).await?;
    let add = AddTorrentOptions {
        // Resume: keep (and verify) pieces already on disk.
        overwrite: true,
        ..Default::default()
    };
    let handle = session
        .add_torrent(AddTorrent::from_url(url), Some(add))
        .await?
        .into_handle()
        .ok_or_else(|| anyhow::anyhow!("the torrent could not be added"))?;

    let outcome = loop {
        let stats = handle.stats();
        if let Some(err) = stats.error {
            session.stop().await;
            anyhow::bail!(err);
        }
        let peers = stats
            .live
            .as_ref()
            .map(|l| l.snapshot.peer_stats.live)
            .unwrap_or(0);
        let total = (stats.total_bytes > 0).then_some(stats.total_bytes);
        report(stats.progress_bytes, total, peers as usize);
        if stats.finished {
            let name = handle.name().unwrap_or_else(|| "torrent".into());
            break Outcome::Completed(handle.output_folder().join(name));
        }
        tokio::select! {
            _ = stop.notified() => break Outcome::Paused,
            _ = tokio::time::sleep(Duration::from_secs(1)) => {}
        }
    };
    session.stop().await;
    Ok(outcome)
}

#[cfg(not(feature = "torrent"))]
pub async fn run(
    url: &str,
    dir: &Path,
    report: impl Fn(u64, Option<u64>, usize),
    stop: &Notify,
) -> anyhow::Result<Outcome> {
    let _ = (url, dir, &report, stop);
    anyhow::bail!("torrent support is not built in this version")
}
