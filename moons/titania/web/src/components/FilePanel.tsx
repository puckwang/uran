// 檔案檢視 (docs/web/chats.md「檔案」)：對話右側的面板，窄螢幕與放大時蓋滿對話區。文字上色、Markdown 預覽；其他檔案以電腦上的 App 開

import { Fragment, useCallback, useEffect, useMemo, useRef, useState, type CSSProperties, type ReactNode, type RefObject } from "react";
import { ApiError } from "../api/client";
import type { FileView } from "../api/types";
import { imageSize } from "../lib/chatImages";
import { fileName, isMarkdown, shortName } from "../lib/filePath";
import { noteFile } from "../lib/filesThere";
import { query } from "../lib/format";
import { languageOf } from "../lib/highlight";
import { HostScope, useHostApi } from "../lib/hosts";
import { colored, Markdown } from "../lib/markdown";
import { APP_NAMES, openFile, type Opened } from "../lib/openFile";
import { href } from "../lib/router";
import { clean } from "../lib/text";
import { isTouch } from "./Composer";
import { FileViewer, type FileTarget } from "./FilePath";
import { Icon } from "./Icon";
import { Menu } from "./Menu";
import { Waiting } from "./Orbit";
import { CopyButton, Dialog, LoadFailed } from "./ui";

/** 大廳的檢視面板：`panel` 放在 `wrap` (`.ch-wrap`) 裡；`beside` 為放在右邊，否則蓋滿 */
export function useFilePanel(wrap: RefObject<HTMLElement | null>, narrow: boolean) {
  const [target, setTarget] = useState<FileTarget | null>(null);
  const [full, setFull] = useState(false);
  const from = useRef<HTMLElement | null>(null);
  const open = useCallback((t: FileTarget) => {
    from.current = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    setTarget(t);
  }, []);
  const close = useCallback(() => {
    setTarget(null);
    setFull(false);
  }, []);
  // 關閉後焦點回到點的路徑
  const was = useRef(false);
  useEffect(() => {
    const had = was.current;
    was.current = target !== null;
    if (had && target === null && (document.activeElement === null || document.activeElement === document.body)) from.current?.focus({ preventScroll: true });
  }, [target]);
  const cover = target !== null && (narrow || full);
  // 蓋住的內容不能用鍵盤走到
  useEffect(() => {
    if (!cover || !wrap.current) return;
    const under = [...wrap.current.children].filter((el): el is HTMLElement => el instanceof HTMLElement && !el.classList.contains("fv"));
    under.forEach((el) => (el.inert = true));
    return () => under.forEach((el) => (el.inert = false));
  }, [cover]);
  const viewer = useMemo(() => ({ target, open }), [target, open]);
  const panel =
    target === null ? null : (
      <HostScope host={target.host}>
        <FilePanel key={`${target.host ?? ""} ${target.chat} ${target.file.path} ${target.file.from ?? ""}`} target={target} cover={cover} onFull={narrow ? undefined : () => setFull((f) => !f)} onClose={close} />
      </HostScope>
    );
  return { viewer, panel, close, on: target !== null, beside: target !== null && !narrow };
}

const same = (a: FileTarget, b: FileTarget): boolean => a.host === b.host && a.chat === b.chat && a.file.path === b.file.path;

