//! HUE Download+ browser bridge.
//!
//! The browser starts this program for each native message. It answers with
//! the local API address and token (starting the app first when it is not
//! running), and the extension then talks to the API over HTTP.
//!
//! `hue-nmhost --register` registers the bridge with the installed browsers.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let data_dir = hue_manager::default_data_dir();

    if args.iter().any(|a| a == "--register") {
        let me = std::env::current_exe().expect("own path");
        match hue_manager::native_host::register(&me, &data_dir) {
            Ok(list) => println!("registered for: {}", list.join(", ")),
            Err(e) => {
                eprintln!("register failed: {e}");
                std::process::exit(1);
            }
        }
        return;
    }

    let mut stdin = std::io::stdin().lock();
    let mut stdout = std::io::stdout().lock();
    // A browser may send several messages over one connection (connectNative).
    while let Some(msg) = read_message(&mut stdin) {
        let reply = handle(&msg, &data_dir);
        if write_message(&mut stdout, &reply).is_err() {
            break;
        }
    }
}

fn handle(msg: &Value, data_dir: &std::path::Path) -> Value {
    match msg.get("cmd").and_then(Value::as_str).unwrap_or("info") {
        "info" => match ensure_running(data_dir) {
            Ok((port, token)) => json!({ "ok": true, "base": format!("http://127.0.0.1:{port}"), "token": token }),
            Err(e) => json!({ "ok": false, "error": e }),
        },
        "ping" => json!({ "ok": true, "version": env!("CARGO_PKG_VERSION") }),
        other => json!({ "ok": false, "error": format!("unknown command {other}") }),
    }
}

fn api_info(data_dir: &std::path::Path) -> Option<(u16, String, Option<PathBuf>)> {
    let text = std::fs::read_to_string(data_dir.join("api.json")).ok()?;
    let v: Value = serde_json::from_str(&text).ok()?;
    let port = v.get("port")?.as_u64()? as u16;
    let token = v.get("token")?.as_str()?.to_string();
    let exe = v.get("exe").and_then(Value::as_str).map(PathBuf::from);
    Some((port, token, exe))
}

fn alive(port: u16) -> bool {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    TcpStream::connect_timeout(&addr, Duration::from_millis(400)).is_ok()
}

/// The app's own executable: from api.json, else next to this program.
fn app_exe(recorded: Option<PathBuf>) -> Option<PathBuf> {
    if let Some(p) = recorded.filter(|p| p.exists()) {
        return Some(p);
    }
    let me = std::env::current_exe().ok()?;
    let dir = me.parent()?;
    let names: &[&str] = if cfg!(windows) {
        &["HUE Download+.exe", "hue-download-plus.exe"]
    } else {
        &["hue-download-plus", "HUE Download+"]
    };
    names.iter().map(|n| dir.join(n)).find(|p| p.exists())
}

fn ensure_running(data_dir: &std::path::Path) -> Result<(u16, String), String> {
    let recorded = api_info(data_dir);
    if let Some((port, token, _)) = &recorded {
        if alive(*port) {
            return Ok((*port, token.clone()));
        }
    }
    let exe = app_exe(recorded.and_then(|r| r.2)).ok_or("HUE Download+ is not installed")?;
    launch(&exe).map_err(|e| format!("could not start HUE Download+: {e}"))?;

    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(20) {
        std::thread::sleep(Duration::from_millis(300));
        if let Some((port, token, _)) = api_info(data_dir) {
            if alive(port) {
                return Ok((port, token));
            }
        }
    }
    Err("HUE Download+ did not start in time".into())
}

/// The app must not inherit our stdin/stdout: they are the browser's pipe,
/// and holding them would keep the message channel open.
fn app_command(exe: &std::path::Path) -> Command {
    use std::process::Stdio;
    let mut cmd = Command::new(exe);
    cmd.arg("--minimized").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    cmd
}

/// Windows hands every inheritable handle to a child, so the app would keep
/// the browser's pipe open even with null stdio. Mark ours non-inheritable.
#[cfg(windows)]
fn stop_handle_inheritance() {
    use std::os::windows::io::AsRawHandle;
    extern "system" {
        fn SetHandleInformation(handle: *mut std::ffi::c_void, mask: u32, flags: u32) -> i32;
    }
    const HANDLE_FLAG_INHERIT: u32 = 1;
    for h in [
        std::io::stdin().as_raw_handle(),
        std::io::stdout().as_raw_handle(),
        std::io::stderr().as_raw_handle(),
    ] {
        // SAFETY: the handles are our own standard handles; the call only changes a flag.
        unsafe {
            SetHandleInformation(h.cast(), HANDLE_FLAG_INHERIT, 0);
        }
    }
}

fn launch(exe: &std::path::Path) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        stop_handle_inheritance();
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
        // Leave the browser's job object so closing the bridge does not close the app.
        let flags = DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP;
        if app_command(exe).creation_flags(flags | CREATE_BREAKAWAY_FROM_JOB).spawn().is_ok() {
            return Ok(());
        }
        app_command(exe).creation_flags(flags).spawn().map(|_| ())
    }
    #[cfg(not(windows))]
    {
        app_command(exe).spawn().map(|_| ())
    }
}

fn read_message(r: &mut impl Read) -> Option<Value> {
    let mut len = [0u8; 4];
    r.read_exact(&mut len).ok()?;
    let len = u32::from_ne_bytes(len) as usize;
    if len > 1024 * 1024 {
        return None;
    }
    let mut buf = vec![0u8; len];
    r.read_exact(&mut buf).ok()?;
    serde_json::from_slice(&buf).ok()
}

fn write_message(w: &mut impl Write, v: &Value) -> std::io::Result<()> {
    let body = v.to_string();
    w.write_all(&(body.len() as u32).to_ne_bytes())?;
    w.write_all(body.as_bytes())?;
    w.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn message_round_trip() {
        let mut buf = Vec::new();
        write_message(&mut buf, &json!({ "cmd": "ping" })).unwrap();
        let back = read_message(&mut buf.as_slice()).unwrap();
        assert_eq!(back["cmd"], "ping");
        let reply = handle(&back, std::path::Path::new("."));
        assert_eq!(reply["ok"], true);
    }
}
