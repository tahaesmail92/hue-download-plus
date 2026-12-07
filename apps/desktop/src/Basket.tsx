import { useEffect, useState } from "react";
import { ArrowDownToLine } from "lucide-react";
import { api, connect } from "./api";

/** Small always-on-top window: drop links on it to download them. */
export function Basket() {
  const [over, setOver] = useState(false);
  const [count, setCount] = useState(0);

  useEffect(() => {
    document.documentElement.style.background = "transparent";
    document.body.style.background = "transparent";
    connect();
  }, []);

  const drop = async (e: React.DragEvent) => {
    e.preventDefault();
    setOver(false);
    const text = e.dataTransfer.getData("text/uri-list") || e.dataTransfer.getData("text/plain");
    const urls = text
      .split(/\s+/)
      .map((s) => s.trim())
      .filter((s) => /^(https?|ftp|magnet):/i.test(s));
    for (const url of urls) {
      await api.add({ url, start: "now" }).catch(() => undefined);
    }
    setCount((c) => c + urls.length);
  };

  const startDrag = async () => {
    if ("__TAURI_INTERNALS__" in window) {
      const { getCurrentWindow } = await import("@tauri-apps/api/window");
      getCurrentWindow().startDragging();
    }
  };

  return (
    <div className="basket" onDragOver={(e) => { e.preventDefault(); setOver(true); }} onDragLeave={() => setOver(false)} onDrop={drop}>
      <div className={`orb ${over ? "over" : ""}`} onMouseDown={startDrag} title={count ? String(count) : "HUE"}>
        <ArrowDownToLine />
      </div>
    </div>
  );
}
