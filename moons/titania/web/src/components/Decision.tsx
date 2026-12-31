// 一個決定的內容 (docs/web/confirmations.md)：理由、其他作法、相關，與展開才讀取的「當時的對話」「改了什麼」。
// 待辦頁、對話中的卡片與側欄共用；送出前的審核 (ReviewModal) 也用理由、相關與當時的對話。

import { useMemo, useState, type ReactNode } from "react";
import type { ConfirmationView, EditView, Moment, MomentView } from "../api/types";
import { cleanBlock } from "../lib/chat";
import { unified } from "../lib/diff";
import { query } from "../lib/format";
import { useHref } from "../lib/hosts";
import { ADOPTED } from "../lib/inbox";
import { Markdown } from "../lib/markdown";
import { fileLabel, refOf } from "../lib/refs";
import { clean } from "../lib/text";
import { useApi, type ApiState } from "../lib/useApi";
import { FilePath, FilesOf } from "./FilePath";
import { Icon } from "./Icon";
import { Btn, InlineError, Txt, When } from "./ui";
import { useGitlabBase } from "../lib/gitlabUrl";
import { Refd, RefText } from "./RefText";

/** 對話的標題 (Thread 前面加上主對話的)、Agent、時間 */
export function Where({ c, children }: { c: ConfirmationView; children?: ReactNode }) {
  const href = useHref();
  const lead = c.path.length > 1 ? c.path[c.path.length - 1]! : null;
  return (
    <p className="dc-where">
      {c.lead !== null && lead !== null && (
        <>
          <a href={href({ page: "chats", id: lead })}>
            <Txt value={c.lead} />
          </a>
          <Icon name="next" size={10} />
        </>
      )}
      {c.chat_state === null ? (
        <span>
          <Txt value={c.title} /> (已刪除)
        </span>
      ) : (
        <a href={href({ page: "chats", id: c.chat })}>
          <Txt value={c.title} />
        </a>
      )}
      <span>
        · <Txt value={c.agent} /> · <When ts={c.created_ms} />
        {c.times > 1 && ` · 問過 ${c.times} 次`}
      </span>
      {children}
    </p>
  );
}

export function Refs({ list, chat }: { list: readonly string[]; chat: string | null }) {
  const gitlab = useGitlabBase();
  const refs = useMemo(() => list.map((t) => refOf(t, gitlab)), [list, gitlab]);
  const files = refs.flatMap((r) => (r.kind === "file" ? [r.file] : []));
  return (
    <FilesOf.Provider value={chat}>
      <ul className="dc-refs">
        {refs.map((r, i) => (
          <li key={i}>
            {r.kind === "file" ? (
              <FilePath file={r.file} all={files}>
                {clean(fileLabel(r.file))}
              </FilePath>
            ) : r.kind === "link" ? (
              <a className="dc-ref" href={r.href} target="_blank" rel="noopener noreferrer">
                <Icon name="external" size={13} />
                <Txt value={r.text} />
              </a>
            ) : (
              <span className="dc-ref mono">
                <RefText value={r.text} />
              </span>
            )}
          </li>
        ))}
      </ul>
    </FilesOf.Provider>
  );
}

/** 已先採用、為什麼、其他作法、改回來、相關；`onPick`：直接改用其他作法 (不能改時省略) */
export function Facts({ c, busy = false, onPick, children }: { c: ConfirmationView; busy?: boolean; onPick?: (name: string) => void; children?: ReactNode }) {
  return (
    <dl className="dc-facts">
      <div>
        <dt>{ADOPTED}</dt>
        <dd className="dc-chose">
          <RefText value={c.chose} />
        </dd>
      </div>
      {c.why !== null && (
        <div>
          <dt>為什麼</dt>
          <dd>
            <RefText value={c.why} />
          </dd>
        </div>
      )}
      {c.others.length > 0 && (
        <div>
          <dt>其他作法</dt>
          <dd>
            <ul className="dc-others">
              {c.others.map((o, i) => (
                <li key={i}>
                  <span>
                    <strong>
                      <RefText value={o.name} />
                    </strong>
                    <br />
                    <RefText value={o.note} />
                  </span>
                  {onPick && (
                    <Btn className="sm" disabled={busy} aria-label={`改用這個：${clean(o.name)}`} onClick={() => onPick(o.name)}>
                      改用這個
                    </Btn>
                  )}
                </li>
              ))}
            </ul>
          </dd>
        </div>
      )}
      <div>
        <dt>改回來</dt>
        <dd>
          <RefText value={c.undo} />
        </dd>
      </div>
      {c.refs.length > 0 && (
        <div>
          <dt>相關</dt>
          <dd>
            <Refs list={c.refs} chat={c.files} />
          </dd>
        </div>
      )}
      {children}
    </dl>
  );
}

