import { ReactNode, useEffect, useMemo, useState } from "react";
import { CheckCircle2, FolderOpen, Play, X } from "lucide-react";
import { api, human, humanRaw, rate as rateText, inTauri, Item, PickRequest, ProbeResult, Settings, parseRate, nameOf, openProgress } from "./api";
import { useT } from "./i18n";

function Dialog(props: { title: string; onClose: () => void; children: ReactNode; footer?: ReactNode; wide?: boolean; tabs?: ReactNode }) {
  return (
    <div className="overlay" onMouseDown={(e) => e.target === e.currentTarget && props.onClose()}>
      <div className={`dialog ${props.wide ? "wide" : ""}`} onKeyDown={(e) => e.key === "Escape" && props.onClose()}>
        <header>
          <h3>{props.title}</h3>
          <button className="btn ghost icon" onClick={props.onClose}>
            <X />
          </button>
        </header>
        {props.tabs}
        <div className="body">{props.children}</div>
        {props.footer && <footer>{props.footer}</footer>}
      </div>
    </div>
  );
}

async function pickFolder(current: string): Promise<string | null> {
  if (!inTauri) return null;
  const { open } = await import("@tauri-apps/plugin-dialog");
  const r = await open({ directory: true, defaultPath: current });
  return typeof r === "string" ? r : null;
}

export function FolderField({ value, onChange, label }: { value: string; onChange: (v: string) => void; label: string }) {
  const { t } = useT();
  return (
    <label className="f">
      {label}
      <div className="row">
        <input className="field ltr" value={value} onChange={(e) => onChange(e.target.value)} />
        {inTauri && (
          <button
            type="button"
            className="btn"
            style={{ flex: "none" }}
            onClick={async () => {
              const p = await pickFolder(value);
              if (p) onChange(p);
            }}
          >
            <FolderOpen /> {t.browse}
          </button>
        )}
      </div>
    </label>
  );
}

const lines = (s: string) =>
  s
    .split(/[\r\n\s]+/)
    .map((x) => x.trim())
    .filter(Boolean);

// ---------------------------------------------------------------- add

