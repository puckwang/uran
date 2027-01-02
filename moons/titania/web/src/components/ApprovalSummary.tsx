// 一筆核准的內容：警告、要做什麼、欄位、Agent 寫的內容 (lib/approvalText)；認不得的格式顯示原文。
// 內容是 Agent 寫的，一律純文字 (不套用 markdown，只連結 GitLab 參照)，框起來並標明；原文隨時可展開。

import { useId, useState } from "react";
import type { ApprovalView } from "../api/types";
import { approvalRisk, firstLines } from "../lib/approvals";
import { approvalLine, BODY_LINES, parseApproval, shortenedNote, type ApprovalText, type FlowStep } from "../lib/approvalText";
import { cleanBlock } from "../lib/chat";
import { href } from "../lib/router";
import { clean } from "../lib/text";
import { Icon } from "./Icon";
import { PackageName } from "./PackageName";
import type { Fact } from "./ui";
import { Refd, RefText } from "./RefText";

/** 原文 (認不得的格式) 預設顯示的行數 */
const RAW_LINES = 5;

export function Warnings({ list }: { list: readonly string[] }) {
  if (list.length === 0) return null;
  return (
    <ul className="ap-warns" aria-label="注意">
      {list.map((w) => (
        <li key={w}>
          <Icon name="alert" size={14} />
          <Refd text={clean(w)} />
        </li>
      ))}
    </ul>
  );
}

/** 要做什麼；套件名稱連到官方網站的套件頁，GitLab 參照連到 GitLab */
export function ApprovalLead({ p }: { p: Pick<ApprovalText, "lead" | "pkg"> }) {
  if (p.pkg === undefined) return <Refd text={clean(p.lead)} />;
  return (
    <>
      {clean(p.lead.slice(0, -p.pkg.name.length))}
      <PackageName eco={p.pkg.eco} name={p.pkg.name} />
    </>
  );
}

/** 一行的說明 (`approvalLine`)；套件名稱與 GitLab 參照可點，所以不能放在按鈕或連結裡 */
export function ApprovalLine({ a }: { a: Pick<ApprovalView, "action" | "agent" | "summary"> }) {
  const line = approvalLine(a);
  const p = parseApproval(a);
  if (p?.pkg === undefined || !line.startsWith(p.lead)) return <RefText value={line} />;
  return (
    <span>
      <ApprovalLead p={p} />
      <Refd text={clean(line.slice(p.lead.length))} />
    </span>
  );
}

/** 決定前要先看的事；認不得的格式只有「摘要縮短了」 */
export function approvalWarnings(a: Pick<ApprovalView, "action" | "agent" | "summary">): string[] {
  const p = parseApproval(a);
  if (p !== null) return p.warnings;
  const note = shortenedNote(a.summary);
  return note === null ? [] : [note];
}

/** 純文字的一塊：超過 `lines` 行時可展開 (`full`：一律全部顯示) */
function TextBlock({ text, lines, full, untrusted, label }: { text: string; lines: number; full: boolean; untrusted: boolean; label?: string }) {
  const [open, setOpen] = useState(false);
  const id = useId();
  const { head, more } = firstLines(text, lines);
  return (
    <>
      <pre id={id} className={untrusted ? "pre ap-sum ap-sum-u" : "pre ap-sum"} aria-label={label}>
        <Refd text={open || full ? text : head} />
      </pre>
      {more && !full && (
        <button type="button" className="linkbtn ap-more" aria-expanded={open} aria-controls={id} onClick={() => setOpen((v) => !v)}>
          {open ? "收合" : "展開"}
        </button>
      )}
    </>
  );
}

/** 新增流程的步驟；由你做的標出來 */
function Steps({ steps }: { steps: readonly FlowStep[] }) {
  return (
    <ol className="ap-steps" aria-label="步驟">
      {steps.map((s, i) => (
        <li key={i} className={["ap-step", s.who === null && "ap-step-you", s.next && "ap-step-next"].filter(Boolean).join(" ")}>
          <span className="ap-step-name">{clean(s.name)}</span>
          <span className="ap-step-who">{s.who === null ? "你" : clean(s.who)}</span>
        </li>
      ))}
    </ol>
  );
}

