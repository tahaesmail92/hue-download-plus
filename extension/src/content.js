// HUE Download+ — "download this video" button over playing videos.
(() => {
  if (window.__hueGrabber) return;
  window.__hueGrabber = true;

  const rtl = (navigator.language || "").startsWith("ar");
  const L = rtl
    ? { btn: "تحميل بـ HUE", none: "شغّل الفيديو الأول عشان نلقطه", sent: "اتبعت لـ HUE Download+", page: "الصفحة كلها (yt-dlp)" }
    : { btn: "Download with HUE", none: "Play the video first so HUE can catch it", sent: "Sent to HUE Download+", page: "Whole page (yt-dlp)" };

  let mediaCount = 0;
  let host = null;
  let current = null;

  function ensureHost() {
    if (host) return host;
    host = document.createElement("div");
    host.className = "hue-dl-host";
    const shadow = host.attachShadow({ mode: "closed" });
    shadow.innerHTML = `
      <style>
        :host { all: initial; }
        .wrap { position: fixed; z-index: 2147483646; font: 600 12px/1.2 system-ui, "Segoe UI", sans-serif; direction: ${rtl ? "rtl" : "ltr"}; }
        button.main { display: flex; align-items: center; gap: 6px; border: 0; border-radius: 999px; padding: 7px 12px;
          color: #fff; background: linear-gradient(100deg, #E35657, #FE8F4B); box-shadow: 0 4px 14px rgba(227,86,87,.35); cursor: pointer; }
        button.main svg { width: 14px; height: 14px; }
        .menu { margin-top: 6px; background: #1A1A1C; color: #fff; border-radius: 10px; padding: 4px; min-width: 220px; max-width: 360px; box-shadow: 0 8px 24px rgba(0,0,0,.3); }
        .menu button { all: unset; display: block; width: 100%; box-sizing: border-box; padding: 7px 10px; border-radius: 7px; cursor: pointer; font-weight: 500;
          white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
        .menu button:hover { background: rgba(255,255,255,.1); }
        .menu small { opacity: .6; margin-inline-start: 6px; }
        .hint { padding: 7px 10px; opacity: .75; font-weight: 500; }
      </style>
      <div class="wrap" hidden>
        <button class="main"><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round"><path d="M12 4v11m0 0-4.5-4.5M12 15l4.5-4.5M5 20h14"/></svg><span>${L.btn}</span></button>
        <div class="menu" hidden></div>
      </div>`;
    document.documentElement.appendChild(host);
    const wrap = shadow.querySelector(".wrap");
    const menu = shadow.querySelector(".menu");
    shadow.querySelector("button.main").addEventListener("click", async (e) => {
      e.stopPropagation();
      if (!menu.hidden) return void (menu.hidden = true);
      const items = await chrome.runtime.sendMessage({ type: "media" });
      menu.innerHTML = "";
      if (!items.length) {
        const hint = document.createElement("div");
        hint.className = "hint";
        hint.textContent = L.none;
        menu.appendChild(hint);
      }
      for (const item of items) {
        const b = document.createElement("button");
        const name = decodeURIComponent(new URL(item.url).pathname.split("/").pop() || item.url);
        b.textContent = name;
        const small = document.createElement("small");
        small.textContent = item.kind === "hls" ? "HLS" : item.size ? `${(item.size / 1048576).toFixed(1)} MB` : item.kind.toUpperCase();
        b.appendChild(small);
        b.title = item.url;
        b.onclick = () => send({ type: "grab", item, title: document.title });
        menu.appendChild(b);
      }
      const page = document.createElement("button");
      page.textContent = L.page;
      page.onclick = () => send({ type: "page" });
      menu.appendChild(page);
      menu.hidden = false;
    });
    async function send(msg) {
      menu.hidden = true;
      const r = await chrome.runtime.sendMessage(msg);
      const label = shadow.querySelector("button.main span");
      label.textContent = r?.ok ? L.sent : r?.error || "Error";
      setTimeout(() => (label.textContent = L.btn), 2500);
    }
    document.addEventListener("click", () => (menu.hidden = true));
    host._wrap = wrap;
    return host;
  }

  function place() {
    if (!current || !current.isConnected) return hide();
    const r = current.getBoundingClientRect();
    if (r.width < 200 || r.height < 120 || r.bottom < 0 || r.top > innerHeight) return hide();
    const wrap = ensureHost()._wrap;
    wrap.hidden = false;
    wrap.style.top = `${Math.max(8, r.top + 10)}px`;
    if (rtl) wrap.style.left = `${Math.max(8, r.left + 10)}px`;
    else wrap.style.left = `${Math.min(innerWidth - 200, r.right - 190)}px`;
  }
  function hide() {
    if (host) host._wrap.hidden = true;
  }

  async function enabled() {
    const p = await chrome.storage.local.get("videoButton");
    return p.videoButton !== false;
  }

  document.addEventListener(
    "play",
    async (e) => {
      if (!(e.target instanceof HTMLVideoElement) || !(await enabled())) return;
      current = e.target;
      place();
    },
    true,
  );
  document.addEventListener(
    "mouseover",
    (e) => {
      const v = e.target instanceof HTMLVideoElement ? e.target : e.target?.closest?.("video");
      if (v && (mediaCount > 0 || !v.paused)) {
        current = v;
        enabled().then((on) => on && place());
      }
    },
    true,
  );
  addEventListener("scroll", () => current && place(), { passive: true });
  addEventListener("resize", () => current && place());

  chrome.runtime.onMessage.addListener((msg) => {
    if (msg.type === "hue-media") {
      mediaCount = msg.count;
      const v = [...document.querySelectorAll("video")].find((x) => !x.paused) || null;
      if (v) {
        current = v;
        enabled().then((on) => on && place());
      }
    }
  });
})();