export function AddDialog({ settings, initial, onClose, onAdded }: { settings: Settings; initial: string; onClose: () => void; onAdded: (n: number) => void }) {
  const { t, lang } = useT();
  const [text, setText] = useState(initial);
  const [probe, setProbe] = useState<ProbeResult | null>(null);
  const [probing, setProbing] = useState(false);
  const [error, setError] = useState("");
  const [name, setName] = useState("");
  const [dir, setDir] = useState("");
  const [category, setCategory] = useState("");
  const [checksum, setChecksum] = useState("");
  const [mirrors, setMirrors] = useState("");
  const [referer, setReferer] = useState("");
  const [cookies, setCookies] = useState("");
  const [advanced, setAdvanced] = useState(false);
  const [ytdlp, setYtdlp] = useState(false);
  const urls = lines(text).filter((u) => /^(https?|ftp|magnet):/i.test(u));
  const single = urls.length === 1;

  useEffect(() => {
    setProbe(null);
    setError("");
    if (!single) return;
    const url = urls[0];
    const timer = setTimeout(async () => {
      setProbing(true);
      try {
        const p = await api.probe(url, referer ? [`Referer: ${referer}`] : []);
        setProbe(p);
        setName(p.file_name ?? "");
        setDir(p.dir);
        setCategory(p.category);
      } catch (e) {
        setError(String(e).slice(0, 200));
      } finally {
        setProbing(false);
      }
    }, 350);
    return () => clearTimeout(timer);
  }, [text]);

  const submit = async (start: "now" | "later" | "schedule") => {
    try {
      for (const url of urls) {
        const { id } = await api.add({
          url,
          start,
          file_name: single && name ? name : null,
          dir: single && dir ? dir : null,
          category: single && category ? category : null,
          checksum: single && checksum ? checksum : null,
          mirrors: single ? lines(mirrors) : [],
          referer: referer || null,
          cookies: cookies || null,
          kind: ytdlp ? "ytdlp" : null,
        });
        if (single && start === "now" && settings.show_progress) await openProgress(id);
      }
      onAdded(urls.length);
    } catch (e) {
      setError(String(e));
    }
  };

  return (
    <Dialog
      title={t.add}
      onClose={onClose}
      footer={
        <>
          <button className="btn" disabled={!urls.length} onClick={() => submit("schedule")}>
            {t.addToSchedule}
          </button>
          <button className="btn" disabled={!urls.length} onClick={() => submit("later")}>
            {t.later}
          </button>
          <button className="btn primary" disabled={!urls.length} onClick={() => submit("now")}>
            <Play /> {t.downloadNow}
          </button>
        </>
      }
    >
      <label className="f">
        {t.urls}
        <textarea className="field ltr" autoFocus rows={single || !urls.length ? 2 : 5} value={text} onChange={(e) => setText(e.target.value)} placeholder="https://…" />
      </label>
      {single && (
        <>
          {probing && <div className="note">{t.checking}</div>}
          {probe && (
            <div className="probe">
              <div className="big">{probe.total != null ? human(probe.total) : probe.kind === "http" ? t.unknownSize : probe.kind.toUpperCase()}</div>
              <div className="note">{probe.kind === "http" ? (probe.resumable ? t.resumable : t.notResumable) : ""}</div>
            </div>
          )}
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
        </>
      )}
      <button className="btn ghost" style={{ alignSelf: "flex-start" }} onClick={() => setAdvanced(!advanced)}>
        {advanced ? "▾" : "▸"} {t.advanced}
      </button>
      {advanced && (
        <>
          {single && (
            <>
              <label className="f">
                {t.checksum}
                <input className="field ltr" placeholder={t.checksumHint} value={checksum} onChange={(e) => setChecksum(e.target.value)} />
              </label>
              <label className="f">
                {t.mirrors}
                <textarea className="field ltr" rows={2} value={mirrors} onChange={(e) => setMirrors(e.target.value)} />
              </label>
            </>
          )}
          <div className="row">
            <label className="f">
              {t.referer}
              <input className="field ltr" value={referer} onChange={(e) => setReferer(e.target.value)} />
            </label>
            <label className="f">
              {t.cookies}
              <input className="field ltr" value={cookies} onChange={(e) => setCookies(e.target.value)} />
            </label>
          </div>
          <label className="check">
            <input type="checkbox" checked={ytdlp} onChange={(e) => setYtdlp(e.target.checked)} /> {t.videoPage}
          </label>
        </>
      )}
      {error && <div className="note" style={{ color: "var(--danger)" }}>{error}</div>}
    </Dialog>
  );
}

// ---------------------------------------------------------------- details

export function DetailsDialog({ item, onClose }: { item?: Item; onClose: () => void }) {
  const { t } = useT();
  if (!item) return null;
  const total = item.total ?? 0;
  return (
    <Dialog title={nameOf(item)} onClose={onClose} wide>
      {item.segments.length > 0 && total > 0 && (
        <div className="segbar" title={`${item.segments.length} segments`}>
          {item.segments.map((s, i) => (
            <i key={i} style={{ left: `${(s.start / total) * 100}%`, width: `${(Math.min(s.done, s.end - s.start) / total) * 100}%` }} />
          ))}
        </div>
      )}
      <dl className="kv">
        <dt>{t.status}</dt>
        <dd>
          <span className={`pill ${item.status}`}>{t[`st_${item.status}` as const]}</span> {item.error}
        </dd>
        <dt>{t.downloaded}</dt>
        <dd>
          {human(item.downloaded)} / {human(item.total)}
        </dd>
        <dt>{t.speed}</dt>
        <dd>{item.status === "active" ? rateText(item.speed) : "—"}</dd>
        <dt>{t.connections}</dt>
        <dd>{item.connections || "—"}</dd>
        <dt>{t.url}</dt>
        <dd className="ltr">{item.url}</dd>
        {item.mirrors.length > 0 && (
          <>
            <dt>{t.mirrors}</dt>
            <dd className="ltr">{item.mirrors.join("\n")}</dd>
          </>
        )}
        <dt>{t.saveTo}</dt>
        <dd className="ltr">{item.path ?? item.dir}</dd>
        {item.checksum && (
          <>
            <dt>{t.checksum}</dt>
            <dd className="ltr">{item.checksum}</dd>
          </>
        )}
      </dl>
    </Dialog>
  );
}

// ---------------------------------------------------------------- batch

