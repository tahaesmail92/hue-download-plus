# HUE Download+

Open-source, cross-platform download manager (Windows · macOS · Linux) by HUE Creative Group.
Licensed under GPL-3.0-or-later.

مدير تحميلات مفتوح المصدر من HUE — يسرّع التحميل بتقسيم الملف، يكمل بعد الانقطاع، يلتقط التحميلات والفيديو من المتصفح، وفيه طوابير وجدولة وتورنت وتحكم من الموبايل.

## Layout

| Path | What |
|---|---|
| `crates/engine` | Download engine (Rust): dynamic segmentation, resume, speed limit |
| `crates/cli` | `hue` command line |
| `crates/nmhost` | Browser native-messaging host *(phase 3)* |
| `apps/desktop` | Tauri 2 + React desktop app *(phase 2)* |
| `extension/` | Chrome / Edge / Firefox extension *(phase 3)* |

## Build

```
cargo build --release
```

## Roadmap

0 setup · 1 engine + CLI · 2 desktop UI · 3 browser integration · 4 queues, scheduler, clipboard, batch, site grabber · 5 video (HLS/DASH) · 6 torrent, mirrors, checksum, phone remote, plugins · 7 release
