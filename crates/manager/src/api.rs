//! Local HTTP API used by the desktop UI, the browser host, the phone page
//! and any aria2 client (JSON-RPC at /jsonrpc). Every call needs the token.

use crate::manager::{AddRequest, BrowserAdd, ItemView, Manager, PickRequest, Start};
use crate::settings::Settings;
use crate::store::Status;
use crate::tools;
use axum::extract::{Path, Query, Request, State};
use axum::http::{header, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};
use std::net::SocketAddr;

type ApiResult<T> = Result<T, (StatusCode, String)>;

fn bad(e: impl std::fmt::Display) -> (StatusCode, String) {
    (StatusCode::BAD_REQUEST, e.to_string())
}

const MOBILE_PAGE: &str = include_str!("mobile.html");

pub fn router(mgr: Manager) -> Router {
    let api = Router::new()
        .route("/api/info", get(info))
        .route("/api/downloads", get(list).post(add))
        .route("/api/browser/add", post(browser_add))
        .route("/api/pending/{key}", get(pending_get).post(pending_accept).delete(pending_cancel))
        .route("/api/probe", post(probe))
        .route("/api/downloads/{id}", get(one).delete(remove))
        .route("/api/downloads/{id}/{action}", post(item_action))
        .route("/api/actions/{action}", post(global_action))
        .route("/api/settings", get(get_settings).put(put_settings))
        .route("/api/batch", post(batch))
        .route("/api/grab", post(grab))
        .route("/api/picks", get(take_picks).post(push_picks))
        .route("/api/logins", get(logins).post(save_login))
        .route("/api/logins/{host}", axum::routing::delete(delete_login))
        .route("/api/traffic", get(traffic))
        .route("/api/remote", get(remote))
        .route("/jsonrpc", post(jsonrpc))
        .route("/m", get(mobile))
        .layer(middleware::from_fn_with_state(mgr.clone(), auth));
    api.layer(
        tower_http::cors::CorsLayer::new()
            .allow_origin(tower_http::cors::Any)
            .allow_methods(tower_http::cors::Any)
            .allow_headers(tower_http::cors::Any),
    )
    .with_state(mgr)
}

/// Bind and serve until the task is aborted. Returns the bound address.
pub async fn serve(mgr: Manager, addr: SocketAddr) -> std::io::Result<(SocketAddr, tokio::task::JoinHandle<()>)> {
    let listener = tokio::net::TcpListener::bind(addr).await?;
    let bound = listener.local_addr()?;
    let app = router(mgr);
    Ok((
        bound,
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        }),
    ))
}

/// Keep the phone page listener in step with the "remote" setting.
pub async fn remote_watcher(mgr: Manager) {
    let mut running: Option<(u16, tokio::task::JoinHandle<()>)> = None;
    loop {
        let s = mgr.settings();
        let want = s.remote_enabled.then(|| remote_port(&s));
        let have = running.as_ref().map(|(p, _)| *p);
        if want != have {
            if let Some((_, h)) = running.take() {
                h.abort();
            }
            if let Some(port) = want {
                match serve(mgr.clone(), SocketAddr::from(([0, 0, 0, 0], port))).await {
                    Ok((_, h)) => running = Some((port, h)),
                    Err(e) => tracing::warn!("phone remote could not listen on {port}: {e}"),
                }
            }
        }
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    }
}

/// Serve the API on the configured localhost port, or any free port if taken.
pub async fn serve_local(mgr: Manager) -> std::io::Result<(SocketAddr, tokio::task::JoinHandle<()>)> {
    let port = mgr.settings().api_port;
    match serve(mgr.clone(), SocketAddr::from(([127, 0, 0, 1], port))).await {
        Ok(r) => Ok(r),
        Err(_) => serve(mgr, SocketAddr::from(([127, 0, 0, 1], 0))).await,
    }
}