export function BatchDialog({ onClose, onDone }: { onClose: () => void; onDone: () => void }) {
  const { t } = useT();
  const [pattern, setPattern] = useState("");
  const [urls, setUrls] = useState<string[]>([]);
  useEffect(() => {
    const id = setTimeout(() => {
      if (pattern.includes("[")) api.batch(pattern).then((r) => setUrls(r.urls)).catch(() => setUrls([]));
      else setUrls([]);
    }, 250);
    return () => clearTimeout(id);
  }, [pattern]);
  return (
    <Dialog
      title={t.batch}
      onClose={onClose}
      footer={
        <button
          className="btn primary"
          disabled={!urls.length}
          onClick={async () => {
            for (const url of urls) await api.add({ url, start: "now" });
            onDone();
            onClose();
          }}
        >
          {t.addAll} ({urls.length})
        </button>
      }
    >
      <label className="f">
        {t.pattern}
        <input className="field ltr" autoFocus value={pattern} placeholder={t.patternHint} onChange={(e) => setPattern(e.target.value)} />
      </label>
      {urls.length > 0 && (
        <div className="list">
          {urls.slice(0, 200).map((u) => (
            <div className="li ltr" key={u}>
              <span>{u}</span>
            </div>
          ))}
        </div>
      )}
    </Dialog>
  );
}

// ---------------------------------------------------------------- picker (shared)

function LinkPicker({ links, onAdd }: { links: { url: string; name?: string | null }[]; onAdd: (urls: string[]) => void }) {
  const { t } = useT();
  const [checked, setChecked] = useState<Set<string>>(new Set(links.map((l) => l.url)));
  const [ext, setExt] = useState("");
  const shown = useMemo(
    () => links.filter((l) => !ext || l.url.toLowerCase().split("?")[0].endsWith("." + ext.toLowerCase().replace(/^\./, ""))),
    [links, ext],
  );
  const chosen = shown.filter((l) => checked.has(l.url)).map((l) => l.url);
  return (
    <>
      <div className="row">
        <label className="check" style={{ flex: "none" }}>
          <input
            type="checkbox"
            checked={chosen.length === shown.length && shown.length > 0}
            onChange={(e) => setChecked(e.target.checked ? new Set(shown.map((l) => l.url)) : new Set())}
          />
          {t.selectAll}
        </label>
        <input className="field ltr" placeholder="mp4 / zip / pdf…" value={ext} onChange={(e) => setExt(e.target.value)} />
        <button className="btn primary" style={{ flex: "none" }} disabled={!chosen.length} onClick={() => onAdd(chosen)}>
          {t.addSelected} ({chosen.length})
        </button>
      </div>
      <div className="list">
        {shown.map((l) => (
          <label className="li check" key={l.url} title={l.url}>
            <input
              type="checkbox"
              checked={checked.has(l.url)}
              onChange={(e) => {
                const n = new Set(checked);
                e.target.checked ? n.add(l.url) : n.delete(l.url);
                setChecked(n);
              }}
            />
            <span className="ltr">{l.name || l.url}</span>
          </label>
        ))}
      </div>
    </>
  );
}

export function GrabberDialog({ settings, onClose, onDone }: { settings: Settings; onClose: () => void; onDone: () => void }) {
  const { t } = useT();
  const [url, setUrl] = useState("");
  const [depth, setDepth] = useState(1);
  const [exts, setExts] = useState(settings.capture_extensions.join(" "));
  const [anyHost, setAnyHost] = useState(false);
  const [busy, setBusy] = useState(false);
  const [links, setLinks] = useState<{ url: string; name: string }[] | null>(null);
  const [error, setError] = useState("");
  return (
    <Dialog title={t.grabber} onClose={onClose} wide>
      <div className="row">
        <label className="f" style={{ flex: 3 }}>
          {t.startUrl}
          <input className="field ltr" autoFocus value={url} onChange={(e) => setUrl(e.target.value)} placeholder="https://…" />
        </label>
        <label className="f">
          {t.depth}
          <input className="field" type="number" min={0} max={5} value={depth} onChange={(e) => setDepth(+e.target.value)} />
        </label>
      </div>
      <label className="f">
        {t.extensions}
        <input className="field ltr" value={exts} onChange={(e) => setExts(e.target.value)} />
      </label>
      <div className="row">
        <label className="check">
          <input type="checkbox" checked={anyHost} onChange={(e) => setAnyHost(e.target.checked)} /> {t.anyHost}
        </label>
        <button
          className="btn primary"
          style={{ flex: "none" }}
          disabled={!url || busy}
          onClick={async () => {
            setBusy(true);
            setError("");
            try {
              setLinks((await api.grab(url, depth, lines(exts), anyHost)).links);
            } catch (e) {
              setError(String(e));
            }
            setBusy(false);
          }}
        >
          {busy ? t.checking : t.start}
        </button>
      </div>
      {error && <div className="note" style={{ color: "var(--danger)" }}>{error}</div>}
      {links && (
        <>
          <div className="note">
            {links.length} {t.found}
          </div>
          <LinkPicker
            links={links}
            onAdd={async (urls) => {
              for (const u of urls) await api.add({ url: u, start: "now", referer: url });
              onDone();
              onClose();
            }}
          />
        </>
      )}
    </Dialog>
  );
}

