import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  AppWindow, ArrowDownToLine, BarChart3, CalendarClock, CheckCircle2, CircleAlert, Clock, Copy, Eraser, Files,
  FileArchive, FileText, Film, FolderOpen, Globe2, Image, Layers, ListChecks, Music, Package, Pause, Play, Plus,
  RefreshCw, Settings as SettingsIcon, Smartphone, Trash2, Inbox,
} from "lucide-react";
import { api, connect, duration, human, inTauri, Item, nameOf, PickRequest, rate, Settings } from "./api";
import { dicts, I18n, Dict } from "./i18n";
import {
  AddDialog, BatchDialog, CompleteDialog, DetailsDialog, GrabberDialog, PhoneDialog, PicksDialog, SchedulerDialog,
  SettingsDialog, StatsDialog,
} from "./Dialogs";

type Filter =
  | { kind: "all" }
  | { kind: "category"; id: string }
  | { kind: "status"; id: "unfinished" | "finished" }
  | { kind: "queue"; id: string };

type DialogState =
  | null
  | { name: "add"; urls?: string; referer?: string }
  | { name: "details"; id: number }
  | { name: "batch" }
  | { name: "grabber" }
  | { name: "picks"; picks: PickRequest[] }
  | { name: "scheduler" }
  | { name: "settings" }
  | { name: "stats" }
  | { name: "phone" }
  | { name: "complete"; id: number; name_: string; path: string };

interface Toast { id: number; title: string; text?: string }

export const categoryIcon = (c: string) =>
  ({ video: Film, music: Music, programs: Package, documents: FileText, compressed: FileArchive, images: Image }[c] ?? Files);

const URL_RE = /^(https?|ftp|magnet):/i;