async fn auth(State(mgr): State<Manager>, req: Request, next: Next) -> Response {
    // Preflight requests carry no credentials.
    if req.method() == axum::http::Method::OPTIONS {
        return next.run(req).await;
    }
    let token = &mgr.0.token;
    let from_header = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .is_some_and(|t| t == token);
    let from_query = req
        .uri()
        .query()
        .is_some_and(|q| q.split('&').any(|kv| kv == format!("token={token}")));
    // aria2 clients put the token inside the JSON body; /jsonrpc checks it itself.
    if from_header || from_query || req.uri().path() == "/jsonrpc" {
        next.run(req).await
    } else {
        (StatusCode::UNAUTHORIZED, "missing or wrong token").into_response()
    }
}

async fn info(State(mgr): State<Manager>) -> Json<Value> {
    Json(json!({
        "name": "HUE Download+",
        "version": env!("CARGO_PKG_VERSION"),
        "ffmpeg": hue_engine::hls::find_ffmpeg().is_some(),
        "ytdlp": mgr.settings().ytdlp_path.clone().or_else(crate::manager::find_ytdlp).is_some(),
        "torrent": cfg!(feature = "torrent"),
    }))
}

async fn list(State(mgr): State<Manager>) -> Json<Vec<ItemView>> {
    Json(mgr.list())
}

async fn one(State(mgr): State<Manager>, Path(id): Path<i64>) -> ApiResult<Json<ItemView>> {
    mgr.get(id).map(Json).ok_or((StatusCode::NOT_FOUND, "no such download".into()))
}

async fn add(State(mgr): State<Manager>, Json(req): Json<AddRequest>) -> ApiResult<Json<Value>> {
    let id = mgr.add(req).map_err(bad)?;
    Ok(Json(json!({ "id": id })))
}

async fn browser_add(State(mgr): State<Manager>, Json(req): Json<AddRequest>) -> ApiResult<Json<Value>> {
    Ok(Json(match mgr.add_from_browser(req).map_err(bad)? {
        BrowserAdd::Added(id) => json!({ "id": id }),
        BrowserAdd::Pending(key) => json!({ "pending": key }),
    }))
}

async fn pending_get(State(mgr): State<Manager>, Path(key): Path<u64>) -> ApiResult<Json<AddRequest>> {
    mgr.pending(key).map(Json).ok_or((StatusCode::NOT_FOUND, "no such pending download".into()))
}

/// The user's choices from the confirm window.
#[derive(Deserialize)]
struct Accept {
    file_name: Option<String>,
    dir: Option<std::path::PathBuf>,
    category: Option<String>,
    #[serde(default)]
    start: Start,
}

async fn pending_accept(State(mgr): State<Manager>, Path(key): Path<u64>, Json(a): Json<Accept>) -> ApiResult<Json<Value>> {
    let mut req = mgr.take_pending(key).ok_or((StatusCode::NOT_FOUND, "no such pending download".into()))?;
    if let Some(n) = a.file_name.filter(|n| !n.trim().is_empty()) {
        req.file_name = Some(n);
    }
    if a.dir.is_some() {
        req.dir = a.dir;
    }
    if a.category.is_some() {
        req.category = a.category;
    }
    req.start = a.start;
    let id = mgr.add(req).map_err(bad)?;
    Ok(Json(json!({ "id": id })))
}

async fn pending_cancel(State(mgr): State<Manager>, Path(key): Path<u64>) -> StatusCode {
    mgr.take_pending(key);
    StatusCode::NO_CONTENT
}

#[derive(Deserialize)]
struct ProbeBody {
    url: String,
    #[serde(default)]
    headers: Vec<String>,
}

async fn probe(State(mgr): State<Manager>, Json(b): Json<ProbeBody>) -> ApiResult<Json<Value>> {
    mgr.probe(&b.url, &b.headers).await.map(Json).map_err(bad)
}

#[derive(Deserialize)]
struct RemoveQuery {
    #[serde(default)]
    files: bool,
}

async fn remove(State(mgr): State<Manager>, Path(id): Path<i64>, Query(q): Query<RemoveQuery>) -> StatusCode {
    mgr.remove(id, q.files);
    StatusCode::NO_CONTENT
}

