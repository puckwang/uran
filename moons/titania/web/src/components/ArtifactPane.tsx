// Artifact 的面板 (docs/web/artifacts.md)：內容在另一個網域的 iframe 執行，連不到外部，也碰不到這個頁面。
// iframe 傳來的訊息可能是 Artifact 自己寫的：只當成要顯示的資料，格式不對就不用。

import { useEffect, useRef, useState } from "react";
import { ApiError } from "../api/client";
import type { ArtifactList, ElementList } from "../api/types";
import { artifactOptions, artifactOrigin, checkElements, checkPicture, MARK_MS, pickArtifact, readArtifact, READY_MS, SANDBOX, toPage } from "../lib/artifact";
import { useSending } from "../lib/attachments";
import { errorText } from "../lib/coreText";
import { query } from "../lib/format";
import { clean } from "../lib/text";
import { useApi, useReloadOn } from "../lib/useApi";
import { Icon } from "./Icon";
import { Select } from "./Select";
import { SidePane, type PaneProps } from "./SidePane";
import { Btn, InfoTip, InlineError, Spinner } from "./ui";
import type { Shot } from "./useAnnotate";

interface Seen {
  image: string | null;
  elements: ElementList | null;
  size: { width: number; height: number };
}

/** 讀不到頁面的畫面時的底圖：同樣大小的白底 */
function blank(width: number, height: number): string {
  const c = Object.assign(document.createElement("canvas"), { width: Math.max(1, Math.min(4096, width)), height: Math.max(1, Math.min(4096, height)) });
  const g = c.getContext("2d")!;
  g.fillStyle = "#fff";
  g.fillRect(0, 0, c.width, c.height);
  return c.toDataURL("image/png");
}

const save = (body: Uint8Array, name: string) => {
  // 一般的二進位檔：這個網域不會把它當成網頁打開
  const url = URL.createObjectURL(new Blob([body as Uint8Array<ArrayBuffer>], { type: "application/octet-stream" }));
  Object.assign(document.createElement("a"), { href: url, download: name }).click();
  window.setTimeout(() => URL.revokeObjectURL(url), 10_000);
};

/** id 為 null 時是最近更新的一份；version 為 null 時跟著最新版。stamp 改變時重讀清單 (Agent 可能交了新的) */
export function ArtifactPane({ chat, id, version, stamp, onPick, onMark, ...pane }: PaneProps & { chat: string; id: string | null; version: number | null; stamp: string; onPick: (id: string, version: number | null) => void; onMark?: (shot: Shot) => void }) {
  const list = useApi<ArtifactList>(`/api/chats/artifacts${query({ id: chat })}`);
  useReloadOn(stamp, list.reload);
  useReloadOn(`${id}:${version}`, list.reload);
  const all = list.data?.artifacts ?? [];
  const now = pickArtifact(all, id, version);
  const key = now === null ? null : `${now.artifact.id}/${now.version}`;
  const [body, setBody] = useState<{ key: string; bytes: Uint8Array } | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [tries, setTries] = useState(0);
  useEffect(() => {
    if (now === null) return;
    const ctl = new AbortController();
    setError(null);
    readArtifact(now.artifact.id, now.version, ctl.signal)
      .then((bytes) => (bytes === null ? setError("這一版已刪除") : setBody({ key: `${now.artifact.id}/${now.version}`, bytes })))
      .catch((e: unknown) => ctl.signal.aborted || setError(e instanceof ApiError ? (errorText(e.message) ?? e.message) : "讀取失敗"));
    return () => ctl.abort();
  }, [key, tries]);

  const ready = body !== null && body.key === key ? body.bytes : null;
  /** 畫面已顯示時才有：請頁面回報元素與畫面 */
  const [look, setLook] = useState<(() => Promise<Seen>) | null>(null);
  const [marking, setMarking] = useState(false);
  const sending = useSending(chat);
  const title = now === null ? "" : clean(now.artifact.title);
  const mark = async () => {
    if (look === null || now === null) return;
    setMarking(true);
    const { image, elements, size } = await look();
    setMarking(false);
    onMark?.({
      image: image ?? blank(Math.round(size.width), Math.round(size.height)),
      page: `${title}${now.artifact.versions.length === 1 ? "" : ` (第 ${now.version} 版)`}`,
      elements,
      name: "artifact.png",
    });
  };
  return (
    <SidePane
      {...pane}
      label="Artifact"
      icon="doc"
      resize={now !== null}
      head={
        <>
          {all.length > 1 && now !== null ? (
            <Select label="要看的 Artifact" className="ch-browser-tabs" value={now.artifact.id} options={artifactOptions(all)} onChange={(v) => onPick(v, null)} />
          ) : (
            <span className="ch-browser-url" title={now === null ? undefined : clean(now.artifact.name)}>
              {now !== null ? title : list.initial ? "讀取中" : list.error === null ? "這段對話還沒有 Artifact" : ""}
            </span>
          )}
          {now !== null && now.artifact.versions.length > 1 && (
            <Select
              label="版本"
              className="ar-ver"
              value={now.version}
              options={now.artifact.versions.map((v, i) => ({ value: v.version, label: i === 0 ? `第 ${v.version} 版 (最新)` : `第 ${v.version} 版` }))}
              onChange={(v) => onPick(now.artifact.id, v === now.artifact.versions[0]?.version ? null : v)}
            />
          )}
          {ready !== null && look !== null && onMark && (
            <Btn className="sm" title="在這個畫面上圈出位置，給 Agent 看" busy={marking} disabled={sending || marking} onClick={() => void mark()}>
              標註
            </Btn>
          )}
          {ready !== null && now !== null && (
            <button type="button" className="icon-btn sm" aria-label="下載" title="下載原檔。用瀏覽器直接打開時沒有隔離" onClick={() => save(ready, clean(now.artifact.name))}>
              <Icon name="download" size={14} />
            </button>
          )}
        </>
      }
    >
      <InlineError error={error ?? (list.error && (errorText(list.error) ?? list.error))} onRetry={() => (list.reload(), setTries((n) => n + 1))} />
      {now !== null && error === null && (ready === null ? <Spinner size={16} /> : <Frame key={key} page={toPage(now.artifact.kind, new TextDecoder().decode(ready))} title={title} onShown={setLook} />)}
    </SidePane>
  );
}