export function PicksDialog({ picks, onClose, onDone }: { picks: PickRequest[]; onClose: () => void; onDone: () => void }) {
  const { t } = useT();
  const links = picks.flatMap((p) => p.links);
  const page = picks.find((p) => p.page)?.page ?? null;
  return (
    <Dialog title={`${t.pickTitle} (${links.length})`} onClose={onClose} wide>
      <LinkPicker
        links={links}
        onAdd={async (urls) => {
          for (const u of urls) await api.add({ url: u, start: "now", referer: page, page_url: page });
          onDone();
          onClose();
        }}
      />
    </Dialog>
  );
}

// ---------------------------------------------------------------- scheduler

export function SchedulerDialog({ settings, onClose, onSaved }: { settings: Settings; onClose: () => void; onSaved: () => void }) {
  const { t } = useT();
  const [s, setS] = useState(settings.schedule);
  const dayNames = [t.sun, t.mon, t.tue, t.wed, t.thu, t.fri, t.sat];
  const save = async () => {
    await api.saveSettings({ ...settings, schedule: s });
    onSaved();
    onClose();
  };
  return (
    <Dialog
      title={t.scheduler}
      onClose={onClose}
      footer={
        <>
          <button className="btn" onClick={() => api.global("stop_schedule")}>
            {t.stopNow}
          </button>
          <button className="btn" onClick={() => api.global("start_schedule")}>
            {t.startNow}
          </button>
          <button className="btn primary" onClick={save}>
            {t.save}
          </button>
        </>
      }
    >
      <label className="check">
        <input type="checkbox" checked={s.enabled} onChange={(e) => setS({ ...s, enabled: e.target.checked })} /> {t.enableScheduler}
      </label>
      <div className="row">
        <label className="f">
          {t.startAt}
          <input className="field" type="time" value={s.start} onChange={(e) => setS({ ...s, start: e.target.value })} />
        </label>
        <label className="f">
          {t.stopAt}
          <input className="field" type="time" value={s.stop ?? ""} onChange={(e) => setS({ ...s, stop: e.target.value || null })} />
        </label>
      </div>
      <div className="f">
        {t.days} <span className="note">({s.days.length ? "" : t.everyDay})</span>
        <div className="days">
          {dayNames.map((d, i) => (
            <button
              key={i}
              className={s.days.includes(i) ? "on" : ""}
              onClick={() => setS({ ...s, days: s.days.includes(i) ? s.days.filter((x) => x !== i) : [...s.days, i].sort() })}
            >
              {d}
            </button>
          ))}
        </div>
      </div>
      <label className="check">
        <input type="checkbox" checked={s.shutdown_when_done} onChange={(e) => setS({ ...s, shutdown_when_done: e.target.checked })} />
        {t.shutdownWhenDone}
      </label>
    </Dialog>
  );
}

// ---------------------------------------------------------------- settings

