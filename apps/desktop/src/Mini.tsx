// Small IDM-style windows the desktop shell opens on their own:
//  #confirm/<key>  — "Download file info" for a download caught in the browser
//  #progress/<id>  — live progress of one download
import { ReactNode, useEffect, useState } from "react";
import { CheckCircle2, FolderOpen, Pause, Play, X } from "lucide-react";
import { api, connect, duration, human, inTauri, Item, nameOf, openProgress, ProbeResult, rate, Settings } from "./api";
import { Dict, dicts, I18n, useT } from "./i18n";
import { FolderField } from "./Dialogs";

async function closeSelf() {
  if (!inTauri) return window.close();
  const { getCurrentWindow } = await import("@tauri-apps/api/window");
  await getCurrentWindow().close();
}

async function setTitle(title: string) {
  if (!inTauri) {
    document.title = title;
    return;
  }
  const { getCurrentWindow } = await import("@tauri-apps/api/window");
  await getCurrentWindow().setTitle(title).catch(() => undefined);
}

/** Connects, loads settings and applies language, direction and theme. */
function MiniShell({ children }: { children: (s: Settings) => ReactNode }) {
  const [settings, setSettings] = useState<Settings | null>(null);
  useEffect(() => {
    connect().then(async () => setSettings(await api.settings()));
  }, []);
  const lang = settings?.language ?? "en";
  const t: Dict = dicts[lang];
  useEffect(() => {
    document.documentElement.lang = lang;
    document.documentElement.dir = lang === "ar" ? "rtl" : "ltr";
    const theme = settings?.theme ?? "system";
    const dark = theme === "dark" || (theme === "system" && matchMedia("(prefers-color-scheme: dark)").matches);
    document.documentElement.dataset.theme = dark ? "dark" : "light";
  }, [lang, settings?.theme]);
  return <I18n.Provider value={{ t, lang }}>{settings ? <div className="mini">{children(settings)}</div> : null}</I18n.Provider>;
}

// ---------------------------------------------------------------- confirm

function Confirm({ settings, pendingKey }: { settings: Settings; pendingKey: number }) {
  const { t, lang } = useT();
  const [url, setUrl] = useState("");
  const [gone, setGone] = useState(false);
  const [probe, setProbe] = useState<ProbeResult | null>(null);
  const [total, setTotal] = useState<number | null>(null);
  const [name, setName] = useState("");
  const [dir, setDir] = useState("");
  const [category, setCategory] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");

  useEffect(() => {
    setTitle(t.confirmTitle);
    (async () => {
      const req = await api.pending(pendingKey).catch(() => null);
      if (!req) return setGone(true);
      setUrl(req.url);
      setTotal(req.total ?? null);
      setName(req.file_name ?? nameOf({ file_name: null, url: req.url }));
      const headers = [...(req.headers ?? [])];
      if (req.referer) headers.push(`Referer: ${req.referer}`);
      if (req.cookies) headers.push(`Cookie: ${req.cookies}`);
      try {
        const p = await api.probe(req.url, headers);
        setProbe(p);
        if (!req.file_name && p.file_name) setName(p.file_name);
        if (p.total != null) setTotal(p.total);
        setDir(p.dir);
        setCategory(p.category);
      } catch {
        // The browser already had the file; size and folder fall back to defaults.
        setDir(settings.download_dir);
        setCategory("other");
      }
    })();
  }, [pendingKey]);

  // Closing the window with its own X button cancels the download.
  useEffect(() => {
    if (!inTauri) return;
    let off: (() => void) | undefined;
    import("@tauri-apps/api/window").then(({ getCurrentWindow }) =>
      getCurrentWindow()
        .onCloseRequested(() => api.cancelPending(pendingKey).catch(() => undefined))
        .then((f) => (off = f)),
    );
    return () => off?.();
  }, [pendingKey]);

  const go = async (start: "now" | "later") => {
    setBusy(true);
    try {
      const { id } = await api.acceptPending(pendingKey, { file_name: name || null, dir: dir || null, category: category || null, start });
      if (start === "now" && settings.show_progress) await openProgress(id);
      await closeSelf();
    } catch (e) {
      setError(String(e).slice(0, 200));
      setBusy(false);
    }
  };

  const cancel = async () => {
    await api.cancelPending(pendingKey).catch(() => undefined);
    await closeSelf();
  };

  if (gone) {
    return (
      <>
        <div className="mini-body">
          <div className="note">{t.linkGone}</div>
        </div>
        <footer>
          <button className="btn" onClick={closeSelf}>{t.close}</button>
        </footer>
      </>
    );
  }

  return (
    <>
      <div className="mini-body">
        <h3>{t.confirmTitle}</h3>
        <div className="note ltr ellipsis" title={url}>{url}</div>
        <div className="row">
          <label className="f" style={{ flex: 2 }}>
            {t.fileName}
            <input className="field" value={name} onChange={(e) => setName(e.target.value)} />
          </label>
          <label className="f">
            {t.category}
            <select
              className="field"
              value={category}
              onChange={(e) => {
                setCategory(e.target.value);
                const c = settings.categories.find((c) => c.id === e.target.value);
                const root = settings.download_dir.replace(/[\\/]+$/, "");
                const sep = root.includes("\\") ? "\\" : "/";
                setDir(`${root}${sep}${c ? c.folder : "Other"}`);
              }}
            >
              {settings.categories.map((c) => (
                <option key={c.id} value={c.id}>
                  {lang === "ar" ? c.name_ar : c.name_en}
                </option>
              ))}
              <option value="other">{t.other}</option>
            </select>
          </label>
        </div>
        <FolderField label={t.saveTo} value={dir} onChange={setDir} />
        <div className="note">
          {t.size}: {total != null ? human(total) : probe ? t.unknownSize : t.checking}
          {probe?.kind === "http" && <> · {probe.resumable ? t.resumable : t.notResumable}</>}
        </div>
        {error && <div className="note" style={{ color: "var(--danger)" }}>{error}</div>}
      </div>
      <footer>
        <button className="btn" disabled={busy} onClick={cancel}>{t.cancel}</button>
        <button className="btn" disabled={busy} onClick={() => go("later")}>{t.downloadLater}</button>
        <button className="btn primary" autoFocus disabled={busy} onClick={() => go("now")}>
          <Play /> {t.downloadNow}
        </button>
      </footer>
    </>
  );
}