/** 對話頁側欄的「檔案」分頁：可以開好幾個，在上面切換 */
export function useFileTabs(onOpen: () => void) {
  const [state, setState] = useState<{ list: readonly FileTarget[]; at: number }>({ list: [], at: 0 });
  const [full, setFull] = useState(false);
  const from = useRef<HTMLElement | null>(null);
  /** 剛點開的：焦點移到檔案的標題；換分頁回來的不移 */
  const fresh = useRef(false);
  const opened = useRef(onOpen);
  opened.current = onOpen;
  const open = useCallback((t: FileTarget) => {
    if (document.activeElement instanceof HTMLElement && document.activeElement.closest("#ch-side .fv") === null) from.current = document.activeElement;
    fresh.current = true;
    setState(({ list }) => {
      const i = list.findIndex((x) => same(x, t));
      return i < 0 ? { list: [...list, t], at: list.length } : { list: list.map((x, n) => (n === i ? t : x)), at: i };
    });
    opened.current();
  }, []);
  const close = (i: number) => {
    const list = state.list.filter((_, n) => n !== i);
    if (list.length === 0) setFull(false);
    fresh.current = true;
    setState({ list, at: Math.min(i < state.at ? state.at - 1 : state.at, Math.max(0, list.length - 1)) });
  };
  const target = state.list[state.at] ?? null;
  // 都關閉後焦點回到點的路徑
  const was = useRef(false);
  useEffect(() => {
    const had = was.current;
    was.current = target !== null;
    if (had && target === null && (document.activeElement === null || document.activeElement === document.body)) from.current?.focus({ preventScroll: true });
  }, [target]);
  const viewer = useMemo(() => ({ target, open }), [target, open]);
  const panel = (narrow: boolean) =>
    target === null ? null : (
      <>
        {state.list.length > 1 && (
          <ul className="cs-files" aria-label="開著的檔案">
            {state.list.map((t, i) => (
              <li key={`${t.host ?? ""} ${t.chat} ${t.file.path}`} className={i === state.at ? "cs-file on" : "cs-file"}>
                <button type="button" aria-current={i === state.at} title={clean(t.file.path)} onClick={() => setState((s) => ({ ...s, at: i }))}>
                  {shortName({ ...t.file, from: null, to: null }, state.list.map((x) => x.file))}
                </button>
                <button type="button" className="cs-file-x" aria-label={`關閉 ${clean(fileName(t.file.path))}`} title="關閉" onClick={() => close(i)}>
                  <Icon name="x" size={12} />
                </button>
              </li>
            ))}
          </ul>
        )}
        <HostScope host={target.host}>
          <FilePanel
            key={`${target.host ?? ""} ${target.chat} ${target.file.path} ${target.file.from ?? ""}`}
            target={target}
            at="tab"
            cover={full}
            fresh={fresh}
            onFull={narrow ? undefined : () => setFull((f) => !f)}
            onClose={() => close(state.at)}
            closable={state.list.length === 1}
          />
        </HostScope>
      </>
    );
  return { viewer, panel, full, count: state.list.length };
}

/** 對話頁以外 (待辦、追認的側欄) 點的檔案：以對話框檢視 */
export function FileDialogs({ children }: { children: ReactNode }) {
  const [target, setTarget] = useState<FileTarget | null>(null);
  const viewer = useMemo(() => ({ target, open: setTarget }), [target]);
  return (
    <FileViewer.Provider value={viewer}>
      {children}
      <Dialog open={target !== null} title="檔案" wide focus=".fv-p" onClose={() => setTarget(null)}>
        {target && (
          <HostScope host={target.host}>
            <FilePanel key={`${target.chat} ${target.file.path}`} target={target} cover={false} at="dialog" onClose={() => setTarget(null)} />
          </HostScope>
        )}
      </Dialog>
    </FileViewer.Provider>
  );
}

const WHY: Partial<Record<FileView["state"], string>> = {
  missing: "找不到這個檔案，可能已移動或刪除",
  folder: "這是資料夾",
  refused: "這個檔案可能含有機密，或不在可以檢視的位置",
  stopped: "Agent 的容器沒有在執行，啟動後才能看",
  other: "這種檔案不能在這裡看",
};