export function SettingsDialog({ settings, onClose, onSaved }: { settings: Settings; onClose: () => void; onSaved: () => void }) {
  const { t, lang } = useT();
  const [s, setS] = useState<Settings>(settings);
  const [tab, setTab] = useState("general");
  const [rate, setRate] = useState(settings.speed_limit ? humanRaw(settings.speed_limit).replace(/\s|B/g, "") : "0");
  const [logins, setLogins] = useState<string[]>([]);
  const [login, setLogin] = useState({ host: "", user: "", password: "" });
  const [rule, setRule] = useState({ pattern: "", folder: "" });
  useEffect(() => {
    api.logins().then(setLogins);
  }, []);
  const up = (p: Partial<Settings>) => setS({ ...s, ...p });
  const tabs = ["general", "connection", "browser", "rules", "logins", "tools"] as const;
  const save = async () => {
    await api.saveSettings({ ...s, speed_limit: parseRate(rate) });
    onSaved();
    onClose();
  };
  return (
    <Dialog
      title={t.settings}
      onClose={onClose}
      wide
      tabs={
        <div className="tabs">
          {tabs.map((x) => (
            <button key={x} className={`tab ${tab === x ? "active" : ""}`} onClick={() => setTab(x)}>
              {t[x]}
            </button>
          ))}
        </div>
      }
      footer={
        <button className="btn primary" onClick={save}>
          {t.save}
        </button>
      }
    >
      {tab === "general" && (
        <>
          <div className="row">
            <label className="f">
              {t.language}
              <select className="field" value={s.language} onChange={(e) => up({ language: e.target.value as "ar" | "en" })}>
                <option value="en">English</option>
                <option value="ar">العربية</option>
              </select>
            </label>
            <label className="f">
              {t.theme}
              <select className="field" value={s.theme} onChange={(e) => up({ theme: e.target.value as Settings["theme"] })}>
                <option value="system">{t.themeSystem}</option>
                <option value="light">{t.themeLight}</option>
                <option value="dark">{t.themeDark}</option>
              </select>
            </label>
          </div>
          <FolderField label={t.downloadDir} value={s.download_dir} onChange={(v) => up({ download_dir: v })} />
          <div className="f">
            {t.folders}
            <div className="list">
              {s.categories.map((c, i) => (
                <div className="li" key={c.id}>
                  <span style={{ width: 90, flex: "none" }}>{lang === "ar" ? c.name_ar : c.name_en}</span>
                  <input
                    className="field"
                    style={{ width: 110, flex: "none" }}
                    value={c.folder}
                    title={t.catFolder}
                    onChange={(e) => {
                      const cats = [...s.categories];
                      cats[i] = { ...c, folder: e.target.value };
                      up({ categories: cats });
                    }}
                  />
                  <input
                    className="field ltr"
                    style={{ flex: 1 }}
                    value={c.extensions.join(" ")}
                    title={t.catExt}
                    onChange={(e) => {
                      const cats = [...s.categories];
                      cats[i] = { ...c, extensions: lines(e.target.value) };
                      up({ categories: cats });
                    }}
                  />
                </div>
              ))}
            </div>
          </div>
          <label className="check">
            <input type="checkbox" checked={s.clipboard_monitor} onChange={(e) => up({ clipboard_monitor: e.target.checked })} /> {t.clipboard}
          </label>
          <label className="check">
            <input type="checkbox" checked={s.browser_confirm} onChange={(e) => up({ browser_confirm: e.target.checked })} /> {t.confirmBrowser}
          </label>
          <label className="check">
            <input type="checkbox" checked={s.show_progress} onChange={(e) => up({ show_progress: e.target.checked })} /> {t.showProgress}
          </label>
          <label className="check">
            <input type="checkbox" checked={s.show_complete_dialog} onChange={(e) => up({ show_complete_dialog: e.target.checked })} /> {t.completeDialog}
          </label>
          <label className="check">
            <input type="checkbox" checked={s.sounds} onChange={(e) => up({ sounds: e.target.checked })} /> {t.sounds}
          </label>
          <label className="check">
            <input type="checkbox" checked={s.start_minimized} onChange={(e) => up({ start_minimized: e.target.checked })} /> {t.startMinimized}
          </label>
        </>
      )}
      {tab === "connection" && (
        <>
          <div className="row">
            <label className="f">
              {t.perDownloadConnections}
              <input className="field" type="number" min={1} max={32} value={s.connections} onChange={(e) => up({ connections: +e.target.value })} />
            </label>
            <label className="f">
              {t.maxActive}
              <input className="field" type="number" min={1} max={20} value={s.max_active} onChange={(e) => up({ max_active: +e.target.value })} />
            </label>
          </div>
          <label className="f">
            {t.speedLimit}
            <input className="field ltr" value={rate} onChange={(e) => setRate(e.target.value)} />
          </label>
          <label className="f">
            {t.proxy}
            <input className="field ltr" value={s.proxy ?? ""} placeholder="socks5://127.0.0.1:1080" onChange={(e) => up({ proxy: e.target.value || null })} />
          </label>
        </>
      )}
      {tab === "browser" && (
        <>
          <div className="note">{t.extensionHelp}</div>
          <label className="f">
            {t.captureExt}
            <textarea className="field ltr" rows={3} value={s.capture_extensions.join(" ")} onChange={(e) => up({ capture_extensions: lines(e.target.value) })} />
          </label>
          <label className="f">
            {t.ignoredSites}
            <textarea className="field ltr" rows={3} value={s.ignored_sites.join("\n")} onChange={(e) => up({ ignored_sites: lines(e.target.value) })} />
          </label>
          <label className="f">
            {t.minCapture}
            <input className="field" type="number" min={0} value={Math.round(s.min_capture_size / 1024)} onChange={(e) => up({ min_capture_size: +e.target.value * 1024 })} />
          </label>
        </>
      )}
      {tab === "rules" && (
        <>
          <div className="list">
            {s.rules.map((r, i) => (
              <div className="li" key={i}>
                <span className="ltr" style={{ flex: 1 }}>{r.pattern}</span>
                <span className="ltr" style={{ flex: 1 }}>{r.folder}</span>
                <button className="btn ghost icon" onClick={() => up({ rules: s.rules.filter((_, j) => j !== i) })}>
                  <X />
                </button>
              </div>
            ))}
          </div>
          <div className="row">
            <label className="f">
              {t.rulePattern}
              <input className="field ltr" value={rule.pattern} placeholder="github\.com|\.iso$" onChange={(e) => setRule({ ...rule, pattern: e.target.value })} />
            </label>
            <label className="f">
              {t.ruleFolder}
              <input className="field ltr" value={rule.folder} onChange={(e) => setRule({ ...rule, folder: e.target.value })} />
            </label>
            <button
              className="btn"
              style={{ flex: "none" }}
              disabled={!rule.pattern || !rule.folder}
              onClick={() => {
                up({ rules: [...s.rules, rule] });
                setRule({ pattern: "", folder: "" });
              }}
            >
              {t.addRule}
            </button>
          </div>
        </>
      )}
      {tab === "logins" && (
        <>
          <div className="note">{t.loginHint}</div>
          <div className="list">
            {logins.map((h) => (
              <div className="li" key={h}>
                <span className="ltr" style={{ flex: 1 }}>{h}</span>
                <button className="btn ghost icon" onClick={() => api.deleteLogin(h).then(() => api.logins().then(setLogins))}>
                  <X />
                </button>
              </div>
            ))}
          </div>
          <div className="row">
            <label className="f">
              {t.host}
              <input className="field ltr" value={login.host} placeholder="files.example.com" onChange={(e) => setLogin({ ...login, host: e.target.value })} />
            </label>
            <label className="f">
              {t.user}
              <input className="field ltr" value={login.user} onChange={(e) => setLogin({ ...login, user: e.target.value })} />
            </label>
            <label className="f">
              {t.password}
              <input className="field ltr" type="password" value={login.password} onChange={(e) => setLogin({ ...login, password: e.target.value })} />
            </label>
            <button
              className="btn"
              style={{ flex: "none" }}
              disabled={!login.host || !login.user}
              onClick={async () => {
                await api.saveLogin(login.host, login.user, login.password);
                setLogin({ host: "", user: "", password: "" });
                setLogins(await api.logins());
                const fresh = await api.settings();
                setS({ ...s, login_hosts: fresh.login_hosts });
              }}
            >
              {t.addLogin}
            </button>
          </div>
        </>
      )}
      {tab === "tools" && (
        <>
          <label className="check">
            <input type="checkbox" checked={s.auto_extract} onChange={(e) => up({ auto_extract: e.target.checked })} /> {t.autoExtract}
          </label>
          <label className="check">
            <input type="checkbox" checked={s.delete_archive_after_extract} disabled={!s.auto_extract} onChange={(e) => up({ delete_archive_after_extract: e.target.checked })} />
            {t.deleteArchive}
          </label>
          <label className="f">
            {t.scanCommand}
            <input
              className="field ltr"
              value={s.scan_command ?? ""}
              placeholder={'"C:\\Program Files\\Windows Defender\\MpCmdRun.exe" -Scan -ScanType 3 -File {file}'}
              onChange={(e) => up({ scan_command: e.target.value || null })}
            />
          </label>
          <label className="f">
            {t.ytdlpPath}
            <input className="field ltr" value={s.ytdlp_path ?? ""} onChange={(e) => up({ ytdlp_path: e.target.value || null })} />
          </label>
        </>
      )}
    </Dialog>
  );
}

