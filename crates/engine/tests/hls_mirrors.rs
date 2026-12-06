mod common;

use aes::cipher::{block_padding::Pkcs7, BlockEncryptMut, KeyIvInit};
use common::{data, serve, serve_files, temp_dir, ServerOpts};
use hue_engine::hls::{HlsDownload, HlsOptions};
use hue_engine::{Download, DownloadOptions, Outcome};
use std::collections::HashMap;

type Enc = cbc::Encryptor<aes::Aes128>;

#[tokio::test]
async fn hls_master_playlist_with_aes_segments_is_joined() {
    let key = [7u8; 16];
    let plain: Vec<Vec<u8>> = (0..5).map(|i| data(50_000 + i * 1000)).collect();
    let mut files = HashMap::new();
    files.insert(
        "/v/master.m3u8".to_owned(),
        b"#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=100\nlow/index.m3u8\n#EXT-X-STREAM-INF:BANDWIDTH=900\nhd/index.m3u8\n".to_vec(),
    );
    let mut media = String::from("#EXTM3U\n#EXT-X-MEDIA-SEQUENCE:3\n#EXT-X-KEY:METHOD=AES-128,URI=\"/keys/k1\"\n");
    for (i, seg) in plain.iter().enumerate() {
        // Default IV = media sequence number, big-endian.
        let mut iv = [0u8; 16];
        iv[8..].copy_from_slice(&(3 + i as u64).to_be_bytes());
        let enc = Enc::new(&key.into(), &iv.into()).encrypt_padded_vec_mut::<Pkcs7>(seg);
        files.insert(format!("/v/hd/s{i}.ts"), enc);
        media.push_str(&format!("#EXTINF:4,\ns{i}.ts\n"));
    }
    media.push_str("#EXT-X-ENDLIST\n");
    files.insert("/v/hd/index.m3u8".to_owned(), media.into_bytes());
    files.insert("/keys/k1".to_owned(), key.to_vec());
    let base = serve_files(files).await;

    let dir = temp_dir("hls");
    let mut opts = HlsOptions::new(format!("{base}/v/master.m3u8"), &dir);
    opts.file_name = Some("clip".into());
    opts.ffmpeg = None; // keep the raw joined stream for an exact comparison
    let dl = HlsDownload::new(opts);
    let handle = dl.handle();
    let out = match dl.run().await.unwrap() {
        Outcome::Completed(p) => p,
        Outcome::Paused => panic!("paused"),
    };
    assert_eq!(out.file_name().unwrap(), "clip.ts");
    assert_eq!(std::fs::read(&out).unwrap(), plain.concat());
    assert!(!dir.join("clip.ts.hue.parts").exists());
    assert_eq!(handle.progress().downloaded, plain.concat().len() as u64);
}

#[tokio::test]
async fn mirrors_share_the_segments() {
    let body = data(2 * 1024 * 1024);
    let a = serve(body.clone(), ServerOpts { ranges: true, ..Default::default() }).await;
    let b = serve(body.clone(), ServerOpts { ranges: true, ..Default::default() }).await;
    let dir = temp_dir("mirrors");
    let mut opts = DownloadOptions::new(&a.url, &dir);
    opts.connections = 4;
    opts.min_split = 32 * 1024;
    opts.mirrors = vec![b.url.clone()];
    let path = match Download::new(opts).run().await.unwrap() {
        Outcome::Completed(p) => p,
        Outcome::Paused => panic!("paused"),
    };
    assert_eq!(std::fs::read(path).unwrap(), body);
    let (sa, sb) = (
        a.sent.load(std::sync::atomic::Ordering::Relaxed),
        b.sent.load(std::sync::atomic::Ordering::Relaxed),
    );
    assert!(sa > 0 && sb > 0, "both mirrors should serve data ({sa} / {sb})");
}
