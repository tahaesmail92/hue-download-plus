mod common;

use common::{data, serve, temp_dir, ServerOpts};
use hue_engine::{Download, DownloadOptions, Outcome, RateLimiter};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

fn opts(url: &str, dir: &std::path::Path, connections: usize) -> DownloadOptions {
    let mut o = DownloadOptions::new(url, dir);
    o.connections = connections;
    o.min_split = 32 * 1024;
    o
}

fn ranged() -> ServerOpts {
    ServerOpts { ranges: true, ..Default::default() }
}

async fn finish(dl: Download) -> std::path::PathBuf {
    match dl.run().await.expect("download failed") {
        Outcome::Completed(p) => p,
        Outcome::Paused => panic!("unexpectedly paused"),
    }
}

#[tokio::test]
async fn many_connections_give_identical_file() {
    let body = data(3 * 1024 * 1024 + 123);
    let srv = serve(body.clone(), ranged()).await;
    let dir = temp_dir("many");
    let dl = Download::new(opts(&srv.url, &dir, 8));
    let handle = dl.handle();
    let path = finish(dl).await;
    assert_eq!(path.file_name().unwrap(), "test.bin");
    assert_eq!(std::fs::read(&path).unwrap(), body);
    assert!(!dir.join("test.bin.hue.part").exists());
    assert!(!dir.join("test.bin.hue.json").exists());
    let p = handle.progress();
    assert!(p.resumable);
    assert_eq!(p.downloaded, body.len() as u64);
    assert!(p.segments.len() >= 8);
}

#[tokio::test]
async fn survives_dropped_connections() {
    let body = data(1024 * 1024);
    let srv = serve(body.clone(), ServerOpts { drop_after: Some(100 * 1024), ..ranged() }).await;
    let dir = temp_dir("drops");
    let mut o = opts(&srv.url, &dir, 4);
    o.max_retries = 3;
    let path = finish(Download::new(o)).await;
    assert_eq!(std::fs::read(path).unwrap(), body);
}

#[tokio::test]
async fn idle_connections_split_the_slow_segment() {
    let body = data(2 * 1024 * 1024);
    let srv = serve(body.clone(), ServerOpts { slow_first: true, ..ranged() }).await;
    let dir = temp_dir("split");
    let dl = Download::new(opts(&srv.url, &dir, 4));
    let handle = dl.handle();
    let started = Instant::now();
    let path = finish(dl).await;
    assert_eq!(std::fs::read(path).unwrap(), body);
    // Segment 0 alone at 64 KB/s would take 8 s.
    assert!(handle.progress().splits > 0, "no dynamic split happened");
    assert!(started.elapsed() < Duration::from_secs(6), "took {:?}", started.elapsed());
}

#[tokio::test]
async fn pause_then_resume_continues_where_it_stopped() {
    let body = data(2 * 1024 * 1024);
    let srv = serve(body.clone(), ServerOpts { rate: Some(200 * 1024), ..ranged() }).await;
    let dir = temp_dir("resume");

    let dl = Download::new(opts(&srv.url, &dir, 4));
    let handle = dl.handle();
    let run = tokio::spawn(dl.run());
    tokio::time::sleep(Duration::from_millis(1200)).await;
    handle.pause();
    assert_eq!(run.await.unwrap().unwrap(), Outcome::Paused);
    let first = handle.progress().downloaded;
    assert!(first > 0 && first < body.len() as u64, "first run got {first}");
    assert!(dir.join("test.bin.hue.part").exists());
    assert!(dir.join("test.bin.hue.json").exists());

    let path = finish(Download::new(opts(&srv.url, &dir, 4))).await;
    assert_eq!(std::fs::read(path).unwrap(), body);
    let sent = srv.sent.load(Ordering::Relaxed);
    assert!(sent < body.len() as u64 + 256 * 1024, "server sent {sent}: resume refetched data");
}

#[tokio::test]
async fn backs_off_when_server_limits_connections() {
    let body = data(2 * 1024 * 1024);
    let srv = serve(
        body.clone(),
        ServerOpts { max_conns: Some(2), rate: Some(1024 * 1024), ..ranged() },
    )
    .await;
    let dir = temp_dir("throttle");
    let path = finish(Download::new(opts(&srv.url, &dir, 8))).await;
    assert_eq!(std::fs::read(path).unwrap(), body);
}

#[tokio::test]
async fn server_without_ranges_uses_one_stream() {
    let body = data(700 * 1024);
    let srv = serve(body.clone(), ServerOpts::default()).await;
    let dir = temp_dir("norange");
    let dl = Download::new(opts(&srv.url, &dir, 8));
    let handle = dl.handle();
    let path = finish(dl).await;
    assert_eq!(std::fs::read(path).unwrap(), body);
    assert!(!handle.progress().resumable);
}

#[tokio::test]
async fn speed_limit_is_respected() {
    let body = data(512 * 1024);
    let srv = serve(body.clone(), ranged()).await;
    let dir = temp_dir("limit");
    let mut o = opts(&srv.url, &dir, 4);
    o.limiter = Arc::new(RateLimiter::new(256 * 1024));
    let started = Instant::now();
    let path = finish(Download::new(o)).await;
    let secs = started.elapsed().as_secs_f64();
    assert_eq!(std::fs::read(path).unwrap(), body);
    assert!((1.7..3.0).contains(&secs), "512 KB at 256 KB/s took {secs:.2}s");
}

#[tokio::test]
async fn name_from_content_disposition_and_no_overwrite() {
    let body = data(64 * 1024);
    let disposition = "attachment; filename*=UTF-8''%D8%AA%D9%82%D8%B1%D9%8A%D8%B1.pdf".to_owned();
    let srv = serve(body.clone(), ServerOpts { disposition: Some(disposition), ..ranged() }).await;
    let dir = temp_dir("names");
    let first = finish(Download::new(opts(&srv.url, &dir, 2))).await;
    assert_eq!(first.file_name().unwrap(), "تقرير.pdf");
    let second = finish(Download::new(opts(&srv.url, &dir, 2))).await;
    assert_eq!(second.file_name().unwrap(), "تقرير (1).pdf");
    assert_eq!(std::fs::read(second).unwrap(), body);
}