// ---------------------------------------------------------------- stats / phone / complete

export function StatsDialog({ onClose }: { onClose: () => void }) {
  const { t } = useT();
  const [rows, setRows] = useState<{ day: string; bytes: number }[]>([]);
  useEffect(() => {
    api.traffic(30).then(setRows);
  }, []);
  const days = useMemo(() => {
    const map = new Map(rows.map((r) => [r.day, r.bytes]));
    return Array.from({ length: 30 }, (_, i) => {
      const d = new Date(Date.now() - (29 - i) * 864e5);
      const key = `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, "0")}-${String(d.getDate()).padStart(2, "0")}`;
      return { key, bytes: map.get(key) ?? 0 };
    });
  }, [rows]);
  const max = Math.max(1, ...days.map((d) => d.bytes));
  const total = days.reduce((s, d) => s + d.bytes, 0);
  return (
    <Dialog title={t.stats} onClose={onClose}>
      <div className="row">
        <div>
          <div className="note">{t.today}</div>
          <div className="kpi">{human(days[29].bytes)}</div>
        </div>
        <div>
          <div className="note">{t.last30}</div>
          <div className="kpi">{human(total)}</div>
        </div>
      </div>
      <div className="chart" style={{ direction: "ltr" }}>
        {days.map((d) => (
          <div key={d.key} title={`${d.key}: ${human(d.bytes)}`} style={{ height: `${(d.bytes / max) * 100}%` }} />
        ))}
      </div>
    </Dialog>
  );
}