/** `full`：內容不收合 (已處理的展開後)；`card`：待核准的卡片，只有欄位與 Agent 寫的內容 (標題、警告、署名由卡片顯示) */
export function ApprovalSummary({ a, full = false, card = false }: { a: Pick<ApprovalView, "action" | "agent" | "summary">; full?: boolean; card?: boolean }) {
  const [raw, setRaw] = useState(false);
  const id = useId();
  const { untrusted } = approvalRisk(a.action, a.summary);
  const p = parseApproval(a);
  const summary = cleanBlock(a.summary);
  if (p === null) {
    return (
      <>
        {!card && <Warnings list={approvalWarnings(a)} />}
        {summary.trim() !== "" && <TextBlock text={summary} lines={RAW_LINES} full={full} untrusted={untrusted} />}
      </>
    );
  }
  return (
    <div className="ap-text">
      {!card && <Warnings list={p.warnings} />}
      {!card && <p className="ap-lead"><ApprovalLead p={p} /></p>}
      {!card && p.help !== undefined && <span className="dim">{clean(p.help)}</span>}
      {p.fields.length > 0 && (
        <dl className="ap-fields">
          {p.fields.map((f) => (
            <div key={f.label} className={f.value.includes("\n") ? "ap-field-l" : undefined}>
              <dt className={card && f.bare ? "sr-only" : undefined}>{f.label}</dt>
              <dd className={[f.code && "mono", card && f.written && "ap-field-a"].filter(Boolean).join(" ") || undefined}><Refd text={clean(f.value)} /></dd>
            </div>
          ))}
        </dl>
      )}
      {p.steps !== undefined && p.steps.length > 1 && <Steps steps={p.steps} />}
      {p.chats !== undefined && (
        <dl className="ap-fields">
          <div className="ap-field-l">
            <dt>根據</dt>
            <dd className="ap-chats">
              {p.chats.map((c) => (
                <a key={c.id} href={href({ page: "chats", id: c.id })}>
                  {clean(c.title)}
                </a>
              ))}
            </dd>
          </div>
        </dl>
      )}
      {p.body && (
        <div className="ap-body">
          {!card && (
            <span className="ap-body-h">
              {p.body.label} <span className="dim">(Agent 寫的內容)</span>
            </span>
          )}
          <TextBlock text={cleanBlock(p.body.text)} lines={BODY_LINES} full={full} untrusted={untrusted} label={p.body.label} />
        </div>
      )}
      {!card && (
        <button type="button" className="linkbtn ap-more" aria-expanded={raw} aria-controls={raw ? id : undefined} onClick={() => setRaw((v) => !v)}>
          {raw ? "隱藏原文" : "原文"}
        </button>
      )}
      {raw && (
        <pre className="pre ap-sum" id={id} aria-label="原文">
          <Refd text={summary} />
        </pre>
      )}
    </div>
  );
}

/** 確認對話框的事實：警告在最前面；認不得的格式沒有 (核准前一律看全文) */
export function approvalFacts(a: Pick<ApprovalView, "action" | "agent" | "summary">): Fact[] {
  const p = parseApproval(a);
  if (p === null) return [];
  return [
    ...(p.warnings.length > 0 ? [["注意", <strong>{clean(p.warnings.join("；"))}</strong>] satisfies Fact] : []),
    ["操作", <ApprovalLead p={p} />],
    ...(p.help === undefined ? [] : [["說明", clean(p.help)] satisfies Fact]),
    ...p.fields.map((f): Fact => [f.label, <span className={f.code ? "mono ap-fact" : "ap-fact"}>{clean(f.value)}</span>]),
  ];
}