export function Fold({ label, open, onToggle, children }: { label: string; open: boolean; onToggle: () => void; children: ReactNode }) {
  return (
    <div className="dc-fold">
      <button type="button" className="linkbtn" aria-expanded={open} onClick={onToggle}>
        <Icon name={open ? "down" : "next"} size={12} />
        {label}
      </button>
      {open && children}
    </div>
  );
}

/** 同一個檔案的修改合在一起 (依第一次出現的順序) */
function byFile(edits: readonly EditView[]): { path: string; edits: EditView[] }[] {
  const out = new Map<string, EditView[]>();
  for (const e of edits) out.set(e.path, [...(out.get(e.path) ?? []), e]);
  return [...out].map(([path, list]) => ({ path, edits: list }));
}

function FileEdits({ path, edits }: { path: string; edits: readonly EditView[] }) {
  const parts = useMemo(() => edits.map((e) => ({ lines: unified(e.old, e.new), cut: e.truncated })), [edits]);
  const count = (sign: string) => parts.reduce((n, p) => n + p.lines.filter((l) => l.sign === sign).length, 0);
  return (
    <figure className="rv-code dc-edit">
      <figcaption>
        <span className="mono">{clean(path).replace(/^\/workspace\//, "")}</span>{" "}
        <span className="num">
          <span className="c-ok">+{count("+")}</span> <span className="c-bad">−{count("-")}</span>
        </span>
      </figcaption>
      {parts.map((p, i) => (
        <pre key={i} tabIndex={0} aria-label={`${clean(path)} 的第 ${i + 1} 處修改`}>
          {p.lines.map((l, k) => (
            <span key={k} className={l.sign === "+" ? "d-add" : l.sign === "-" ? "d-del" : undefined}>
              {" "}
              {l.sign} {cleanBlock(l.text)}
              {"\n"}
            </span>
          ))}
          {p.cut && <span className="dim"> 內容太長，只列出前面的</span>}
        </pre>
      ))}
    </figure>
  );
}

/** 讀取中、失敗或找不到時顯示的；讀到時為 null */
const missing = (v: ApiState<MomentView>): ReactNode =>
  v.initial ? <span className="skel skel-line" aria-hidden="true" /> : v.data === null ? <InlineError error={v.error ?? "讀取失敗"} onRetry={v.reload} /> : v.data.moment === null ? <p className="dim">找不到當時的對話，可能已刪除</p> : null;

function Said({ m, agent }: { m: Moment; agent: string }) {
  const href = useHref();
  return (
    <div className="dc-talk">
      {m.said.map((s, i) => (
        <div key={i} className={s.user ? "me" : undefined}>
          <b>{s.user ? "你" : clean(agent)}</b>
          {s.user ? <p><Refd text={cleanBlock(s.text)} /></p> : <Markdown source={s.text} linkify />}
          {s.truncated && <p className="dim">內容太長，只列出前面的</p>}
        </div>
      ))}
      <a href={href({ page: "chats", id: m.chat, at: m.seq })}>到對話中的這一段</a>
    </div>
  );
}

/** 只有「當時的對話」；`path`：展開時讀取的 API */
export function Talk({ path, agent }: { path: string; agent: string }) {
  const [open, setOpen] = useState(false);
  const v = useApi<MomentView>(open ? path : null);
  const m = v.data?.moment;
  return (
    <Fold label="當時的對話" open={open} onToggle={() => setOpen(!open)}>
      {missing(v) ?? (m && <Said m={m} agent={agent} />)}
    </Fold>
  );
}

/** 記下時的對話與改了什麼。`here`：卡片就在那段對話裡，不必再列對話 */
export function Context({ c, here = false }: { c: ConfirmationView; here?: boolean }) {
  const [talk, setTalk] = useState(false);
  const [diff, setDiff] = useState(false);
  const v = useApi<MomentView>(talk || diff ? `/api/confirmations/context${query({ id: c.id })}` : null);
  if (c.chat_state === null && c.from.length === 0) return null;
  const m = v.data?.moment ?? null;
  const state = missing(v);
  return (
    <>
      {!here && (
        <Fold label="當時的對話" open={talk} onToggle={() => setTalk(!talk)}>
          {state ?? (m && <Said m={m} agent={c.agent} />)}
        </Fold>
      )}
      <Fold label="改了什麼" open={diff} onToggle={() => setDiff(!diff)}>
        {state ??
          (m && (
            <>
              {m.edits.length === 0 && <p className="dim">這個回合沒有直接修改檔案，用指令改的不會列出</p>}
              {m.edits.length > 0 && !m.related && <p className="dim">這個回合的所有修改，可能包含其他事</p>}
              {byFile(m.edits).map((f) => (
                <FileEdits key={f.path} {...f} />
              ))}
              {m.more && <p className="dim">還有太多或太長的修改沒有列出，請到對話中看</p>}
            </>
          ))}
      </Fold>
    </>
  );
}

/** 選了其他作法時送給 Agent 的話 */
export const pickText = (name: string): string => `改用「${clean(name)}」`;