export function PhoneDialog({ settings, onClose, onSaved }: { settings: Settings; onClose: () => void; onSaved: () => void }) {
  const { t } = useT();
  const [enabled, setEnabled] = useState(settings.remote_enabled);
  const [remote, setRemote] = useState<{ url: string | null; qr_svg: string | null } | null>(null);
  useEffect(() => {
    api.remote().then(setRemote);
  }, []);
  return (
    <Dialog title={t.phone} onClose={onClose}>
      <label className="check">
        <input
          type="checkbox"
          checked={enabled}
          onChange={async (e) => {
            setEnabled(e.target.checked);
            await api.saveSettings({ ...settings, remote_enabled: e.target.checked });
            onSaved();
          }}
        />
        {t.remoteOn}
      </label>
      {enabled && remote?.qr_svg && (
        <>
          <div style={{ alignSelf: "center", background: "#fff", padding: 10, borderRadius: 14 }} dangerouslySetInnerHTML={{ __html: remote.qr_svg }} />
          <div className="note" style={{ textAlign: "center" }}>{t.remoteHint}</div>
          <div className="note ltr" style={{ textAlign: "center", wordBreak: "break-all" }}>{remote.url}</div>
        </>
      )}
    </Dialog>
  );
}

export function CompleteDialog({ id, name, path, onClose }: { id: number; name: string; path: string; onClose: () => void }) {
  const { t } = useT();
  return (
    <Dialog
      title={t.completeTitle}
      onClose={onClose}
      footer={
        <>
          <button className="btn" onClick={onClose}>
            {t.close}
          </button>
          <button className="btn" onClick={() => api.action(id, "folder").then(onClose)}>
            <FolderOpen /> {t.openFolder}
          </button>
          <button className="btn primary" autoFocus onClick={() => api.action(id, "open").then(onClose)}>
            <Play /> {t.open}
          </button>
        </>
      }
    >
      <div className="probe">
        <CheckCircle2 color="var(--success)" size={28} />
        <div>
          <div style={{ fontWeight: 600 }}>{name}</div>
          <div className="note ltr">{path}</div>
        </div>
      </div>
    </Dialog>
  );
}
