// HUE Download+ browser extension — background.
// Finds the app through the native bridge, then talks to its local API.

const HOST = "agency.hue.download_plus";
const isFirefox = typeof browser !== "undefined" && navigator.userAgent.includes("Firefox");

// ---------- Connection ----------

let conn = null; // { base, token }

async function connection(fresh) {
  if (!fresh) {
    if (conn) return conn;
    const saved = await chrome.storage.session.get("conn");
    if (saved.conn) return (conn = saved.conn);
  }
  const reply = await chrome.runtime.sendNativeMessage(HOST, { cmd: "info" });
  if (!reply?.ok) throw new Error(reply?.error || "HUE Download+ is not available");
  conn = { base: reply.base, token: reply.token };
  await chrome.storage.session.set({ conn });
  return conn;
}

/** Calls the app's API; reconnects once (the app may have restarted on a new port). */
async function call(method, path, body) {
  let lastError;
  for (const fresh of [false, true]) {
    try {
      const c = await connection(fresh);
      const res = await fetch(c.base + path, {
        method,
        headers: { "Content-Type": "application/json", Authorization: `Bearer ${c.token}` },
        body: body === undefined ? undefined : JSON.stringify(body),
      });
      if (res.status === 401) throw new Error("unauthorized");
      if (!res.ok) throw new Error((await res.text()) || `HTTP ${res.status}`);
      const text = await res.text();
      return text ? JSON.parse(text) : null;
    } catch (e) {
      lastError = e;
      conn = null;
      await chrome.storage.session.remove("conn");
    }
  }
  throw lastError;
}

let settingsCache = { at: 0, value: null };
async function appSettings() {
  if (settingsCache.value && Date.now() - settingsCache.at < 60_000) return settingsCache.value;
  const value = await call("GET", "/api/settings");
  settingsCache = { at: Date.now(), value };
  return value;
}

async function prefs() {
  return { enabled: true, videoButton: true, ...(await chrome.storage.local.get(["enabled", "videoButton"])) };
}

// ---------- Helpers ----------

async function cookiesFor(url) {
  try {
    const list = await chrome.cookies.getAll({ url });
    return list.length ? list.map((c) => `${c.name}=${c.value}`).join("; ") : null;
  } catch {
    return null;
  }
}