type Mode = "try" | "static" | "lost";

/** 請頁面回報元素與畫面；不回答時底圖是空白 */
const look = (el: HTMLIFrameElement): Promise<Seen> =>
  new Promise((done) => {
    const size = { width: el.clientWidth, height: el.clientHeight };
    const end = (image: string | null, elements: ElementList | null) => {
      window.clearTimeout(timer);
      window.removeEventListener("message", hear);
      done({ image, elements, size });
    };
    const hear = (e: MessageEvent) => {
      const d = e.data as { uran?: unknown; list?: unknown; image?: unknown } | null;
      if (e.source === el.contentWindow && d?.uran === "marked") end(checkPicture(d.image), checkElements(d.list));
    };
    const timer = window.setTimeout(() => end(null, null), MARK_MS);
    window.addEventListener("message", hear);
    el.contentWindow?.postMessage("mark", "*");
  });

/** 一次只給一份內容：換內容時以 key 重新掛載 */
function Frame({ page, title, onShown }: { page: string; title: string; onShown: (look: () => (() => Promise<Seen>) | null) => void }) {
  const ref = useRef<HTMLIFrameElement>(null);
  const [mode, setMode] = useState<Mode>("try");
  const [shown, setShown] = useState(false);
  const origin = artifactOrigin();
  useEffect(() => {
    if (mode === "lost") return;
    const el = ref.current!;
    // 只認送出內容之前的第一次：之後的可能是 Artifact 自己送的
    let waiting = true;
    const timer = window.setTimeout(() => waiting && setMode("lost"), READY_MS);
    const hear = (e: MessageEvent) => {
      if (!waiting || e.source !== el.contentWindow || (e.data as { uran?: unknown } | null)?.uran !== "ready") return;
      waiting = false;
      if ((e.data as { ok?: unknown }).ok !== true) return setMode("static");
      // sandbox 的 origin 是 "null"，指定不了對象；CSP 的 frame-src 讓這個 iframe 只能在 Artifact 的網域
      el.contentWindow!.postMessage({ html: page }, "*");
      setShown(true);
      onShown(() => () => look(el));
    };
    window.addEventListener("message", hear);
    // 監聽之後才載入
    el.src = `${origin}${mode === "try" ? "/" : "/static"}`;
    return () => {
      window.clearTimeout(timer);
      window.removeEventListener("message", hear);
      setShown(false);
      onShown(() => null);
    };
  }, [mode]);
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
