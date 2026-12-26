// 看 Artifact 與專案網站的 Modal (docs/web/artifacts.md)：左邊頁面，右邊是同一段對話 (pages/Chats 的 ChatPane)。
// 在頁面上留言與選方案，和輸入框的文字一次送出。

import { useCallback, useEffect, useLayoutEffect, useRef, useState, type FormEvent, type ReactNode } from "react";
import { ApiError } from "../api/client";
import type { ArtifactList, ChatView } from "../api/types";
import { parseBundle, readArtifact, zip, type Bundle, type FrameMessage, type Place } from "../lib/artifact";
import { addNote, artifactDraft, draftText, isEmpty, MAX_NOTES, sendLabel, setArtifactDraft, useArtifactDraft, type Note } from "../lib/artifactDraft";
import { canType } from "../lib/chat";
import { errorText } from "../lib/coreText";
import { useFeatures } from "../lib/features";
import { query } from "../lib/format";
import { hostKey, HostScope, useHostApi } from "../lib/hosts";
import { ArtifactOpener, type ArtifactTarget } from "../lib/openArtifact";
import { artifactChatWidth } from "../lib/prefs";
import { clean } from "../lib/text";
import { useApi } from "../lib/useApi";
import { useNarrow } from "../lib/viewport";
import { ChatPane, type Compose } from "../pages/Chats";
import { ArtifactFrame, type Start } from "./ArtifactFrame";
import { ArtifactNotes } from "./ArtifactNotes";
import { BrowserPane } from "./BrowserPane";
import { sendsOnEnter } from "./Composer";
import { Icon } from "./Icon";
import { Waiting } from "./Orbit";
import { Select } from "./Select";
import { Splitter } from "./Splitter";
import { Btn, Confirm, Dialog, InlineError } from "./ui";
import { useAnnotate } from "./useAnnotate";

/** 頁面至少留這麼寬 (同 CSS) */
const PAGE_MIN = 360;
const chatRoom = (box: HTMLElement) => Math.max(320, box.clientWidth - PAGE_MIN);

export function ArtifactModals({ children }: { children: ReactNode }) {
  const [target, setTarget] = useState<ArtifactTarget | null>(null);
  const open = useCallback((t: ArtifactTarget) => setTarget(t), []);
  return (
    <ArtifactOpener.Provider value={open}>
      {children}
      <ArtifactModal target={target} onClose={() => setTarget(null)} />
    </ArtifactOpener.Provider>
  );
}

function ArtifactModal({ target, onClose }: { target: ArtifactTarget | null; onClose: () => void }) {
  return (
    <Dialog open={target !== null} title={target !== null && "site" in target ? "專案網站" : "Artifact"} full bare focus=".ar-close" onClose={onClose}>
      {target !== null && (
        <HostScope host={target.host}>
          {"site" in target ? <Site key={`${target.chat} ${target.site}`} chat={target.chat} site={target.site} onClose={onClose} /> : <Shown key={`${target.chat} ${target.id} ${target.version} ${target.hash ?? ""}`} t={target} onClose={onClose} />}
        </HostScope>
      )}
    </Dialog>
  );
}

const save = (body: Uint8Array<ArrayBuffer>, name: string) => {
  // 一般的二進位檔：這個網域不會把它當成網頁打開
  const url = URL.createObjectURL(new Blob([body], { type: "application/octet-stream" }));
  Object.assign(document.createElement("a"), { href: url, download: name }).click();
  window.setTimeout(() => URL.revokeObjectURL(url), 10_000);
};