export function App() {
  const [ready, setReady] = useState(false);
  const [offline, setOffline] = useState(false);
  const [items, setItems] = useState<Item[]>([]);
  const [settings, setSettings] = useState<Settings | null>(null);
  const [filter, setFilter] = useState<Filter>({ kind: "all" });
  const [query, setQuery] = useState("");
  const [selected, setSelected] = useState<Set<number>>(new Set());
  const [dialog, setDialog] = useState<DialogState>(null);
  const [menu, setMenu] = useState<{ x: number; y: number; id: number } | null>(null);
  const [toasts, setToasts] = useState<Toast[]>([]);
  const [dragging, setDragging] = useState(false);
  const [shutdownIn, setShutdownIn] = useState<number | null>(null);
  const lastId = useRef(0);

  const lang = settings?.language ?? "en";
  const t: Dict = dicts[lang];

  useEffect(() => {
    document.documentElement.lang = lang;
    document.documentElement.dir = lang === "ar" ? "rtl" : "ltr";
  }, [lang]);

  useEffect(() => {
    const theme = settings?.theme ?? "system";
    const apply = () => {
      const dark = theme === "dark" || (theme === "system" && matchMedia("(prefers-color-scheme: dark)").matches);
      document.documentElement.dataset.theme = dark ? "dark" : "light";
    };
    apply();
    const mq = matchMedia("(prefers-color-scheme: dark)");
    mq.addEventListener("change", apply);
    return () => mq.removeEventListener("change", apply);
  }, [settings?.theme]);

  const toast = useCallback((title: string, text?: string) => {
    const id = ++lastId.current;
    setToasts((ts) => [...ts, { id, title, text }]);
    setTimeout(() => setToasts((ts) => ts.filter((x) => x.id !== id)), 4500);
  }, []);

  const refresh = useCallback(async () => {
    try {
      setItems(await api.list());
      setOffline(false);
    } catch {
      setOffline(true);
    }
  }, []);

  const reloadSettings = useCallback(async () => setSettings(await api.settings()), []);

  // Connect, then poll the list.
  useEffect(() => {
    let timer: number | undefined;
    connect().then(async () => {
      await reloadSettings().catch(() => setOffline(true));
      setReady(true);
      refresh();
      timer = window.setInterval(refresh, 700);
    });
    return () => clearInterval(timer);
  }, [refresh, reloadSettings]);

  const checkPicks = useCallback(async () => {
    const picks = await api.picks().catch(() => []);
    if (picks.length) setDialog({ name: "picks", picks });
  }, []);

  // Events from the desktop shell (manager events, clipboard, tray).
  useEffect(() => {
    if (!inTauri) {
      const id = window.setInterval(checkPicks, 2500);
      return () => clearInterval(id);
    }
    const offs: (() => void)[] = [];
    import("@tauri-apps/api/event").then(({ listen }) => {
      listen<any>("hue-event", (e) => {
        const ev = e.payload;
        if (ev.type === "completed") {
          if (settings?.sounds !== false) chime();
          // Its progress window already shows "Download complete".
          import("@tauri-apps/api/webviewWindow").then(async ({ WebviewWindow }) => {
            if (await WebviewWindow.getByLabel(`progress-${ev.id}`)) return;
            if (settings?.show_complete_dialog !== false) {
              setDialog((d) => d ?? { name: "complete", id: ev.id, name_: ev.name, path: ev.path });
            } else toast(t.completeTitle, ev.name);
          });
        } else if (ev.type === "failed") {
          toast(t.failedTitle, `${ev.name} — ${ev.error}`);
        } else if (ev.type === "picks") {
          checkPicks();
        } else if (ev.type === "shutdown_scheduled") {
          setShutdownIn(ev.seconds);
        } else if (ev.type === "shutdown_cancelled") {
          setShutdownIn(null);
        }
      }).then((off) => offs.push(off));
      listen<string>("clipboard-url", (e) => setDialog((d) => d ?? { name: "add", urls: e.payload })).then((off) =>
        offs.push(off),
      );
      listen<string>("menu", (e) => {
        if (e.payload === "add") setDialog({ name: "add" });
        if (e.payload === "settings") setDialog({ name: "settings" });
      }).then((off) => offs.push(off));
    });
    checkPicks();
    return () => offs.forEach((o) => o());
  }, [settings?.show_complete_dialog, settings?.sounds, t, toast, checkPicks]);

  useEffect(() => {
    if (shutdownIn == null) return;
    const id = window.setInterval(() => setShutdownIn((s) => (s && s > 0 ? s - 1 : s)), 1000);
    return () => clearInterval(id);
  }, [shutdownIn != null]);

  // Paste a link anywhere (outside inputs) to add it.
  useEffect(() => {
    const onPaste = (e: ClipboardEvent) => {
      const target = e.target as HTMLElement;
      if (target.closest("input, textarea")) return;
      const text = e.clipboardData?.getData("text") ?? "";
      if (text.split(/\s+/).some((s) => URL_RE.test(s))) setDialog({ name: "add", urls: text.trim() });
    };
    const onKey = (e: KeyboardEvent) => {
      if ((e.target as HTMLElement).closest("input, textarea, select")) return;
      if (e.key === "Delete" && selected.size) removeSelected(false);
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "n") {
        e.preventDefault();
        setDialog({ name: "add" });
      }
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "a") {
        e.preventDefault();
        setSelected(new Set(visible.map((i) => i.id)));
      }
      if (e.key === "Escape") setMenu(null);
    };
    window.addEventListener("paste", onPaste);
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("paste", onPaste);
      window.removeEventListener("keydown", onKey);
    };
  });

  const visible = useMemo(() => {
    const q = query.trim().toLowerCase();
    return items.filter((i) => {
      if (q && !nameOf(i).toLowerCase().includes(q) && !i.url.toLowerCase().includes(q)) return false;
      switch (filter.kind) {
        case "category":
          return i.category === filter.id;
        case "status":
          return filter.id === "finished" ? i.status === "done" : i.status !== "done";
        case "queue":
          return i.queue === filter.id && i.status !== "done";
        default:
          return true;
      }
    });
  }, [items, filter, query]);

  const sel = items.filter((i) => selected.has(i.id));
  const totalSpeed = items.reduce((s, i) => s + (i.status === "active" ? i.speed : 0), 0);
  const activeCount = items.filter((i) => i.status === "active").length;

  const forSelected = async (fn: (i: Item) => Promise<unknown>) => {
    await Promise.all(sel.map(fn)).catch((e) => toast(String(e)));
    refresh();
  };
  const removeSelected = (files: boolean) => forSelected((i) => api.remove(i.id, files)).then(() => setSelected(new Set()));

  const clickRow = (e: React.MouseEvent, id: number) => {
    setSelected((prev) => {
      if (e.ctrlKey || e.metaKey) {
        const n = new Set(prev);
        n.has(id) ? n.delete(id) : n.add(id);
        return n;
      }
      if (e.shiftKey && prev.size) {
        const ids = visible.map((i) => i.id);
        const last = [...prev].pop()!;
        const [a, b] = [ids.indexOf(last), ids.indexOf(id)].sort((x, y) => x - y);
        return new Set(ids.slice(a, b + 1));
      }
      return new Set([id]);
    });
  };

  const onDrop = (e: React.DragEvent) => {
    e.preventDefault();
    setDragging(false);
    const text = e.dataTransfer.getData("text/uri-list") || e.dataTransfer.getData("text/plain");
    if (text) setDialog({ name: "add", urls: text.trim() });
  };

  const catName = (id: string) => {
    const c = settings?.categories.find((c) => c.id === id);
    return c ? (lang === "ar" ? c.name_ar : c.name_en) : t.other;
  };

  const count = (f: (i: Item) => boolean) => items.filter(f).length;
  const navItem = (f: Filter, label: string, Icon: any, n: number) => {
    const active = JSON.stringify(f) === JSON.stringify(filter);
    return (
      <button key={label} className={`nav-item ${active ? "active" : ""}`} onClick={() => setFilter(f)}>
        <Icon />
        <span>{label}</span>
        <span className="count">{n || ""}</span>
      </button>
    );
  };

  if (!ready) return null;

  return (
    <I18n.Provider value={{ t, lang }}>
      <div
        className="layout"
        onDragOver={(e) => {
          e.preventDefault();
          setDragging(true);
        }}
        onDragLeave={(e) => e.currentTarget === e.target && setDragging(false)}
        onDrop={onDrop}
        onClick={() => setMenu(null)}
      >
        <aside className="sidebar">
          <div className="brand">
            <div className="mark">H</div>
            <div className="brand-name" dir="ltr">
              <b>HUE</b> Download+
            </div>
          </div>
          <nav className="nav">
            {navItem({ kind: "all" }, t.all, Inbox, items.length)}
            {navItem({ kind: "status", id: "unfinished" }, t.unfinished, Clock, count((i) => i.status !== "done"))}
            {navItem({ kind: "status", id: "finished" }, t.finished, CheckCircle2, count((i) => i.status === "done"))}
            <div className="nav-label">{t.categories}</div>
            {settings?.categories.map((c) =>
              navItem({ kind: "category", id: c.id }, catName(c.id), categoryIcon(c.id), count((i) => i.category === c.id)),
            )}
            {navItem({ kind: "category", id: "other" }, t.other, Files, count((i) => i.category === "other"))}
            <div className="nav-label">{t.queues}</div>
            {navItem({ kind: "queue", id: "main" }, t.mainQueue, ListChecks, count((i) => i.queue === "main" && i.status !== "done"))}
            {navItem(
              { kind: "queue", id: "scheduled" },
              t.scheduledQueue,
              CalendarClock,
              count((i) => i.queue === "scheduled" && i.status !== "done"),
            )}
          </nav>
          <div className="speed-card">
            <div className="big">{rate(totalSpeed)}</div>
            <div className="sub">
              {activeCount} {t.activeNow}
              {settings && settings.speed_limit > 0 ? ` · ≤ ${rate(settings.speed_limit)}` : ""}
            </div>
          </div>
        </aside>

        <main className="main">
          <div className="toolbar">
            <button className="btn primary" onClick={() => setDialog({ name: "add" })}>
              <Plus /> {t.add}
            </button>
            <button className="btn" disabled={!sel.length} onClick={() => forSelected((i) => api.action(i.id, "resume"))}>
              <Play /> {t.resume}
            </button>
            <button className="btn" disabled={!sel.length} onClick={() => forSelected((i) => api.action(i.id, "pause"))}>
              <Pause /> {t.pause}
            </button>
            <button className="btn danger" disabled={!sel.length} onClick={() => removeSelected(false)}>
              <Trash2 /> {t.delete}
            </button>
            <span className="spacer" />
            <button className="btn ghost icon" title={t.resumeAll} onClick={() => api.global("resume_all").then(refresh)}>
              <Play />
            </button>
            <button className="btn ghost icon" title={t.pauseAll} onClick={() => api.global("pause_all").then(refresh)}>
              <Pause />
            </button>
            <button className="btn ghost icon" title={t.scheduler} onClick={() => setDialog({ name: "scheduler" })}>
              <CalendarClock />
            </button>
            <button className="btn ghost icon" title={t.batch} onClick={() => setDialog({ name: "batch" })}>
              <Layers />
            </button>
            <button className="btn ghost icon" title={t.grabber} onClick={() => setDialog({ name: "grabber" })}>
              <Globe2 />
            </button>
            <button className="btn ghost icon" title={t.stats} onClick={() => setDialog({ name: "stats" })}>
              <BarChart3 />
            </button>
            <button className="btn ghost icon" title={t.phone} onClick={() => setDialog({ name: "phone" })}>
              <Smartphone />
            </button>
            {inTauri && (
              <button className="btn ghost icon" title={t.basket} onClick={() => import("@tauri-apps/api/core").then((c) => c.invoke("toggle_basket"))}>
                <AppWindow />
              </button>
            )}
            <button className="btn ghost icon" title={t.clearFinished} onClick={() => api.global("clear_finished").then(refresh)}>
              <Eraser />
            </button>
            <button className="btn ghost icon" title={t.settings} onClick={() => setDialog({ name: "settings" })}>
              <SettingsIcon />
            </button>
            <input className="search" placeholder={t.search} value={query} onChange={(e) => setQuery(e.target.value)} />
          </div>

          <div className="table-wrap">
            {visible.length === 0 ? (
              <div className="empty">
                <div>
                  <div className="ring">
                    <ArrowDownToLine size={34} />
                  </div>
                  <h2>{offline ? t.connectionLost : t.empty}</h2>
                  <div>{t.emptyHint}</div>
                </div>
              </div>
            ) : (
              <table>
                <colgroup>
                  <col style={{ width: "36%" }} />
                  <col style={{ width: "10%" }} />
                  <col style={{ width: "17%" }} />
                  <col style={{ width: "11%" }} />
                  <col style={{ width: "9%" }} />
                  <col style={{ width: "17%" }} />
                </colgroup>
                <thead>
                  <tr>
                    <th>{t.name}</th>
                    <th className="num">{t.size}</th>
                    <th>{t.progress}</th>
                    <th className="num">{t.speed}</th>
                    <th className="num">{t.timeLeft}</th>
                    <th>{t.status}</th>
                  </tr>
                </thead>
                <tbody>
                  {visible.map((i, n) => {
                    const Icon = categoryIcon(i.category);
                    const pct = i.status === "done" ? 100 : i.total ? Math.min(100, (i.downloaded * 100) / i.total) : 0;
                    return (
                      <tr
                        key={i.id}
                        className={selected.has(i.id) ? "sel" : ""}
                        style={{ animationDelay: `${Math.min(n, 12) * 40}ms` }}
                        onClick={(e) => clickRow(e, i.id)}
                        onDoubleClick={() =>
                          i.status === "done" ? api.action(i.id, "open") : setDialog({ name: "details", id: i.id })
                        }
                        onContextMenu={(e) => {
                          e.preventDefault();
                          if (!selected.has(i.id)) setSelected(new Set([i.id]));
                          setMenu({ x: e.clientX, y: e.clientY, id: i.id });
                        }}
                      >
                        <td>
                          <div className="name-cell" title={i.url}>
                            <div className="file-ico">
                              <Icon />
                            </div>
                            <span>{nameOf(i)}</span>
                          </div>
                        </td>
                        <td className="num">{human(i.total ?? (i.status === "done" ? i.downloaded : null))}</td>
                        <td>
                          <div className={`bar ${i.status === "done" ? "done" : i.status === "error" ? "error" : ""}`}>
                            <i style={{ width: `${pct}%` }} />
                          </div>
                          <div className="pct">
                            {pct.toFixed(pct < 10 && pct > 0 ? 1 : 0)}% · {human(i.downloaded)}
                          </div>
                        </td>
                        <td className="num">{i.status === "active" ? rate(i.speed) : "—"}</td>
                        <td className="num">{i.status === "active" ? duration(i.eta) : "—"}</td>
                        <td title={i.error ?? ""}>
                          <span className={`pill ${i.status}`}>
                            {t[`st_${i.status}` as keyof Dict]}
                            {i.status === "active" && i.connections > 0 ? ` · ${i.connections}` : ""}
                          </span>
                          {i.queue === "scheduled" && i.status !== "done" && (
                            <CalendarClock size={13} style={{ marginInlineStart: 6, verticalAlign: -2, opacity: 0.6 }} />
                          )}
                        </td>
                      </tr>
                    );
                  })}
                </tbody>
              </table>
            )}
          </div>

          <div className="statusbar">
            <span>
              {items.length} · {t.unfinished}: {count((i) => i.status !== "done")}
            </span>
            <span>
              {t.speed}: {rate(totalSpeed)}
            </span>
            {offline && (
              <span style={{ color: "var(--danger)" }}>
                <CircleAlert size={12} /> {t.connectionLost}
              </span>
            )}
            {shutdownIn != null && (
              <span style={{ color: "var(--danger)", marginInlineStart: "auto" }}>
                {t.shutdownSoon} ({shutdownIn}s) —{" "}
                <a href="#" onClick={() => api.global("cancel_shutdown").then(() => setShutdownIn(null))}>
                  {t.cancelShutdown}
                </a>
              </span>
            )}
          </div>
        </main>

        {menu && (() => {
          const it = items.find((i) => i.id === menu.id);
          if (!it) return null;
          const go = (fn: () => Promise<unknown>) => () => {
            setMenu(null);
            fn().then(refresh).catch((e) => toast(String(e)));
          };
          const x = Math.min(menu.x, window.innerWidth - 230);
          const y = Math.min(menu.y, window.innerHeight - 330);
          return (
            <div className="menu" style={{ left: x, top: y }} onClick={(e) => e.stopPropagation()}>
              {it.status === "done" && (
                <button onClick={go(() => api.action(it.id, "open"))}>
                  <Play /> {t.open}
                </button>
              )}
              <button onClick={go(() => api.action(it.id, "folder"))}>
                <FolderOpen /> {t.openFolder}
              </button>
              <hr />
              {it.status !== "done" && (
                <>
                  <button onClick={go(() => forSelected((i) => api.action(i.id, "resume")))}>
                    <Play /> {t.resume}
                  </button>
                  <button onClick={go(() => forSelected((i) => api.action(i.id, "pause")))}>
                    <Pause /> {t.pause}
                  </button>
                  <button onClick={go(() => api.action(it.id, "refresh"))}>
                    <RefreshCw /> {t.refreshLink}
                  </button>
                  <button
                    onClick={go(() =>
                      forSelected((i) => api.action(i.id, "queue", { queue: it.queue === "scheduled" ? "main" : "scheduled" })),
                    )}
                  >
                    <CalendarClock /> {it.queue === "scheduled" ? t.moveToMain : t.moveToSchedule}
                  </button>
                </>
              )}
              <button onClick={go(async () => navigator.clipboard.writeText(it.url))}>
                <Copy /> {t.copyUrl}
              </button>
              <button
                onClick={() => {
                  setMenu(null);
                  setDialog({ name: "details", id: it.id });
                }}
              >
                <FileText /> {t.details}
              </button>
              <hr />
              <button onClick={go(() => removeSelected(false))}>
                <Trash2 /> {t.delete}
              </button>
              <button onClick={go(() => removeSelected(true))} style={{ color: "var(--danger)" }}>
                <Trash2 /> {t.deleteWithFile}
              </button>
            </div>
          );
        })()}

        {dragging && <div className="drop-hint">{t.dropHere}</div>}

        <div className="toast-stack">
          {toasts.map((x) => (
            <div key={x.id} className="toast">
              <b>{x.title}</b>
              {x.text}
            </div>
          ))}
        </div>

        {dialog?.name === "add" && settings && (
          <AddDialog
            settings={settings}
            initial={dialog.urls ?? ""}
            onClose={() => setDialog(null)}
            onAdded={(n) => {
              setDialog(null);
              refresh();
              if (n > 1) toast(`+${n}`);
            }}
          />
        )}
        {dialog?.name === "details" && (
          <DetailsDialog item={items.find((i) => i.id === dialog.id)} onClose={() => setDialog(null)} />
        )}
        {dialog?.name === "batch" && <BatchDialog onClose={() => setDialog(null)} onDone={refresh} />}
        {dialog?.name === "grabber" && settings && (
          <GrabberDialog settings={settings} onClose={() => setDialog(null)} onDone={refresh} />
        )}
        {dialog?.name === "picks" && (
          <PicksDialog picks={dialog.picks} onClose={() => setDialog(null)} onDone={refresh} />
        )}
        {dialog?.name === "scheduler" && settings && (
          <SchedulerDialog settings={settings} onClose={() => setDialog(null)} onSaved={reloadSettings} />
        )}
        {dialog?.name === "settings" && settings && (
          <SettingsDialog
            settings={settings}
            onClose={() => setDialog(null)}
            onSaved={() => {
              reloadSettings();
              toast(t.saved);
            }}
          />
        )}
        {dialog?.name === "stats" && <StatsDialog onClose={() => setDialog(null)} />}
        {dialog?.name === "phone" && settings && (
          <PhoneDialog settings={settings} onClose={() => setDialog(null)} onSaved={reloadSettings} />
        )}
        {dialog?.name === "complete" && (
          <CompleteDialog id={dialog.id} name={dialog.name_} path={dialog.path} onClose={() => setDialog(null)} />
        )}
      </div>
    </I18n.Provider>
  );
}

/** Two soft notes in the brand's warm register. */
function chime() {
  try {
    const ctx = new AudioContext();
    [660, 880].forEach((f, i) => {
      const o = ctx.createOscillator();
      const g = ctx.createGain();
      o.frequency.value = f;
      o.type = "sine";
      g.gain.setValueAtTime(0.0001, ctx.currentTime + i * 0.12);
      g.gain.exponentialRampToValueAtTime(0.12, ctx.currentTime + i * 0.12 + 0.02);
      g.gain.exponentialRampToValueAtTime(0.0001, ctx.currentTime + i * 0.12 + 0.35);
      o.connect(g).connect(ctx.destination);
      o.start(ctx.currentTime + i * 0.12);
      o.stop(ctx.currentTime + i * 0.12 + 0.4);
    });
  } catch {
    /* audio not available */
  }
}