/** at：自己是右邊的面板、在對話框裡，或在側欄的分頁裡 (`closable`：只有一個檔案時自己有關閉鈕)；fresh：分頁裡剛點開的才移焦點 */
function FilePanel({ target, cover, at = "side", fresh, closable = true, onFull, onClose }: { target: FileTarget; cover: boolean; at?: "side" | "dialog" | "tab"; fresh?: RefObject<boolean>; closable?: boolean; onFull?: () => void; onClose: () => void }) {
  const dialog = at === "dialog";
  const { chat, file, host } = target;
  const api = useHostApi();
  const [path, setPath] = useState(file.path);
  const [view, setView] = useState<FileView | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [tries, setTries] = useState(0);
  const [raw, setRaw] = useState(file.from !== null);
  const [said, setSaid] = useState<Opened | null>(null);
  const head = useRef<HTMLHeadingElement>(null);
  useEffect(() => {
    if (fresh === undefined || fresh.current) head.current?.focus({ preventScroll: true });
    if (fresh) fresh.current = false;
  }, []);
  useEffect(() => {
    let live = true;
    setView(null);
    setError(null);
    setSaid(null);
    api<FileView>(`/api/chats/file${query({ id: chat, path })}`).then(
      (v) => {
        if (live) setView(v);
        if (v.state === "missing" || v.state === "text" || v.state === "other") noteFile(host, chat, path, v.state !== "missing");
      },
      (e: unknown) => live && setError(e instanceof ApiError ? e.message : "檔案讀取失敗"),
    );
    return () => {
      live = false;
    };
  }, [api, chat, path, tries]);
  useEffect(() => {
    if (said === null || !said.ok) return;
    const id = window.setTimeout(() => setSaid(null), 4000);
    return () => window.clearTimeout(id);
  }, [said]);

  const real = view?.path || path;
  const onHost = view?.host_path ?? null;
  const copyPath = onHost ?? real;
  const crumbs = clean(real).replace(/^\/workspace\//, "").split("/").filter(Boolean);
  const text = view?.state === "text" ? view.text : null;
  const md = text !== null && isMarkdown(real);
  // 不在 workspace 的 (例如 /tmp)：只在容器裡，重建就沒有了
  const inContainer = real.startsWith("/") && !real.startsWith("/workspace/");
  // 不在這台 workspace 的：開的是副本
  const copy = host !== null || inContainer;
  const openable = view !== null && !isTouch() && (view.state === "text" || view.state === "other" || (view.state === "folder" && !copy) || (view.state === "stopped" && !copy));
  const run = async (reveal: boolean) => {
    const r = await openFile(api, chat, view?.path || path, reveal);
    if (r !== "many") setSaid(r);
  };
  const copyText = async (t: string) => {
    try {
      await navigator.clipboard.writeText(t);
      setSaid({ ok: true, text: "已複製路徑" });
    } catch {
      setSaid({ ok: false, text: "無法複製" });
    }
  };
  const app = view === null ? "" : view.state === "folder" || view.app === "folder" ? "" : view.state === "text" ? (APP_NAMES[view.app] ?? "") : "電腦上的 App";
  const openLabel = app === "" ? (view?.app === "folder" ? "打開所在的資料夾" : "在 Finder 顯示") : `用 ${app} 開啟${copy ? "副本" : ""}`.replace(/用 (?=[^A-Za-z])/, "用");
  return (
    <section
      id={at === "side" ? "ch-side" : undefined}
      className={at === "tab" ? "fv" : dialog ? "fv fv-dialog" : cover ? "ch-main ch-side fv full" : "ch-main ch-side fv"}
      aria-label="檔案"
      onKeyDown={(e) => {
        // 選單自己處理的 Escape 不算
        // 窄螢幕的 Escape 是回到對話 (ChatSide)，檔案留著
        if (e.key === "Escape" && !e.defaultPrevented && !(at === "tab" && onFull === undefined)) onClose();
      }}
    >
      <div className="fv-h">
        {onFull === undefined && at === "side" && (
          <button type="button" className="icon-btn" aria-label="回到對話" title="回到對話" onClick={onClose}>
            <Icon name="prev" />
          </button>
        )}
        <h2 ref={head} className="fv-p" tabIndex={-1} title={clean(copyPath)}>
          {crumbs.slice(0, -1).map((c, i) => (
            <Fragment key={i}>
              <span className="fv-d">{c}</span>
              <span className="fv-sep">/</span>
            </Fragment>
          ))}
          <b>{crumbs.at(-1) ?? clean(fileName(real))}</b>
        </h2>
        <CopyButton text={copyPath} label="路徑" />
        <span className="fv-sp" />
        {openable && (
          <div className="fv-open">
            <button type="button" className="btn sm" onClick={() => void run(false)}>
              <Icon name="external" size={14} />
              {openLabel}
            </button>
            {view.app !== "folder" && (
              <Menu label="其他開啟方式" title="其他開啟方式" buttonClass="btn sm fv-more" button={<Icon name="down" size={14} />}>
                {({ close }) => (
                  <>
                    <Item icon="external" onClick={() => (close(), void run(false))}>
                      {openLabel}
                    </Item>
                    {app !== "" && (
                      <Item icon="doc" onClick={() => (close(), void run(true))}>
                        在 Finder 顯示{copy ? "副本" : ""}
                      </Item>
                    )}
                    {onHost !== null && !copy && (
                      <Item icon="copy" onClick={() => (close(), void copyText(onHost))}>
                        複製電腦上的路徑
                      </Item>
                    )}
                    <div className="menu-sep" />
                    <Item
                      icon="gear"
                      onClick={() => {
                        close();
                        window.location.hash = href({ page: "settings", section: "webui" }).replace(/^#/, "");
                      }}
                    >
                      更改開啟的 App
                    </Item>
                  </>
                )}
              </Menu>
            )}
          </div>
        )}
        {onFull !== undefined && (
          <button type="button" className="icon-btn" aria-label={cover ? "縮小" : "放大"} title={cover ? "縮小" : "放大"} aria-pressed={cover} onClick={onFull}>
            <Icon name={cover ? "shrink" : "expand"} />
          </button>
        )}
        {(onFull !== undefined || at === "tab") && closable && (
          <button type="button" className="icon-btn" aria-label="關閉檔案" title="關閉" onClick={onClose}>
            <Icon name="x" />
          </button>
        )}
      </div>
      <div role="status" className={said !== null && !said.ok ? "fv-note bad" : "fv-note"}>
        {said?.text ?? (openable && copy && app !== "" ? `${host === null ? "這個檔案不在 workspace" : `這個檔案在主機 ${host} 上`}。在電腦上開的是唯讀副本，改了不會寫回去` : "")}
      </div>
      {text !== null && (
        <div className="fv-s">
          {md && (
            <div className="seg" role="group" aria-label="顯示方式">
              <button type="button" className={raw ? "" : "on"} aria-pressed={!raw} onClick={() => setRaw(false)}>
                預覽
              </button>
              <button type="button" className={raw ? "on" : ""} aria-pressed={raw} onClick={() => setRaw(true)}>
                原始碼
              </button>
            </div>
          )}
          <span>
            {countLines(text)} 行{view!.truncated && "以上"}
          </span>
          <span>{imageSize(view!.bytes)}</span>
          {view!.truncated && <span>檔案太大，只顯示前面一段</span>}
          <span className="fv-sp" />
          <CopyButton text={text} label="內容" />
        </div>
      )}
      <div className="fv-b" tabIndex={0} role="region" aria-label="檔案內容">
        {error !== null ? (
          <LoadFailed error={error} onRetry={() => setTries((n) => n + 1)} />
        ) : view === null ? (
          <Waiting text="讀取檔案中" />
        ) : view.state === "many" ? (
          <div className="fv-md">
            <p>有 {view.matches.length} 個同名的檔案，要看哪一個？</p>
            <ul className="fv-many">
              {view.matches.map((m) => (
                <li key={m}>
                  <button type="button" className="linkbtn" onClick={() => setPath(m)}>
                    {clean(m).replace(/^\/workspace\//, "")}
                  </button>
                </li>
              ))}
            </ul>
          </div>
        ) : text === null ? (
          <p className="empty">{view.state === "missing" && inContainer ? "找不到這個檔案。它在容器裡，可能已刪除，或容器重建時清空了" : WHY[view.state]}</p>
        ) : text === "" ? (
          <p className="empty">檔案是空的</p>
        ) : md && !raw ? (
          <Markdown className="fv-md" source={text} linkify colors />
        ) : (
          <Code text={text} name={real} from={file.from} to={file.to} />
        )}
      </div>
    </section>
  );
}

function Item({ icon, onClick, children }: { icon: "external" | "doc" | "copy" | "gear"; onClick: () => void; children: ReactNode }) {
  return (
    <button type="button" role="menuitem" className="menu-item" onClick={onClick}>
      <Icon name={icon} />
      {children}
    </button>
  );
}

const countLines = (text: string): number => (text === "" ? 0 : text.replace(/\n$/, "").split("\n").length);

/** 有行號的原文；指定的行標示並捲到看得見 */
function Code({ text, name, from, to }: { text: string; name: string; from: number | null; to: number | null }) {
  const mark = useRef<HTMLSpanElement>(null);
  const count = countLines(text);
  const on = from !== null && from <= count;
  const last = Math.min(to ?? from ?? 0, count);
  const at = on ? ({ "--from": from - 1, "--lines": last - from + 1 } as CSSProperties) : undefined;
  // 不能直接回傳：較新的 Chromium 的 scrollIntoView 回傳 Promise，React 會當成清理的函式
  useEffect(() => {
    mark.current?.scrollIntoView({ block: "center" });
  }, [on, from, to]);
  const body = useMemo(() => colored(text, languageOf(name)), [text, name]);
  const numbers = useMemo(() => Array.from({ length: count }, (_, i) => i + 1).join("\n"), [count]);
  return (
    <div className="fv-code">
      {on && <span ref={mark} className="fv-mark" style={at} />}
      <pre className={on ? "fv-n on" : "fv-n"} style={at} aria-hidden="true">
        {numbers}
      </pre>
      <pre className="fv-src">{body}</pre>
    </div>
  );
}