async fn item_action(
    State(mgr): State<Manager>,
    Path((id, action)): Path<(i64, String)>,
    body: Option<Json<Value>>,
) -> ApiResult<StatusCode> {
    let body = body.map(|Json(v)| v).unwrap_or(Value::Null);
    match action.as_str() {
        "pause" => mgr.pause(id),
        "resume" => mgr.resume(id),
        "open" => {
            mgr.open_file(id);
        }
        "folder" => {
            mgr.open_folder(id);
        }
        "refresh" => match body["url"].as_str() {
            Some(url) if !url.is_empty() => mgr.refresh(id, url),
            _ => mgr.request_refresh(id),
        },
        "queue" => mgr.move_to_queue(id, body["queue"].as_str().unwrap_or("main")),
        _ => return Err((StatusCode::NOT_FOUND, format!("unknown action {action}"))),
    }
    Ok(StatusCode::NO_CONTENT)
}

async fn global_action(State(mgr): State<Manager>, Path(action): Path<String>) -> ApiResult<Json<Value>> {
    match action.as_str() {
        "pause_all" => mgr.pause_all(),
        "resume_all" => mgr.resume_all(),
        "start_schedule" => mgr.start_scheduled(),
        "stop_schedule" => mgr.stop_scheduled(),
        "cancel_shutdown" => mgr.cancel_shutdown(),
        "clear_finished" => return Ok(Json(json!({ "removed": mgr.clear_finished() }))),
        _ => return Err((StatusCode::NOT_FOUND, format!("unknown action {action}"))),
    }
    Ok(Json(json!({ "ok": true })))
}

async fn get_settings(State(mgr): State<Manager>) -> Json<Settings> {
    Json(mgr.settings())
}

