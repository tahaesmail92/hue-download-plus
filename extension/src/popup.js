const t = (k) => chrome.i18n.getMessage(k) || k;
document.documentElement.dir = chrome.i18n.getUILanguage().startsWith("ar") ? "rtl" : "ltr";
document.querySelectorAll("[data-i18n]").forEach((el) => (el.textContent = t(el.dataset.i18n)));

const $ = (id) => document.getElementById(id);

(async () => {
  const [tab] = await chrome.tabs.query({ active: true, currentWindow: true });
  const status = await chrome.runtime.sendMessage({ type: "status" });
  const state = $("state");
  state.textContent = status.ok ? t("connected") : t("appUnavailable");
  state.className = `state ${status.ok ? "ok" : "off"}`;
  if (!status.ok) state.title = status.error;

  for (const key of ["enabled", "videoButton"]) {
    $(key).checked = status.prefs[key] !== false;
    $(key).onchange = () => chrome.runtime.sendMessage({ type: "setPrefs", prefs: { [key]: $(key).checked } });
  }

  const items = await chrome.runtime.sendMessage({ type: "media", tabId: tab.id });
  const box = $("media");
  if (!items.length) {
    box.innerHTML = `<div class="empty">${t("noMedia")}</div>`;
  }
  for (const item of items) {
    const row = document.createElement("div");
    row.className = "item";
    const name = document.createElement("span");
    name.textContent = decodeURIComponent(new URL(item.url).pathname.split("/").pop() || item.url);
    name.title = item.url;
    const meta = document.createElement("small");
    meta.textContent = item.kind === "hls" ? "HLS" : item.size ? `${(item.size / 1048576).toFixed(1)} MB` : item.kind.toUpperCase();
    const btn = document.createElement("button");
    btn.textContent = t("download");
    btn.onclick = async () => {
      const r = await chrome.runtime.sendMessage({ type: "grab", tabId: tab.id, item, title: tab.title });
      btn.textContent = r?.ok ? "✓" : "!";
      if (!r?.ok) btn.title = r?.error;
    };
    row.append(name, meta, btn);
    box.appendChild(row);
  }

  $("page").onclick = async () => {
    const r = await chrome.runtime.sendMessage({ type: "page", tabId: tab.id });
    $("page").textContent = r?.ok ? "✓" : r?.error;
  };
})();