/** 標題列、左邊的頁面與右邊的對話；窄螢幕一次看一邊 */
function Frame({ title, tools, page, chat, showing, onShowing, onClose }: { title: string; tools?: ReactNode; page: ReactNode; chat: ReactNode; /** 窄螢幕在看哪一邊 */ showing: "page" | "chat"; onShowing: (v: "page" | "chat") => void; onClose: () => void }) {
  const narrow = useNarrow();
  const [folded, setFolded] = useState(false);
  const only = narrow ? showing : folded ? "page" : null;
  return (
    <div className="ar-m">
      <div className="ar-h">
        <h2 title={title}>{title}</h2>
        {tools}
        {!narrow && (
          <button type="button" className="icon-btn" aria-label={folded ? "顯示對話" : "收起對話"} title={folded ? "顯示對話" : "收起對話"} aria-expanded={!folded} onClick={() => setFolded((f) => !f)}>
            <Icon name="sidebar" />
          </button>
        )}
        <button type="button" className="icon-btn ar-close" aria-label="關閉" title="關閉" onClick={onClose}>
          <Icon name="x" />
        </button>
      </div>
      {narrow && (
        <div className="seg ar-seg" role="group" aria-label="要看的">
          {(["page", "chat"] as const).map((v) => (
            <button key={v} type="button" className={showing === v ? "on" : ""} aria-pressed={showing === v} onClick={() => onShowing(v)}>
              {v === "page" ? "頁面" : "對話"}
            </button>
          ))}
        </div>
      )}
      <div className={only === null ? "ar-b" : "ar-b one"}>
        {/* 收起的那一邊留著：頁面的狀態與打到一半的字不會不見 */}
        <div className="ar-page" hidden={only === "chat"}>
          {page}
        </div>
        {only === null && <Splitter store={artifactChatWidth} name="--ar-chat-w" grow={-1} room={chatRoom} label="對話的寬度" controls="ar-chat" />}
        <div id="ar-chat" className="ar-chat" hidden={only === "page"}>
          {chat}
        </div>
      </div>
    </div>
  );
}

function Site({ chat, site, onClose }: { chat: string; site: string; onClose: () => void }) {
  const [view, setView] = useState<ChatView | null>(null);
  const [showing, setShowing] = useState<"page" | "chat">("page");
  const annotate = useAnnotate(chat);
  return (
    <>
      <Frame
        title="專案網站"
        page={<BrowserPane chat={chat} side site={site} onMark={view !== null && canType(view.state) ? annotate.mark : undefined} />}
        chat={<ChatPane key={chat} id={chat} lead={null} side nested onChat={setView} />}
        showing={showing}
        onShowing={setShowing}
        onClose={onClose}
      />
      {annotate.dialog}
    </>
  );
}

/** 一版的內容 */
function useBundle(id: string, version: number | null) {
  const api = useHostApi();
  const [got, setGot] = useState<{ key: string; bundle: Bundle } | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [tries, setTries] = useState(0);
  const key = `${id}/${version}`;
  useEffect(() => {
    if (version === null) return;
    const ctl = new AbortController();
    setError(null);
    readArtifact(api, id, version, ctl.signal)
      .then((body) => {
        const bundle = body === null ? null : parseBundle(body);
        if (bundle === null) setError(body === null ? "這一版已刪除" : "這一版的內容讀不出來");
        else setGot({ key, bundle });
      })
      .catch((e: unknown) => ctl.signal.aborted || setError(e instanceof ApiError ? (errorText(e.message) ?? e.message) : "讀取失敗"));
    return () => ctl.abort();
  }, [api, key, tries]);
  return { bundle: got?.key === key ? got.bundle : null, error, retry: () => setTries((n) => n + 1) };
}

/** 正在寫的那一則 */
type Writing = { place: Place; left: number; top: number; bottom: number };

