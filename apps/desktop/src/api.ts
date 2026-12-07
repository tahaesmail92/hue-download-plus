// Talks to the local HUE Download+ API (the same one the browser extension,
// phone page and aria2 clients use).

export type Status = "queued" | "active" | "paused" | "done" | "error" | "waiting_refresh";
export type Kind = "http" | "hls" | "ytdlp" | "torrent";

export interface Segment {
  start: number;
  end: number;
  done: number;
}

export interface Item {
  id: number;
  url: string;
  mirrors: string[];
  page_url: string | null;
  headers: string[];
  dir: string;
  file_name: string | null;
  category: string;
  kind: Kind;
  checksum: string | null;
  queue: string;
  status: Status;
  total: number | null;
  downloaded: number;
  error: string | null;
  path: string | null;
  created_at: number;
  finished_at: number | null;
  speed: number;
  eta: number | null;
  connections: number;
  segments: Segment[];
  resumable: boolean;
}

export interface Category {
  id: string;
  name_ar: string;
  name_en: string;
  extensions: string[];
  folder: string;
}

export interface Settings {
  language: "ar" | "en";
  theme: "system" | "light" | "dark";
  download_dir: string;
  connections: number;
  max_active: number;
  speed_limit: number;
  proxy: string | null;
  categories: Category[];
  rules: { pattern: string; folder: string }[];
  capture_extensions: string[];
  ignored_sites: string[];
  min_capture_size: number;
  clipboard_monitor: boolean;
  show_complete_dialog: boolean;
  browser_confirm: boolean;
  show_progress: boolean;
  sounds: boolean;
  auto_extract: boolean;
  delete_archive_after_extract: boolean;
  scan_command: string | null;
  schedule: {
    enabled: boolean;
    start: string;
    stop: string | null;
    days: number[];
    shutdown_when_done: boolean;
  };
  api_port: number;
  remote_enabled: boolean;
  start_minimized: boolean;
  login_hosts: string[];
  ytdlp_path: string | null;
}

export interface AddRequest {
  url: string;
  mirrors?: string[];
  file_name?: string | null;
  dir?: string | null;
  category?: string | null;
  referer?: string | null;
  cookies?: string | null;
  checksum?: string | null;
  kind?: Kind | null;
  start?: "now" | "later" | "schedule";
  page_url?: string | null;
}

export interface ProbeResult {
  kind: Kind;
  file_name?: string;
  total?: number | null;
  resumable?: boolean;
  category: string;
  dir: string;
}

export interface PickRequest {
  page: string | null;
  links: { url: string; name: string | null }[];
}

export const inTauri = "__TAURI_INTERNALS__" in window;

let base = "";
let token = "";

export async function connect(): Promise<void> {
  if (inTauri) {
    const { invoke } = await import("@tauri-apps/api/core");
    const info = await invoke<{ base: string; token: string }>("api_info");
    base = info.base;
    token = info.token;
    return;
  }
  // Plain browser (development): ?base=http://127.0.0.1:6801&token=…
  const q = new URLSearchParams(location.search);
  base = q.get("base") ?? localStorage.getItem("hue.base") ?? "http://127.0.0.1:6801";
  token = q.get("token") ?? localStorage.getItem("hue.token") ?? "";
  localStorage.setItem("hue.base", base);
  localStorage.setItem("hue.token", token);
}

