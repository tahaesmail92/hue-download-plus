//! Tiny HTTP/1.1 file server for tests: byte ranges, throttling, dropped connections.
#![allow(dead_code)] // each test binary uses a different subset

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

#[derive(Clone, Default)]
pub struct ServerOpts {
    /// Answer `Range` requests with 206.
    pub ranges: bool,
    /// Bytes per second per connection.
    pub rate: Option<u64>,
    /// Close each connection after this many body bytes.
    pub drop_after: Option<u64>,
    /// Throttle requests that start at byte 0 to 64 KB/s (forces splits).
    pub slow_first: bool,
    pub disposition: Option<String>,
    /// Answer 429 when more than this many connections are open.
    pub max_conns: Option<usize>,
}

pub struct TestServer {
    pub url: String,
    pub sent: Arc<AtomicU64>,
}

pub fn data(len: usize) -> Vec<u8> {
    let mut x: u32 = 0x1234_5678;
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x as u8
        })
        .collect()
}

pub fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("hue-test-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Serve several files by path (no ranges); returns the base URL `http://host`.
pub async fn serve_files(files: std::collections::HashMap<String, Vec<u8>>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let files = Arc::new(files);
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else { break };
            let files = files.clone();
            tokio::spawn(async move {
                let mut req = Vec::new();
                let mut buf = [0u8; 4096];
                while !req.windows(4).any(|w| w == b"\r\n\r\n") {
                    match sock.read(&mut buf).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => req.extend_from_slice(&buf[..n]),
                    }
                }
                let text = String::from_utf8_lossy(&req).to_string();
                let path = text.split_whitespace().nth(1).unwrap_or("/").to_owned();
                let head = match files.get(&path) {
                    Some(body) => {
                        let h = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                        let _ = sock.write_all(h.as_bytes()).await;
                        let _ = sock.write_all(body).await;
                        return;
                    }
                    None => "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                };
                let _ = sock.write_all(head.as_bytes()).await;
            });
        }
    });
    format!("http://{addr}")
}

pub async fn serve(body: Vec<u8>, opts: ServerOpts) -> TestServer {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let body = Arc::new(body);
    let sent = Arc::new(AtomicU64::new(0));
    let counter = sent.clone();
    let open = Arc::new(AtomicUsize::new(0));
    tokio::spawn(async move {
        loop {
            let Ok((sock, _)) = listener.accept().await else { break };
            let (body, opts, counter, open) = (body.clone(), opts.clone(), counter.clone(), open.clone());
            tokio::spawn(async move {
                let now = open.fetch_add(1, Ordering::SeqCst) + 1;
                if opts.max_conns.is_some_and(|m| now > m) {
                    reject(sock).await;
                } else {
                    handle(sock, body, opts, counter).await;
                }
                open.fetch_sub(1, Ordering::SeqCst);
            });
        }
    });
    TestServer {
        url: format!("http://{addr}/files/test.bin"),
        sent,
    }
}

async fn reject(mut sock: TcpStream) {
    let mut buf = [0u8; 4096];
    let _ = sock.read(&mut buf).await;
    let _ = sock
        .write_all(b"HTTP/1.1 429 Too Many Requests\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
        .await;
}

async fn handle(mut sock: TcpStream, body: Arc<Vec<u8>>, opts: ServerOpts, sent: Arc<AtomicU64>) {
    let mut req = Vec::new();
    let mut buf = [0u8; 4096];
    while !req.windows(4).any(|w| w == b"\r\n\r\n") {
        match sock.read(&mut buf).await {
            Ok(0) | Err(_) => return,
            Ok(n) => req.extend_from_slice(&buf[..n]),
        }
    }
    let text = String::from_utf8_lossy(&req).to_string();
    let range = text.lines().find_map(|l| {
        let (k, v) = l.split_once(':')?;
        if !k.trim().eq_ignore_ascii_case("range") {
            return None;
        }
        let spec = v.trim().strip_prefix("bytes=")?;
        let (a, b) = spec.split_once('-')?;
        let a: u64 = a.parse().ok()?;
        let b: u64 = if b.is_empty() { body.len() as u64 - 1 } else { b.parse().ok()? };
        Some((a, b.min(body.len() as u64 - 1)))
    });

    let total = body.len() as u64;
    let mut head = String::new();
    let (from, to) = match range {
        Some((a, b)) if opts.ranges => {
            head.push_str("HTTP/1.1 206 Partial Content\r\n");
            head.push_str(&format!("Content-Range: bytes {a}-{b}/{total}\r\n"));
            (a, b + 1)
        }
        _ => {
            head.push_str("HTTP/1.1 200 OK\r\n");
            (0, total)
        }
    };
    head.push_str(&format!("Content-Length: {}\r\n", to - from));
    head.push_str(if opts.ranges { "Accept-Ranges: bytes\r\n" } else { "Accept-Ranges: none\r\n" });
    if let Some(d) = &opts.disposition {
        head.push_str(&format!("Content-Disposition: {d}\r\n"));
    }
    head.push_str("Connection: close\r\n\r\n");
    if sock.write_all(head.as_bytes()).await.is_err() {
        return;
    }

    let rate = if opts.slow_first && from == 0 { Some(64 * 1024) } else { opts.rate };
    let chunk = 16 * 1024u64;
    let mut pos = from;
    let mut this_conn = 0u64;
    while pos < to {
        let n = chunk.min(to - pos);
        if let Some(limit) = opts.drop_after {
            if this_conn + n > limit {
                return; // drop mid-body
            }
        }
        if sock.write_all(&body[pos as usize..(pos + n) as usize]).await.is_err() {
            return;
        }
        sent.fetch_add(n, Ordering::Relaxed);
        pos += n;
        this_conn += n;
        if let Some(r) = rate {
            tokio::time::sleep(Duration::from_secs_f64(n as f64 / r as f64)).await;
        }
    }
    let _ = sock.flush().await;
}