// ---------------------------------------------------------------- progress

function Progress({ id }: { id: number }) {
  const { t } = useT();
  const [item, setItem] = useState<Item | null>(null);
  const [gone, setGone] = useState(false);

  useEffect(() => {
    let stop = false;
    const tick = async () => {
      try {
        const it = await api.one(id);
        if (stop) return;
        setItem(it);
      } catch {
        if (!stop) setGone(true);
      }
    };
    tick();
    const timer = window.setInterval(tick, 500);
    return () => {
      stop = true;
      clearInterval(timer);
    };
  }, [id]);

  const total = item?.total ?? 0;
  const pct = item && total > 0 ? Math.min(100, (item.downloaded / total) * 100) : null;

  useEffect(() => {
    if (!item) return;
    const label = item.status === "done" ? t.completeTitle : pct != null ? `${pct.toFixed(0)}% ${nameOf(item)}` : nameOf(item);
    setTitle(label);
  }, [item?.status, pct == null ? null : Math.floor(pct)]);

  if (gone) {
    return (
      <>
        <div className="mini-body">
          <div className="note">{t.linkGone}</div>
        </div>
        <footer>
          <button className="btn" onClick={closeSelf}>{t.close}</button>
        </footer>
      </>
    );
  }
  if (!item) return null;

  if (item.status === "done") {
    return (
      <>
        <div className="mini-body">
          <div className="probe">
            <CheckCircle2 color="var(--success)" size={30} />
            <div style={{ minWidth: 0 }}>
              <div style={{ fontWeight: 700 }}>{t.completeTitle}</div>
              <div className="ellipsis">{nameOf(item)}</div>
              <div className="note ltr ellipsis">{item.path ?? item.dir}</div>
            </div>
          </div>
          <dl className="kv">
            <dt>{t.size}</dt>
            <dd>{human(item.total ?? item.downloaded)}</dd>
          </dl>
        </div>
        <footer>
          <button className="btn" onClick={closeSelf}>{t.close}</button>
          <button className="btn" onClick={() => api.action(id, "folder").then(closeSelf)}>
            <FolderOpen /> {t.openFolder}
          </button>
          <button className="btn primary" autoFocus onClick={() => api.action(id, "open").then(closeSelf)}>
            <Play /> {t.open}
          </button>
        </footer>
      </>
    );
  }

  const active = item.status === "active" || item.status === "queued";
  return (
    <>
      <div className="mini-body">
        <h3 className="ellipsis" title={nameOf(item)}>{nameOf(item)}</h3>
        <div className="note ltr ellipsis" title={item.url}>{item.url}</div>
        <div className="bigpct">
          <span>{pct != null ? `${pct.toFixed(1)}%` : "…"}</span>
          <span className={`pill ${item.status}`}>{t[`st_${item.status}` as const]}</span>
        </div>
        <div className="bar">
          <i style={{ width: `${pct ?? 0}%` }} />
        </div>
        {item.segments.length > 0 && total > 0 && (
          <div className="segbar slim" title={`${item.segments.length}`}>
            {item.segments.map((s, i) => (
              <i key={i} style={{ left: `${(s.start / total) * 100}%`, width: `${(Math.min(s.done, s.end - s.start) / total) * 100}%` }} />
            ))}
          </div>
        )}
        <dl className="kv">
          <dt>{t.size}</dt>
          <dd>{human(item.total)}</dd>
          <dt>{t.downloaded}</dt>
          <dd>{human(item.downloaded)}</dd>
          <dt>{t.transferRate}</dt>
          <dd>{item.status === "active" ? rate(item.speed) : "—"}</dd>
          <dt>{t.timeLeft}</dt>
          <dd>{item.status === "active" ? duration(item.eta) : "—"}</dd>
          <dt>{t.connections}</dt>
          <dd>{item.connections || "—"}</dd>
          <dt>{t.resumeCapability}</dt>
          <dd>{item.resumable ? t.yes : t.no}</dd>
        </dl>
        {item.error && <div className="note" style={{ color: "var(--danger)" }}>{item.error}</div>}
      </div>
      <footer>
        <button className="btn" onClick={closeSelf}>{t.hide}</button>
        {active ? (
          <button className="btn" onClick={() => api.action(id, "pause")}>
            <Pause /> {t.pause}
          </button>
        ) : (
          <button className="btn primary" onClick={() => api.action(id, "resume")}>
            <Play /> {t.resume}
          </button>
        )}
        <button className="btn" onClick={() => api.action(id, "pause").then(closeSelf)}>
          <X /> {t.cancel}
        </button>
      </footer>
    </>
  );
}

export function MiniWindow({ route }: { route: string }) {
  const [kind, raw] = route.split("/");
  const n = Number(raw);
  return (
    <MiniShell>
      {(s) => (kind === "confirm" ? <Confirm settings={s} pendingKey={n} /> : <Progress id={n} />)}
    </MiniShell>
  );
}
