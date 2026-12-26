// Artifact 的畫面 (docs/web/artifacts.md「隔離」)：內容在另一個網域的 iframe 執行，連不到外部，也碰不到這個頁面。
// iframe 傳來的訊息可能是 Artifact 自己寫的：只當成要顯示的資料，格式不對就不用 (lib/artifact 的 checkMessage)。

import { useEffect, useRef, useState } from "react";
import type { ArtifactKind } from "../api/types";
import { artifactOrigin, checkMessage, READY_MS, SANDBOX, toPage, type Bundle, type FrameMessage, type Place } from "../lib/artifact";
import { Btn, InfoTip } from "./ui";

export interface Pin extends Pick<Place, "at" | "x" | "y"> {
  n: string;
}
/** 一開始的那一頁 */
export interface Start {
  /** 同一份裡的哪一頁 */
  page: string;
  hash: string;
}

type Mode = "try" | "static" | "lost";

/** 一次只給一份內容：換內容時以 key 重新掛載。picking：點頁面是在留言；hold：正在寫那一則；seek：捲到這個位置 */
export function ArtifactFrame({ kind, bundle, start, title, picking, hold, pins, seek, onMessage }: { kind: ArtifactKind; bundle: Bundle; start: Start; title: string; picking: boolean; hold: boolean; pins: readonly Pin[]; seek: { at: string } | null; onMessage: (m: FrameMessage) => void }) {
  const ref = useRef<HTMLIFrameElement>(null);
  const [mode, setMode] = useState<Mode>("try");
  const [shown, setShown] = useState(false);
  /** 頁面的留言 script 準備好幾次了 */
  const [ready, setReady] = useState(0);
  const origin = artifactOrigin();
  const hear = useRef(onMessage);
  hear.current = onMessage;
  useEffect(() => {
    if (mode === "lost") return;
    const el = ref.current!;
    // 只認送出內容之前的第一次：之後的可能是 Artifact 自己送的
    let waiting = true;
    const timer = window.setTimeout(() => waiting && setMode("lost"), READY_MS);
    const listen = (e: MessageEvent) => {
      if (e.source !== el.contentWindow) return;
      if (waiting) {
        const d = e.data as { uran?: unknown; ok?: unknown } | null;
        if (d?.uran !== "ready") return;
        waiting = false;
        if (d.ok !== true) return setMode("static");
        // sandbox 的 origin 是 "null"，指定不了對象；CSP 的 frame-src 讓這個 iframe 只能在 Artifact 的網域
        el.contentWindow!.postMessage({ html: toPage(kind, bundle, start.page), path: start.page, files: bundle.files }, "*");
        setShown(true);
        return;
      }
      const m = checkMessage(e.data);
      if (m?.type === "notes") setReady((n) => n + 1);
      else if (m !== null) hear.current(m);
    };
    window.addEventListener("message", listen);
    // 監聽之後才載入
    el.src = `${origin}${mode === "try" ? "/" : "/static"}${start.hash === "" ? "" : `#${start.hash}`}`;
    return () => {
      window.clearTimeout(timer);
      window.removeEventListener("message", listen);
      setShown(false);
      setReady(0);
    };
  }, [mode]);
  const marks = JSON.stringify(pins.map(({ n, at, x, y }) => ({ n, at, x, y })));
  useEffect(() => {
    if (ready > 0) ref.current?.contentWindow?.postMessage({ type: "notes", on: picking, hold, pins: JSON.parse(marks) as unknown }, "*");
  }, [ready, picking, hold, marks]);
  useEffect(() => {
    if (ready > 0 && seek !== null) ref.current?.contentWindow?.postMessage({ type: "show", at: seek.at }, "*");
  }, [ready > 0, seek]);
  if (mode === "lost") {
    return (
      <div className="ar-lost">
        <p>
          連不上 Artifact 的網域
          <InfoTip
            id="ar-lost"
            label="怎麼處理"
            text={"憑證還沒信任：在主機執行 uran web trust，照著做一次。\n找不到網域：在 /etc/hosts 加上 127.0.0.1 uran-artifact.localhost。\n打開測試頁可以看到瀏覽器的錯誤訊息；頁面空白就是連得上。"}
          />
        </p>
        <a className="btn sm" href={`${origin}/static`} target="_blank" rel="noopener noreferrer">
          打開測試頁
        </a>
        <Btn className="sm" onClick={() => setMode("try")}>
          重試
        </Btn>
      </div>
    );
  }
  return (
    <>
      {mode === "static" && (
        <p className="ar-note">
          只顯示靜態內容
          <InfoTip id="ar-static" text="這個瀏覽器擋不住 Artifact 連到外部，所以不執行它的 script，按鈕不能用，圖表顯示原始碼。Chrome 152 以上可以完整顯示。" />
        </p>
      )}
      <iframe ref={ref} className="ar-frame" title={title} sandbox={SANDBOX} allow="clipboard-write" referrerPolicy="no-referrer" aria-busy={!shown} />
    </>
  );
}
