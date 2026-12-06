#[path = "../../engine/tests/common/mod.rs"]
mod common;

use common::{data, serve, temp_dir, ServerOpts};
use hue_manager::{api, Manager};
use serde_json::{json, Value};
use std::time::Duration;

struct App {
    base: String,
    token: String,
    http: reqwest::Client,
    dl_dir: std::path::PathBuf,
    mgr: Manager,
}

impl App {
    async fn start(name: &str) -> Self {
        let root = temp_dir(&format!("mgr-{name}"));
        let mgr = Manager::start(root.join("data")).unwrap();
        let mut s = mgr.settings();
        s.download_dir = root.join("downloads");
        s.max_active = 2;
        mgr.update_settings(s).unwrap();
        let (addr, _h) = api::serve(mgr.clone(), "127.0.0.1:0".parse().unwrap()).await.unwrap();
        App {
            base: format!("http://{addr}"),
            token: mgr.0.token.clone(),
            http: reqwest::Client::new(),
            dl_dir: root.join("downloads"),
            mgr,
        }
    }

    async fn call(&self, method: reqwest::Method, path: &str, body: Option<Value>) -> reqwest::Response {
        let mut r = self.http.request(method, format!("{}{path}", self.base)).bearer_auth(&self.token);
        if let Some(b) = body {
            r = r.json(&b);
        }
        r.send().await.unwrap()
    }

    async fn item(&self, id: i64) -> Value {
        self.call(reqwest::Method::GET, &format!("/api/downloads/{id}"), None)
            .await
            .json()
            .await
            .unwrap()
    }

