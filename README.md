# HUE Download+

Open-source, cross-platform download manager (Windows · macOS · Linux) by HUE Creative Group.
Licensed under GPL-3.0-or-later.

مدير تحميلات مفتوح المصدر من HUE — يسرّع التحميل بتقسيم الملف، يكمل بعد الانقطاع، يلتقط التحميلات والفيديو من المتصفح، وفيه طوابير وجدولة وتورنت وتحكم من الموبايل.

## Features

- **Faster downloads** — up to 32 connections per file with dynamic segmentation (an idle connection splits the largest remaining part), mirrors, adaptive slow-down when a server throttles.
- **Resume anything** — after a crash, a restart or a lost connection; expired links are refreshed from the browser.
- **Browser integration** — Chrome, Edge, Brave, Chromium and Firefox: catches downloads by file type, size and site; right-click "download with HUE" / "download all links"; a button over playing videos (MP4/WebM, HLS, DASH via yt-dlp).
- **Video** — HLS (including AES-128) downloaded in parallel and joined with ffmpeg.
- **Torrents & magnets** (librqbit).
- **Organizing** — categories with their own folders, rules (regex → folder), checksum check, auto-extract, virus-scan command.
- **Queues & scheduler** — start/stop times, week days, shut down when done.
- **Tools** — clipboard monitor, drop basket, batch links (`file[01-50].zip`), site grabber, saved logins in the system keychain, traffic stats.
- **Phone remote** — scan a QR code to watch and add downloads from your phone on the same Wi-Fi.
- **aria2-compatible JSON-RPC** and a local REST API, so other tools can drive HUE.
- Arabic and English, right-to-left aware, light and dark. No ads, no tracking.

## Layout

| Path | What |
|---|---|
| `crates/engine` | Download engine: segmentation, resume, speed limit, HLS |
| `crates/manager` | Download list (SQLite), queues, scheduler, post-processing, local API |
| `crates/cli` | `hue` command line |
| `apps/desktop` | Desktop app: Tauri 2 shell + React UI |
| `extension/` | Browser extension (Chromium + Firefox builds) |

## Build

Needs Rust (stable) and Node 22. On Linux also: `libwebkit2gtk-4.1-dev libayatana-appindicator3-dev librsvg2-dev libdbus-1-dev`.

```
cd apps/desktop
npm ci
npm run tauri dev        # run the app
npm run tauri build      # installers (msi/nsis, dmg, AppImage/deb)
```

Other pieces:

```
cargo test --workspace                       # tests
cargo run -p hue-cli -- add <url>            # command line
cargo run -p hue-manager --bin hue-daemon    # headless server (NAS / servers)
node extension/build.mjs --zip               # extension → extension/dist
```

To load the extension while developing: open `chrome://extensions`, turn on Developer mode, "Load unpacked" → `extension/dist/chromium`. In Firefox use `about:debugging` → "Load Temporary Add-on" → `extension/dist/firefox/manifest.json`. The app registers the browser bridge on every start; the bridge is the app executable itself (started by the browser in bridge mode), so there is no separate helper program.

Video joining uses **ffmpeg** and DASH/other sites use **yt-dlp** when they are installed (on PATH or set in Settings).

## Release

Push a tag `vX.Y.Z`: GitHub Actions builds the installers for all three systems, the `hue` tool and the extension zips into a draft release.

## Code signing policy

Free code signing provided by [SignPath.io](https://signpath.io), certificate by [SignPath Foundation](https://signpath.org) (applied for; Windows builds are signed once the project is accepted).

- Committers and reviewers: [@tahaesmail92](https://github.com/tahaesmail92)
- Approvers: [@tahaesmail92](https://github.com/tahaesmail92)

Every release is built from this repository by GitHub Actions; only builds from tagged commits are signed, after manual approval.

## Privacy policy

This program will not transfer any information to other networked systems unless specifically requested by the user or the person installing or operating it. Downloads go only to the addresses you (or your browser, through the extension) give it. The local API listens on `127.0.0.1` only; the phone remote is off until you turn it on and then serves only your local network. There is no telemetry, no ads and no account.

Optional tools you install yourself (ffmpeg, yt-dlp) follow their own privacy policies.
