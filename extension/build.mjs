// Builds the extension for Chromium (Chrome, Edge, Brave) and Firefox:
//   node build.mjs            -> dist/chromium, dist/firefox
//   node build.mjs --zip      -> also dist/hue-download-plus-<browser>-<version>.zip
import fs from "node:fs";
import path from "node:path";
import { execSync } from "node:child_process";

const here = import.meta.dirname;
const src = path.join(here, "src");
const dist = path.join(here, "dist");
const version = JSON.parse(fs.readFileSync(path.join(here, "../apps/desktop/package.json"), "utf8")).version;

// Public key of the fixed Chromium extension ID eimoollbncamellhfloabkpmffcggdfo
// (the native host only answers that ID).
const CHROME_KEY =
  "MIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8AMIIBCgKCAQEAq8wQuXsKLNd2FsfwOx6auLbv3fe4eFV6AZYIgjG4PviL8O6+sFUcqesOu/TVlWTR+EsEmbzQwuLhaAlBUi9TamtYnVmeEx6pS1Icl6IwOFa6BddRsSgieAcuF7TQ5xjKLFldKanNunYcaepdjxaUemU3ZraXCAVNX1bGWMUdnRwYf6+/Kdelph6gl5MSpdiH6tgJliHUO7tTB1fc6VKoTytHIorVWgMdHm8xUk9/mD29PjJGgCLKBx+c+1NTNV06SWBqpaFpMXa5fyrUvo/7KwJxbN6YSERaMCVyqu9J72YFum6LDUplzI6D25fNYklp7qKle99SnPUVUUmb17J/cQIDAQAB";

const base = {
  manifest_version: 3,
  name: "__MSG_extName__",
  description: "__MSG_extDesc__",
  version,
  default_locale: "en",
  icons: { 16: "icons/16.png", 32: "icons/32.png", 48: "icons/48.png", 128: "icons/128.png" },
  action: { default_popup: "popup.html", default_icon: { 16: "icons/16.png", 32: "icons/32.png" } },
  permissions: [
    "downloads",
    "nativeMessaging",
    "contextMenus",
    "cookies",
    "storage",
    "scripting",
    "webRequest",
    "notifications",
    "tabs",
  ],
  host_permissions: ["<all_urls>"],
  content_scripts: [{ matches: ["http://*/*", "https://*/*"], js: ["content.js"], run_at: "document_idle", all_frames: false }],
};

const targets = {
  chromium: { ...base, key: CHROME_KEY, background: { service_worker: "background.js" }, minimum_chrome_version: "116" },
  firefox: {
    ...base,
    background: { scripts: ["background.js"] },
    browser_specific_settings: { gecko: { id: "download-plus@hue.agency", strict_min_version: "115.0" } },
  },
};

fs.rmSync(dist, { recursive: true, force: true });
for (const [name, manifest] of Object.entries(targets)) {
  const out = path.join(dist, name);
  fs.cpSync(src, out, { recursive: true });
  fs.writeFileSync(path.join(out, "manifest.json"), JSON.stringify(manifest, null, 2));
  if (process.argv.includes("--zip")) {
    const zip = path.join(dist, `hue-download-plus-${name}-${version}.zip`);
    const cmd =
      process.platform === "win32"
        ? `powershell -NoProfile -Command "Compress-Archive -Path '${out}\\*' -DestinationPath '${zip}' -Force"`
        : `cd "${out}" && zip -qr "${zip}" .`;
    execSync(cmd, { stdio: "inherit" });
  }
  console.log(`built ${path.relative(here, out)}`);
}