function extOf(nameOrUrl) {
  const path = (nameOrUrl || "").split(/[?#]/)[0];
  const last = path.split(/[\\/]/).pop() || "";
  const dot = last.lastIndexOf(".");
  return dot > 0 ? last.slice(dot + 1).toLowerCase() : "";
}

function baseName(path) {
  return (path || "").split(/[\\/]/).pop() || null;
}

function hostIgnored(url, ignored) {
  try {
    const host = new URL(url).hostname.toLowerCase();
    return ignored.some((s) => {
      const site = s.trim().toLowerCase().replace(/^\*\./, "");
      return site && (host === site || host.endsWith("." + site));
    });
  } catch {
    return true;
  }
}

function notify(title, message) {
  chrome.notifications?.create({ type: "basic", iconUrl: "icons/128.png", title, message });
}

const t = (key, subs) => chrome.i18n.getMessage(key, subs) || key;

/** Sends one download to HUE Download+. */
async function sendToHue({ url, referrer, fileName, total, kind, pageUrl }) {
  const body = {
    url,
    referer: referrer || null,
    cookies: await cookiesFor(url),
    headers: [`User-Agent: ${navigator.userAgent}`],
    file_name: fileName || null,
    total: total > 0 ? total : null,
    page_url: pageUrl || referrer || null,
  };
  if (kind) body.kind = kind;
  return call("POST", "/api/browser/add", body);
}

// ---------- Download capture ----------

// Links the user chose to keep in the browser (fallback after a failure).
const bypass = new Set();

async function shouldCapture(item) {
  const url = item.finalUrl || item.url;
  if (!/^(https?|ftp):/i.test(url) || bypass.has(url) || item.byExtensionId === chrome.runtime.id) return false;
  if (item.incognito) return false;
  const p = await prefs();
  if (!p.enabled) return false;
  const s = await appSettings();
  if (hostIgnored(url, s.ignored_sites || [])) return false;
  const ext = extOf(item.filename) || extOf(url);
  if (!(s.capture_extensions || []).some((e) => e.toLowerCase() === ext)) return false;
  const size = item.totalBytes > 0 ? item.totalBytes : item.fileSize;
  if (s.min_capture_size > 0 && size > 0 && size < s.min_capture_size) return false;
  return true;
}

async function takeOver(item) {
  const url = item.finalUrl || item.url;
  try {
    await chrome.downloads.cancel(item.id);
    await chrome.downloads.erase({ id: item.id });
  } catch {
    /* already gone */
  }
  try {
    await sendToHue({
      url,
      referrer: item.referrer,
      fileName: baseName(item.filename),
      total: item.totalBytes > 0 ? item.totalBytes : item.fileSize,
    });
  } catch (e) {
    // The app is unreachable: give the download back to the browser.
    bypass.add(url);
    chrome.downloads.download({ url });
    notify("HUE Download+", t("appUnavailable") + "\n" + String(e.message || e));
  }
}

if (!isFirefox && chrome.downloads.onDeterminingFilename) {
  // Chromium knows the real file name here.
  chrome.downloads.onDeterminingFilename.addListener((item, suggest) => {
    shouldCapture(item)
      .then((yes) => (yes ? takeOver(item) : null))
      .catch(() => null)
      .finally(() => suggest());
    return true;
  });
} else {
  chrome.downloads.onCreated.addListener((item) => {
    shouldCapture(item)
      .then((yes) => yes && takeOver(item))
      .catch(() => null);
  });
}

// ---------- Context menus ----------

function buildMenus() {
  chrome.contextMenus.removeAll(() => {
    chrome.contextMenus.create({ id: "hue-link", title: t("menuDownload"), contexts: ["link", "video", "audio", "image"] });
    chrome.contextMenus.create({ id: "hue-all", title: t("menuAll"), contexts: ["page", "selection"] });
  });
}
chrome.runtime.onInstalled.addListener(buildMenus);
chrome.runtime.onStartup.addListener(buildMenus);

async function collectLinks(tabId, selectionOnly) {
  const [res] = await chrome.scripting.executeScript({
    target: { tabId },
    args: [selectionOnly],
    func: (onlySelection) => {
      const sel = window.getSelection();
      const anchors = [...document.querySelectorAll("a[href]")].filter(
        (a) => !onlySelection || (sel && sel.rangeCount && sel.containsNode(a, true)),
      );
      const media = onlySelection ? [] : [...document.querySelectorAll("video[src], audio[src], source[src]")];
      const seen = new Set();
      const out = [];
      for (const el of [...anchors, ...media]) {
        const url = el.href || el.src;
        if (!/^(https?|ftp):/i.test(url) || seen.has(url)) continue;
        seen.add(url);
        out.push({ url, name: (el.textContent || "").trim().slice(0, 120) || null });
      }
      return out;
    },
  });
  return res?.result || [];
}

chrome.contextMenus.onClicked.addListener(async (info, tab) => {
  try {
    if (info.menuItemId === "hue-link") {
      const url = info.linkUrl || info.srcUrl;
      const kind = /\.m3u8(\?|$)/i.test(url) ? "hls" : undefined;
      await sendToHue({ url, referrer: info.pageUrl, kind, pageUrl: info.pageUrl });
    } else if (info.menuItemId === "hue-all" && tab?.id != null) {
      const links = await collectLinks(tab.id, Boolean(info.selectionText));
      if (!links.length) return notify("HUE Download+", t("noLinks"));
      await call("POST", "/api/picks", { page: info.pageUrl, links });
    }
  } catch (e) {
    notify("HUE Download+", t("appUnavailable") + "\n" + String(e.message || e));
  }
});

// ---------- Video grabber ----------

// tabId -> Map(url -> { url, kind, type, size, title })
const media = new Map();

const MEDIA_TYPES = /^(video|audio)\/|mpegurl|dash\+xml/i;
const SEGMENT = /\.(ts|m4s|aac|vtt|key)(\?|$)|[?&](range|bytes)=/i;

function header(headers, name) {
  return headers?.find((h) => h.name.toLowerCase() === name)?.value || "";
}

function kindFor(url, type) {
  if (/mpegurl/i.test(type) || /\.m3u8(\?|$)/i.test(url)) return "hls";
  if (/dash\+xml/i.test(type) || /\.mpd(\?|$)/i.test(url)) return "ytdlp";
  return "http";
}

chrome.webRequest.onHeadersReceived.addListener(
  (d) => {
    if (d.tabId < 0 || d.statusCode >= 400) return;
    const type = header(d.responseHeaders, "content-type");
    const byExt = /\.(m3u8|mpd|mp4|webm|mkv|mov|m4a|mp3)(\?|$)/i.test(d.url);
    if (!MEDIA_TYPES.test(type) && !byExt) return;
    if (SEGMENT.test(d.url) || /\/segment|chunk-|\/seg-/i.test(d.url)) return;
    const kind = kindFor(d.url, type);
    // Partial (206) responses of a plain file: keep the file, skip tiny pieces.
    const size = Number(header(d.responseHeaders, "content-length")) || 0;
    const range = header(d.responseHeaders, "content-range");
    const total = range ? Number(range.split("/")[1]) || 0 : size;
    if (kind === "http" && total > 0 && total < 300 * 1024) return;

    let list = media.get(d.tabId);
    if (!list) media.set(d.tabId, (list = new Map()));
    if (list.has(d.url)) return;
    // An HLS variant playlist is redundant once its master is known.
    if (kind === "hls" && [...list.values()].some((m) => m.kind === "hls")) return;
    list.set(d.url, { url: d.url, kind, type, size: total });
    updateBadge(d.tabId);
    chrome.tabs.sendMessage(d.tabId, { type: "hue-media", count: list.size }).catch(() => {});
  },
  { urls: ["<all_urls>"], types: ["media", "xmlhttprequest", "other"] },
  ["responseHeaders"],
);

function updateBadge(tabId) {
  const n = media.get(tabId)?.size || 0;
  chrome.action.setBadgeBackgroundColor({ color: "#E35657", tabId });
  chrome.action.setBadgeText({ text: n ? String(n) : "", tabId });
}

chrome.tabs.onRemoved.addListener((tabId) => media.delete(tabId));
chrome.tabs.onUpdated.addListener((tabId, info) => {
  if (info.status === "loading" && info.url) {
    media.delete(tabId);
    updateBadge(tabId);
  }
});

// ---------- Messages from the popup and the page button ----------

chrome.runtime.onMessage.addListener((msg, sender, reply) => {
  (async () => {
    const tabId = msg.tabId ?? sender.tab?.id;
    switch (msg.type) {
      case "status": {
        try {
          const info = await call("GET", "/api/info");
          return { ok: true, info, prefs: await prefs() };
        } catch (e) {
          return { ok: false, error: String(e.message || e), prefs: await prefs() };
        }
      }
      case "media":
        return [...(media.get(tabId)?.values() || [])];
      case "grab": {
        const tab = sender.tab || (await chrome.tabs.get(tabId));
        const title = (msg.title || tab.title || "video").replace(/[\\/:*?"<>|]+/g, " ").trim().slice(0, 120);
        const ext = msg.item.kind === "http" ? extOf(msg.item.url) || "mp4" : "mp4";
        await sendToHue({
          url: msg.item.url,
          referrer: tab.url,
          pageUrl: tab.url,
          kind: msg.item.kind,
          fileName: `${title}.${ext}`,
        });
        return { ok: true };
      }
      case "page": {
        // Whole page to yt-dlp (sites with their own players).
        const tab = sender.tab || (await chrome.tabs.get(tabId));
        await sendToHue({ url: tab.url, referrer: tab.url, kind: "ytdlp", pageUrl: tab.url });
        return { ok: true };
      }
      case "setPrefs":
        await chrome.storage.local.set(msg.prefs);
        return { ok: true };
      default:
        return null;
    }
  })()
    .then(reply)
    .catch((e) => reply({ ok: false, error: String(e.message || e) }));
  return true;
});
