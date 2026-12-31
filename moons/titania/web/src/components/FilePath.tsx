// 對話中的檔案路徑 (規則見 lib/filePath.ts、docs/web/chats.md「檔案」)：縮寫成檔名，滑過看完整的路徑與複製。
// 確定不存在的照原文，不能點 (lib/filesThere)。文字檔在旁邊的面板檢視 (components/FilePanel)；圖片、PDF 等以電腦上的 App 開。

import { createContext, useContext, useEffect, useLayoutEffect, useRef, useState } from "react";
import type { FileView } from "../api/types";
import { fileName, isBinary, lines, shortName, type FileRef } from "../lib/filePath";
import { noteFile, recheckFiles, useFileGone } from "../lib/filesThere";
import { openFile, type Opened } from "../lib/openFile";
import { query } from "../lib/format";
import { useHost, useHostApi, type HostName } from "../lib/hosts";
import { clean } from "../lib/text";
import { isTouch } from "./Composer";
import { Icon } from "./Icon";
import { CopyButton } from "./ui";

/** 這段文字屬於哪一段對話 (相對路徑由它的 Agent 的資料夾找起)；null 時路徑照原文 */
export const FilesOf = createContext<string | null>(null);

/** 要檢視的檔案：哪一台的哪一段對話 */
export interface FileTarget {
  host: HostName;
  chat: string;
  file: FileRef;
}

/** 頁面的檢視面板 (components/FilePanel 的 useFilePanel) */
export const FileViewer = createContext<{ target: FileTarget | null; open: (t: FileTarget) => void } | null>(null);

const GONE: Opened = { ok: true, text: "找不到這個檔案" };

/** 滑過多久才出現；離開多久才收起 (移到提示上按複製) */
const SHOW_MS = 250;
const HIDE_MS = 150;

/** all：同一則訊息的路徑；children：自己的文字 (markdown 的連結) */
export function FilePath({ file, all, children }: { file: FileRef; all: readonly FileRef[]; children?: React.ReactNode }) {
  const chat = useContext(FilesOf);
  const viewer = useContext(FileViewer);
  const host = useHost();
  const api = useHostApi();
  const [tip, setTip] = useState(false);
  const [said, setSaid] = useState<Opened | null>(null);
  const [busy, setBusy] = useState(false);
  const timer = useRef(0);
  useEffect(() => () => window.clearTimeout(timer.current), []);
  const gone = useFileGone(viewer === null ? null : chat, file.path);
  if (chat === null || viewer === null) return <>{children ?? <code>{clean(file.path + lines(file))}</code>}</>;

  const later = (show: boolean) => {
    window.clearTimeout(timer.current);
    timer.current = window.setTimeout(
      () => {
        setTip(show);
        if (!show) setSaid(null);
      },
      show ? SHOW_MS : HIDE_MS,
    );
  };
  const view = () => viewer.open({ host, chat, file });
  const click = async () => {
    // 手機與平板開不了電腦上的 App：在面板說明，可以複製路徑
    if (!isBinary(file.path) || isTouch()) return view();
    if (busy) return;
    window.clearTimeout(timer.current);
    setTip(true);
    setBusy(true);
    const r = await openFile(api, chat, file.path, false);
    setBusy(false);
    if (r === "many") view();
    else {
      setSaid(r);
      if (!r.ok) recheckFiles();
    }
  };
  const t = viewer.target;
  const on = t !== null && t.host === host && t.chat === chat && t.file.path === file.path && t.file.from === file.from;
  const label = shortName(file, all);
  return (
    <span
      className="fp"
      onPointerEnter={(e) => e.pointerType === "mouse" && later(true)}
      onPointerLeave={(e) => e.pointerType === "mouse" && later(false)}
      onFocus={(e) => e.target.matches(":focus-visible") && later(true)}
      onBlur={(e) => !e.currentTarget.contains(e.relatedTarget) && later(false)}
      onKeyDown={(e) => {
        if (e.key !== "Escape" || !tip) return;
        e.stopPropagation();
        setTip(false);
      }}
    >
      {gone ? (
        <span className="fp-gone">{children ?? <code>{clean(file.path + lines(file))}</code>}</span>
      ) : (
        <button type="button" className={on ? "fp-open on" : "fp-open"} aria-label={`開啟 ${clean(file.path)}`} aria-busy={busy} onClick={() => void click()}>
          <Icon name="doc" size={13} />
          {children ?? clean(label)}
        </button>
      )}
      {tip && <Tip chat={chat} file={file} said={gone ? GONE : said} busy={busy} />}
    </span>
  );
}

/** 完整的路徑：查得到時是電腦上的位置 */
function Tip({ chat, file, said, busy }: { chat: string; file: FileRef; said: Opened | null; busy: boolean }) {
  const api = useHostApi();
  const host = useHost();
  const ref = useRef<HTMLSpanElement>(null);
  const [path, setPath] = useState(file.path);
  useEffect(() => {
    let live = true;
    api<FileView>(`/api/chats/file${query({ id: chat, path: file.path })}`).then(
      (v) => {
        if (v.state === "missing") noteFile(host, chat, file.path, false);
        if (live) setPath(v.host_path ?? (v.path || file.path));
      },
      // 查不到時顯示 Agent 寫的
      () => {},
    );
    return () => {
      live = false;
    };
  }, [api, chat, file.path]);
  useLayoutEffect(() => {
    const el = ref.current;
    const chip = el?.parentElement?.querySelector(".fp-open, .fp-gone")?.getBoundingClientRect();
    if (!el || !chip) return;
    if (!el.matches(":popover-open")) el.showPopover();
    const { offsetWidth: w, offsetHeight: h } = el;
    const below = chip.bottom + 6;
    el.style.left = `${Math.max(8, Math.min(chip.left, document.documentElement.clientWidth - w - 8))}px`;
    el.style.top = `${below + h > document.documentElement.clientHeight - 8 ? Math.max(8, chip.top - 6 - h) : below}px`;
  }, [path, said, busy]);
  return (
    <span ref={ref} className="fp-tip" popover="manual">
      <span className="fp-tip-p">{clean(path)}</span>
      <CopyButton text={path} label={`${clean(fileName(path))} 的路徑`} />
      <span role="status" className={said !== null && !said.ok ? "fp-tip-s bad" : "fp-tip-s"}>
        {busy ? "開啟中" : said?.text}
      </span>
    </span>
  );
}