async fn put_settings(State(mgr): State<Manager>, Json(s): Json<Settings>) -> ApiResult<StatusCode> {
    mgr.update_settings(s).map_err(bad)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct BatchBody {
    pattern: String,
}

async fn batch(Json(b): Json<BatchBody>) -> Json<Value> {
    Json(json!({ "urls": tools::expand_pattern(&b.pattern, 5000) }))
}

#[derive(Deserialize)]
struct GrabBody {
    url: String,
    #[serde(default = "one_level")]
    depth: u32,
    extensions: Vec<String>,
    #[serde(default)]
    any_host: bool,
}

fn one_level() -> u32 {
    1
}

async fn grab(State(mgr): State<Manager>, Json(b): Json<GrabBody>) -> ApiResult<Json<Value>> {
    let links = tools::grab_site(&mgr.0.client, &b.url, b.depth.min(5), &b.extensions, b.any_host, 300)
        .await
        .map_err(bad)?;
    Ok(Json(json!({ "links": links })))
}

async fn take_picks(State(mgr): State<Manager>) -> Json<Vec<PickRequest>> {
    Json(mgr.take_picks())
}

async fn push_picks(State(mgr): State<Manager>, Json(p): Json<PickRequest>) -> StatusCode {
    mgr.push_picks(p);
    StatusCode::NO_CONTENT
}

async fn logins(State(mgr): State<Manager>) -> Json<Vec<String>> {
    Json(mgr.settings().login_hosts)
}

#[derive(Deserialize)]
struct LoginBody {
    host: String,
    user: String,
    password: String,
}

async fn save_login(State(mgr): State<Manager>, Json(b): Json<LoginBody>) -> ApiResult<StatusCode> {
    let host = b.host.trim().to_ascii_lowercase();
    tools::save_login(&host, &b.user, &b.password).map_err(bad)?;
    let mut s = mgr.settings();
    if !s.login_hosts.contains(&host) {
        s.login_hosts.push(host);
        mgr.update_settings(s).map_err(bad)?;
    }
    Ok(StatusCode::NO_CONTENT)
}

async fn delete_login(State(mgr): State<Manager>, Path(host): Path<String>) -> ApiResult<StatusCode> {
    tools::delete_login(&host);
    let mut s = mgr.settings();
    s.login_hosts.retain(|h| h != &host);
    mgr.update_settings(s).map_err(bad)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct TrafficQuery {
    days: Option<i64>,
}

async fn traffic(State(mgr): State<Manager>, Query(q): Query<TrafficQuery>) -> Json<Value> {
    let days = q.days.unwrap_or(30).clamp(1, 366);
    let rows: Vec<Value> = mgr.traffic(days).into_iter().map(|(d, b)| json!({ "day": d, "bytes": b })).collect();
    Json(json!(rows))
}

/// LAN address of this computer (no packet is sent).
pub fn lan_ip() -> Option<std::net::IpAddr> {
    let sock = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    sock.connect("8.8.8.8:80").ok()?;
    sock.local_addr().ok().map(|a| a.ip())
}

/// Port the phone page listens on (the main API stays on localhost).
pub fn remote_port(settings: &Settings) -> u16 {
    settings.api_port.wrapping_add(1)
}

async fn remote(State(mgr): State<Manager>) -> Json<Value> {
    let s = mgr.settings();
    let url = lan_ip().map(|ip| format!("http://{ip}:{}/m?token={}", remote_port(&s), mgr.0.token));
    let svg = url.as_ref().and_then(|u| {
        qrcode::QrCode::new(u.as_bytes()).ok().map(|q| {
            q.render::<qrcode::render::svg::Color>()
                .min_dimensions(220, 220)
                .quiet_zone(true)
                .build()
        })
    });
    Json(json!({ "enabled": s.remote_enabled, "url": url, "qr_svg": svg }))
}

async fn mobile() -> Html<&'static str> {
    Html(MOBILE_PAGE)
}

// ---------- aria2 compatible JSON-RPC --------------------------------------

fn gid(id: i64) -> String {
    format!("{id:016x}")
}

fn parse_gid(v: &Value) -> Option<i64> {
    i64::from_str_radix(v.as_str()?, 16).ok()
}

fn aria_status(v: &ItemView) -> Value {
    let status = match v.item.status {
        Status::Active => "active",
        Status::Queued => "waiting",
        Status::Paused | Status::WaitingRefresh => "paused",
        Status::Done => "complete",
        Status::Error => "error",
    };
    let path = v
        .item
        .path
        .clone()
        .or_else(|| v.item.file_name.as_ref().map(|n| v.item.dir.join(n)))
        .map(|p| p.display().to_string())
        .unwrap_or_default();
    json!({
        "gid": gid(v.item.id),
        "status": status,
        "totalLength": v.item.total.unwrap_or(0).to_string(),
        "completedLength": v.item.downloaded.to_string(),
        "downloadSpeed": (v.speed as u64).to_string(),
        "connections": v.connections.to_string(),
        "dir": v.item.dir.display().to_string(),
        "errorMessage": v.item.error.clone().unwrap_or_default(),
        "files": [{ "index": "1", "path": path, "uris": [{ "uri": v.item.url, "status": "used" }] }],
    })
}

async fn jsonrpc(State(mgr): State<Manager>, Json(req): Json<Value>) -> Json<Value> {
    if let Some(batch) = req.as_array() {
        let mut out = Vec::new();
        for r in batch {
            out.push(rpc_one(&mgr, r).await);
        }
        return Json(Value::Array(out));
    }
    Json(rpc_one(&mgr, &req).await)
}

async fn rpc_one(mgr: &Manager, req: &Value) -> Value {
    let id = req["id"].clone();
    let method = req["method"].as_str().unwrap_or_default();
    let mut params: Vec<Value> = req["params"].as_array().cloned().unwrap_or_default();
    let token_ok = params
        .first()
        .and_then(|p| p.as_str())
        .and_then(|p| p.strip_prefix("token:"))
        .is_some_and(|t| t == mgr.0.token);
    if !token_ok {
        return json!({ "jsonrpc": "2.0", "id": id, "error": { "code": 1, "message": "Unauthorized" } });
    }
    params.remove(0);
    let find = |v: &Value| parse_gid(v).and_then(|i| mgr.get(i));
    let result: Result<Value, String> = match method {
        "aria2.getVersion" => Ok(json!({ "version": "1.37.0", "enabledFeatures": ["HTTP", "HTTPS", "BitTorrent"] })),
        "aria2.addUri" => {
            let uris: Vec<String> = params
                .first()
                .and_then(|v| v.as_array())
                .map(|a| a.iter().filter_map(|u| u.as_str().map(str::to_owned)).collect())
                .unwrap_or_default();
            let opts = params.get(1).cloned().unwrap_or(Value::Null);
            match uris.split_first() {
                Some((first, rest)) => mgr
                    .add(AddRequest {
                        url: first.clone(),
                        mirrors: rest.to_vec(),
                        dir: opts["dir"].as_str().map(Into::into),
                        file_name: opts["out"].as_str().map(Into::into),
                        referer: opts["referer"].as_str().map(Into::into),
                        ..Default::default()
                    })
                    .map(|i| json!(gid(i)))
                    .map_err(|e| e.to_string()),
                None => Err("no uri".into()),
            }
        }
        "aria2.tellStatus" => params.first().and_then(find).map(|v| aria_status(&v)).ok_or("not found".into()),
        "aria2.tellActive" => Ok(json!(mgr
            .list()
            .iter()
            .filter(|v| v.item.status == Status::Active)
            .map(aria_status)
            .collect::<Vec<_>>())),
        "aria2.tellWaiting" | "aria2.tellStopped" => {
            let waiting = method == "aria2.tellWaiting";
            let offset = params.first().and_then(|v| v.as_u64()).unwrap_or(0) as usize;
            let num = params.get(1).and_then(|v| v.as_u64()).unwrap_or(1000) as usize;
            Ok(json!(mgr
                .list()
                .iter()
                .filter(|v| {
                    let s = v.item.status;
                    if waiting {
                        matches!(s, Status::Queued | Status::Paused | Status::WaitingRefresh)
                    } else {
                        matches!(s, Status::Done | Status::Error)
                    }
                })
                .skip(offset)
                .take(num)
                .map(aria_status)
                .collect::<Vec<_>>()))
        }
        "aria2.pause" | "aria2.forcePause" | "aria2.unpause" | "aria2.remove" | "aria2.forceRemove" => {
            match params.first().and_then(parse_gid) {
                Some(i) => {
                    match method {
                        "aria2.unpause" => mgr.resume(i),
                        "aria2.remove" | "aria2.forceRemove" => mgr.remove(i, false),
                        _ => mgr.pause(i),
                    }
                    Ok(json!(gid(i)))
                }
                None => Err("bad gid".into()),
            }
        }
        "aria2.pauseAll" | "aria2.forcePauseAll" => {
            mgr.pause_all();
            Ok(json!("OK"))
        }
        "aria2.unpauseAll" => {
            mgr.resume_all();
            Ok(json!("OK"))
        }
        "aria2.getGlobalStat" => {
            let list = mgr.list();
            let count = |f: &dyn Fn(Status) -> bool| list.iter().filter(|v| f(v.item.status)).count().to_string();
            Ok(json!({
                "downloadSpeed": (list.iter().map(|v| v.speed).sum::<f64>() as u64).to_string(),
                "uploadSpeed": "0",
                "numActive": count(&|s| s == Status::Active),
                "numWaiting": count(&|s| matches!(s, Status::Queued | Status::Paused)),
                "numStopped": count(&|s| matches!(s, Status::Done | Status::Error)),
            }))
        }
        "system.listMethods" => Ok(json!([
            "aria2.addUri", "aria2.tellStatus", "aria2.tellActive", "aria2.tellWaiting", "aria2.tellStopped",
            "aria2.pause", "aria2.unpause", "aria2.remove", "aria2.pauseAll", "aria2.unpauseAll",
            "aria2.getGlobalStat", "aria2.getVersion"
        ])),
        _ => Err(format!("method not found: {method}")),
    };
    match result {
        Ok(r) => json!({ "jsonrpc": "2.0", "id": id, "result": r }),
        Err(e) => json!({ "jsonrpc": "2.0", "id": id, "error": { "code": 1, "message": e } }),
    }
}