function Shown({ t, onClose }: { t: Extract<ArtifactTarget, { id: string }>; onClose: () => void }) {
  const list = useApi<ArtifactList>(`/api/chats/artifacts${query({ id: "", artifact: t.id })}`, { poll: true });
  const a = list.data?.artifacts[0] ?? null;
  const latest = a?.versions[0]?.version ?? null;
  const draftKey = hostKey(t.host, t.id);
  const draft = useArtifactDraft(draftKey);
  const commentsOff = useFeatures().off("web.artifact_comments");
  const [version, setVersion] = useState<number | null>(t.version);
  /** 看的是最新版：Agent 交了新的就換過去 */
  const [follow, setFollow] = useState(t.version === null);
  const first = useRef(true);
  const newer = follow && latest !== null && version !== latest;
  useLayoutEffect(() => {
    if (latest === null) return;
    if (first.current && version === latest) setFollow(true);
    // 還沒送出的留言是對著這一版寫的：先問
    if (follow && (version === null || isEmpty(artifactDraft(draftKey))) && version !== latest) go(latest, null);
    first.current = false;
  }, [latest, draft, follow]);
  const { bundle, error, retry } = useBundle(t.id, version);
  const main = bundle?.files[0]?.path ?? "";
  const [start, setStart] = useState<Start | null>(null);
  const at: Start = start ?? { page: main, hash: t.hash ?? "" };
  /** 換到哪一版的哪一頁 (沒有時為主檔)；之前要捲到的位置不再算 */
  const go = (v: number | null, page: Start | null) => {
    setVersion(v);
    setStart(page);
    setSeek(null);
    setWriting(null);
  };
  const [chat, setChat] = useState<ChatView | null>(null);
  const [showing, setShowing] = useState<"page" | "chat">("page");
  const [picking, setPicking] = useState(false);
  const [writing, setWriting] = useState<Writing | null>(null);
  const [seek, setSeek] = useState<{ at: string } | null>(null);
  const [link, setLink] = useState<string | null>(null);
  const can = !commentsOff && chat !== null && canType(chat.state);
  const title = a === null ? "Artifact" : clean(a.title);
  const notes = draft.notes.map((n, i) => ({ ...n, n: String(i + 1) })).filter((n) => n.version === version && n.page === at.page);

  const hear = (m: FrameMessage) => {
    if (m.type === "pick") picking && can && setWriting(m);
    else if (m.type === "link") setLink(m.href);
    else if (m.type === "page") {
      if (!bundle?.files.some((f) => f.path === m.path)) return;
      go(version, { page: m.path, hash: m.hash });
    } else if (m.type === "esc") writing !== null ? setWriting(null) : picking ? setPicking(false) : onClose();
  };
  const show = (n: Note) => {
    setShowing("page");
    if (n.version !== version) setFollow(false);
    // 已經在那一頁時不重新載入，頁面的狀態留著
    if (n.version !== version || n.page !== at.page) go(n.version, { page: n.page, hash: "" });
    setSeek({ at: n.at });
  };
  const wrap = (typed: string): string => (a === null || version === null ? typed : draftText(a, t.chat ?? a.chat, version, main, artifactDraft(draftKey), typed));
  const compose: Compose | undefined =
    a === null || version === null
      ? undefined
      : {
          above: <ArtifactNotes a={a} version={version} draft={draft} onChoice={(choice) => setArtifactDraft(draftKey, { notes: draft.notes, ...(choice === undefined ? {} : { choice }) })} onShow={show} onRemove={(n) => setArtifactDraft(draftKey, { ...draft, notes: draft.notes.filter((x) => x !== n) })} />,
          send: sendLabel(draft),
          wrap,
          artifact: { id: t.id, ...(typeof draft.choice === "string" ? { choice: draft.choice } : {}) },
          onSent: () => {
            setArtifactDraft(draftKey, null);
            setPicking(false);
          },
        };
  if (list.data !== null && a === null) {
    return (
      <div className="ar-m">
        <div className="ar-h">
          <h2>Artifact</h2>
          <button type="button" className="icon-btn ar-close" aria-label="關閉" title="關閉" onClick={onClose}>
            <Icon name="x" />
          </button>
        </div>
        <div className="empty">這一份已刪除：對話刪除，或存放的空間滿了</div>
      </div>
    );
  }
  return (
    <>
      <Frame
        title={title}
        showing={showing}
        onShowing={setShowing}
        onClose={onClose}
        tools={
          a !== null &&
          version !== null && (
            <>
              {a.versions.length > 1 && (
                <Select
                  label="版本"
                  className="ar-ver"
                  value={version}
                  options={a.versions.map((v, i) => ({ value: v.version, label: i === 0 ? `第 ${v.version} 版 (最新)` : `第 ${v.version} 版` }))}
                  onChange={(v) => {
                    setFollow(v === latest);
                    go(v, null);
                  }}
                />
              )}
              {can && bundle !== null && (
                <button
                  type="button"
                  className={picking ? "btn sm on" : "btn sm"}
                  aria-pressed={picking}
                  title={picking ? "停止留言，頁面可以操作" : "點頁面上的位置留言"}
                  onClick={() => {
                    setPicking((p) => !p);
                    setWriting(null);
                    setShowing("page");
                  }}
                >
                  <Icon name="chat" size={14} />
                  留言
                </button>
              )}
              {bundle !== null && (
                <button type="button" className="icon-btn" aria-label="下載" title="下載這一版，其中的秘密已遮蔽。用瀏覽器直接打開時沒有隔離" onClick={() => (bundle.files.length === 1 ? save(bundle.files[0]!.bytes, clean(a.name)) : save(zip(bundle.files), `${clean(a.name)}.zip`))}>
                  <Icon name="download" />
                </button>
              )}
            </>
          )
        }
        page={
          <>
            {newer && !isEmpty(draft) && (
              <div className="ar-new" role="status">
                <span>Agent 交了第 {latest} 版。送出你的留言後會換過去</span>
                <Btn className="sm" onClick={() => go(latest, null)}>
                  先看第 {latest} 版
                </Btn>
              </div>
            )}
            {at.page !== main && (
              <div className="ar-new">
                <button type="button" className="linkbtn" onClick={() => go(version, null)}>
                  回到 {clean(a?.name ?? "")}
                </button>
                <span className="dim">{clean(at.page)}</span>
              </div>
            )}
            {picking && writing === null && (
              <p className="ar-note" role="status">
                點頁面上的位置，或選一段文字
              </p>
            )}
            <InlineError error={error ?? (a === null && list.error ? (errorText(list.error) ?? list.error) : null)} onRetry={() => (list.reload(), retry())} />
            {error === null && !(a === null && list.error) && (a === null || bundle === null ? (
              <Waiting text="讀取中" />
            ) : (
              <div className="ar-v">
                <ArtifactFrame key={`${version} ${at.page} ${at.hash}`} kind={a.kind} bundle={bundle} start={at} title={title} picking={picking && can} hold={writing !== null} pins={notes} seek={seek} onMessage={hear} />
                {writing !== null && version !== null && (
                  <WriteNote
                    key={`${writing.place.at} ${writing.top}`}
                    at={writing}
                    full={draft.notes.length >= MAX_NOTES}
                    onCancel={() => setWriting(null)}
                    onDone={(text) => {
                      addNote(draftKey, { ...writing.place, version, page: at.page, text });
                      setWriting(null);
                    }}
                  />
                )}
              </div>
            ))}
          </>
        }
        chat={a !== null || t.chat !== null ? <ChatPane key={t.chat ?? a!.chat} id={t.chat ?? a!.chat} lead={null} side nested onChat={setChat} compose={compose} /> : null}
      />
      <Confirm
        title="開啟外部網站"
        message={link === null ? null : "這個頁面要開啟外部網站。網址由 Agent 提供，確認主機是你認得的。"}
        facts={link === null ? [] : [["主機", <strong key="h">{new URL(link).host}</strong>], ["網址", <span key="u" className="mono ar-url">{link}</span>]]}
        confirmLabel="開啟"
        onCancel={() => setLink(null)}
        onConfirm={() => {
          if (link !== null) window.open(link, "_blank", "noopener,noreferrer");
          setLink(null);
        }}
      />
    </>
  );
}