    async fn wait_status(&self, id: i64, status: &str) -> Value {
        for _ in 0..200 {
            let it = self.item(id).await;
            if it["status"] == status {
                return it;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("download {id} never reached {status}: {}", self.item(id).await);
    }
}

#[tokio::test]
async fn token_is_required() {
    let app = App::start("auth").await;
    let r = app.http.get(format!("{}/api/downloads", app.base)).send().await.unwrap();
    assert_eq!(r.status(), 401);
    let r = app
        .http
        .get(format!("{}/api/downloads?token={}", app.base, app.token))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
}

#[tokio::test]
async fn add_download_finishes_into_category_folder() {
    let app = App::start("add").await;
    let body = data(600 * 1024);
    let srv = serve(body.clone(), ServerOpts { ranges: true, ..Default::default() }).await;
    let url = srv.url.replace("test.bin", "song.mp3");

    let probe: Value = app
        .call(reqwest::Method::POST, "/api/probe", Some(json!({ "url": url })))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(probe["file_name"], "song.mp3");
    assert_eq!(probe["total"], body.len());
    assert_eq!(probe["category"], "music");

    let r: Value = app
        .call(reqwest::Method::POST, "/api/downloads", Some(json!({ "url": url, "checksum": null })))
        .await
        .json()
        .await
        .unwrap();
    let id = r["id"].as_i64().unwrap();
    let done = app.wait_status(id, "done").await;
    let path = app.dl_dir.join("Music").join("song.mp3");
    assert_eq!(done["path"].as_str().unwrap(), path.to_str().unwrap());
    assert_eq!(std::fs::read(&path).unwrap(), body);
    let traffic: Value = app.call(reqwest::Method::GET, "/api/traffic?days=1", None).await.json().await.unwrap();
    assert!(traffic[0]["bytes"].as_u64().unwrap() > 0);
}

#[tokio::test]
async fn wrong_checksum_marks_error() {
    let app = App::start("sum").await;
    let srv = serve(data(64 * 1024), ServerOpts { ranges: true, ..Default::default() }).await;
    let r: Value = app
        .call(
            reqwest::Method::POST,
            "/api/downloads",
            Some(json!({ "url": srv.url, "checksum": "md5:00000000000000000000000000000000" })),
        )
        .await
        .json()
        .await
        .unwrap();
    let it = app.wait_status(r["id"].as_i64().unwrap(), "error").await;
    assert_eq!(it["error"], "checksum mismatch");
}

#[tokio::test]
async fn pause_resume_and_later() {
    let app = App::start("pause").await;
    let body = data(1024 * 1024);
    let srv = serve(body.clone(), ServerOpts { ranges: true, rate: Some(100 * 1024), ..Default::default() }).await;
    let later: Value = app
        .call(reqwest::Method::POST, "/api/downloads", Some(json!({ "url": srv.url, "start": "later" })))
        .await
        .json()
        .await
        .unwrap();
    let id = later["id"].as_i64().unwrap();
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert_eq!(app.item(id).await["status"], "paused");

    app.call(reqwest::Method::POST, &format!("/api/downloads/{id}/resume"), None).await;
    app.wait_status(id, "active").await;
    tokio::time::sleep(Duration::from_millis(700)).await;
    app.call(reqwest::Method::POST, &format!("/api/downloads/{id}/pause"), None).await;
    let paused = app.wait_status(id, "paused").await;
    assert!(paused["downloaded"].as_u64().unwrap() > 0);
    app.call(reqwest::Method::POST, &format!("/api/downloads/{id}/resume"), None).await;
    let done = app.wait_status(id, "done").await;
    assert_eq!(std::fs::read(done["path"].as_str().unwrap()).unwrap(), body);
}

#[tokio::test]
async fn expired_link_is_refreshed_from_browser() {
    let app = App::start("refresh").await;
    let body = data(100 * 1024);
    let srv = serve(body.clone(), ServerOpts { ranges: true, ..Default::default() }).await;
    let r: Value = app
        .call(
            reqwest::Method::POST,
            "/api/downloads",
            Some(json!({ "url": "https://expired.invalid/report.pdf", "file_name": "report.pdf", "start": "later" })),
        )
        .await
        .json()
        .await
        .unwrap();
    let id = r["id"].as_i64().unwrap();
    app.mgr.0.client.get("http://127.0.0.1:1").send().await.ok(); // no-op, keeps client warm
    // Mark as waiting for a new link without opening a browser (no page_url).
    app.call(reqwest::Method::POST, &format!("/api/downloads/{id}/refresh"), None).await;
    assert_eq!(app.item(id).await["status"], "waiting_refresh");

    let again: Value = app
        .call(
            reqwest::Method::POST,
            "/api/browser/add",
            Some(json!({ "url": srv.url, "file_name": "report.pdf" })),
        )
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(again["id"].as_i64().unwrap(), id, "should reuse the waiting download");
    let done = app.wait_status(id, "done").await;
    assert_eq!(std::fs::read(done["path"].as_str().unwrap()).unwrap(), body);
}

#[tokio::test]
async fn aria2_rpc_and_batch() {
    let app = App::start("aria2").await;
    let srv = serve(data(80 * 1024), ServerOpts { ranges: true, ..Default::default() }).await;
    let rpc = |method: &str, params: Value| {
        let mut p = vec![json!(format!("token:{}", app.token))];
        p.extend(params.as_array().cloned().unwrap_or_default());
        json!({ "jsonrpc": "2.0", "id": "1", "method": method, "params": p })
    };
    let bad: Value = app
        .http
        .post(format!("{}/jsonrpc", app.base))
        .json(&json!({ "jsonrpc": "2.0", "id": "1", "method": "aria2.getVersion", "params": ["token:nope"] }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(bad["error"].is_object());

    let added: Value = app
        .http
        .post(format!("{}/jsonrpc", app.base))
        .json(&rpc("aria2.addUri", json!([[srv.url], { "out": "x.bin" }])))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let gid = added["result"].as_str().unwrap().to_owned();
    let id = i64::from_str_radix(&gid, 16).unwrap();
    app.wait_status(id, "done").await;
    let st: Value = app
        .http
        .post(format!("{}/jsonrpc", app.base))
        .json(&rpc("aria2.tellStatus", json!([gid])))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(st["result"]["status"], "complete");
    assert_eq!(st["result"]["completedLength"], (80 * 1024).to_string());

    let b: Value = app
        .call(reqwest::Method::POST, "/api/batch", Some(json!({ "pattern": "http://h/f[1-3].zip" })))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(b["urls"].as_array().unwrap().len(), 3);
}