async function call<T>(method: string, path: string, body?: unknown): Promise<T> {
  const r = await fetch(base + path, {
    method,
    headers: { Authorization: `Bearer ${token}`, "Content-Type": "application/json" },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  if (!r.ok) throw new Error((await r.text()) || r.statusText);
  const text = await r.text();
  return (text ? JSON.parse(text) : undefined) as T;
}

export const api = {
  list: () => call<Item[]>("GET", "/api/downloads"),
  one: (id: number) => call<Item>("GET", `/api/downloads/${id}`),
  pending: (key: number) => call<AddRequest & { headers?: string[]; total?: number | null }>("GET", `/api/pending/${key}`),
  acceptPending: (key: number, body: { file_name: string | null; dir: string | null; category: string | null; start: "now" | "later" }) =>
    call<{ id: number }>("POST", `/api/pending/${key}`, body),
  cancelPending: (key: number) => call<void>("DELETE", `/api/pending/${key}`),
  add: (req: AddRequest) => call<{ id: number }>("POST", "/api/downloads", req),
  probe: (url: string, headers: string[] = []) => call<ProbeResult>("POST", "/api/probe", { url, headers }),
  action: (id: number, action: string, body?: unknown) =>
    call<void>("POST", `/api/downloads/${id}/${action}`, body ?? {}),
  remove: (id: number, files: boolean) => call<void>("DELETE", `/api/downloads/${id}?files=${files}`),
  global: (action: string) => call<unknown>("POST", `/api/actions/${action}`),
  settings: () => call<Settings>("GET", "/api/settings"),
  saveSettings: (s: Settings) => call<void>("PUT", "/api/settings", s),
  batch: (pattern: string) => call<{ urls: string[] }>("POST", "/api/batch", { pattern }),
  grab: (url: string, depth: number, extensions: string[], any_host: boolean) =>
    call<{ links: { url: string; name: string; page: string }[] }>("POST", "/api/grab", {
      url,
      depth,
      extensions,
      any_host,
    }),
  picks: () => call<PickRequest[]>("GET", "/api/picks"),
  logins: () => call<string[]>("GET", "/api/logins"),
  saveLogin: (host: string, user: string, password: string) =>
    call<void>("POST", "/api/logins", { host, user, password }),
  deleteLogin: (host: string) => call<void>("DELETE", `/api/logins/${encodeURIComponent(host)}`),
  traffic: (days: number) => call<{ day: string; bytes: number }[]>("GET", `/api/traffic?days=${days}`),
  remote: () => call<{ enabled: boolean; url: string | null; qr_svg: string | null }>("GET", "/api/remote"),
  info: () => call<{ version: string; ffmpeg: boolean; ytdlp: boolean; torrent: boolean }>("GET", "/api/info"),
};

/** Wraps text in a left-to-right isolate so "12.5 MB" never flips inside Arabic text. */
const ltr = (s: string) => `⁦${s}⁩`;

export function human(bytes: number | null | undefined): string {
  return bytes == null ? "—" : ltr(humanRaw(bytes));
}

/** Transfer rate, e.g. "1.25 MB/s". */
export function rate(bytes: number | null | undefined): string {
  return bytes == null ? "—" : ltr(`${humanRaw(bytes)}/s`);
}

export function humanRaw(bytes: number): string {
  const u = ["B", "KB", "MB", "GB", "TB"];
  let v = bytes;
  let i = 0;
  while (v >= 1024 && i < u.length - 1) {
    v /= 1024;
    i++;
  }
  return i === 0 ? `${v} B` : `${v.toFixed(v < 10 ? 2 : 1)} ${u[i]}`;
}

export function duration(sec: number | null | undefined): string {
  if (sec == null || !isFinite(sec)) return "—";
  const h = Math.floor(sec / 3600);
  const m = Math.floor((sec % 3600) / 60);
  const s = Math.floor(sec % 60);
  return h > 0 ? `${h}:${String(m).padStart(2, "0")}:${String(s).padStart(2, "0")}` : `${m}:${String(s).padStart(2, "0")}`;
}

/** "2M", "500K", "0" → bytes per second */
export function parseRate(s: string): number {
  const m = s.trim().toUpperCase().match(/^([\d.]+)\s*([KMG]?)/);
  if (!m) return 0;
  const mult = { "": 1, K: 1024, M: 1024 ** 2, G: 1024 ** 3 }[m[2] as "" | "K" | "M" | "G"];
  return Math.round(parseFloat(m[1]) * mult);
}

/** File name, or the last part of the link while the name is not known yet. */
export function nameOf(i: { file_name: string | null; url: string }): string {
  if (i.file_name) return i.file_name;
  try {
    const u = new URL(i.url);
    const last = u.pathname.split("/").filter(Boolean).pop();
    return last ? decodeURIComponent(last) : u.host;
  } catch {
    return i.url;
  }
}

/** Opens the IDM-style progress window for a download (desktop app only). */
export async function openProgress(id: number): Promise<void> {
  if (!inTauri) return;
  const { invoke } = await import("@tauri-apps/api/core");
  await invoke("open_progress", { id }).catch(() => undefined);
}