/** 寫一則：放在點的位置下面，放不下時放上面 */
function WriteNote({ at, full, onDone, onCancel }: { at: Writing; full: boolean; onDone: (text: string) => void; onCancel: () => void }) {
  const box = useRef<HTMLFormElement>(null);
  const [text, setText] = useState("");
  useLayoutEffect(() => {
    const el = box.current!;
    const room = el.parentElement!;
    const below = at.bottom + 10;
    el.style.left = `${Math.max(8, Math.min(at.left, room.clientWidth - el.offsetWidth - 8))}px`;
    el.style.top = `${Math.max(8, Math.min(below + el.offsetHeight > room.clientHeight ? at.top - el.offsetHeight - 10 : below, room.clientHeight - el.offsetHeight - 8))}px`;
    el.querySelector("textarea")?.focus();
  }, []);
  const line = text.replace(/\s+/g, " ").trim();
  const done = () => line !== "" && !full && onDone(line);
  return (
    <form
      ref={box}
      className="ar-write"
      aria-label="留言"
      onSubmit={(e: FormEvent) => (e.preventDefault(), done())}
      onKeyDown={(e) => {
        if (e.key === "Escape") {
          // 只收起這一則，不關掉 Modal
          e.preventDefault();
          e.stopPropagation();
          onCancel();
        } else if (e.target instanceof HTMLTextAreaElement && sendsOnEnter(e)) {
          e.preventDefault();
          done();
        }
      }}
    >
      <span className="dim">{at.place.label}</span>
      <textarea rows={2} maxLength={1000} aria-label="留言的內容" placeholder="要怎麼改" value={text} onChange={(e) => setText(e.target.value)} />
      <div className="ar-write-f">
        {full && <span className="c-bad">最多 {MAX_NOTES} 則，先送出</span>}
        <span className="sp" />
        <Btn className="sm" onClick={onCancel}>
          取消
        </Btn>
        <Btn className="sm" primary type="submit" disabled={line === "" || full}>
          加入
        </Btn>
      </div>
    </form>
  );
}
