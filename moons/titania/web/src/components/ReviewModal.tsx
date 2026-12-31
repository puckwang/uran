// 送出前的審核 (docs/web/reviews.md)：留言一次看一則，label 與 reviewer 的變更一起看，採用或略過；最後一次送出。
// 決定與修改存在伺服器，關閉後可以接著看。

import { useEffect, useRef, useState, type MouseEvent, type ReactNode } from "react";
import type { GitLabChange, GitLabOverview } from "../api/types";
import { errorText } from "../lib/coreText";
import { query } from "../lib/format";
import { itemPath, stateText } from "../lib/gitlab";
import { HostTag, ItemScope, useHostApi, useHref } from "../lib/hosts";
import { WORKING } from "../lib/inbox";
import { Markdown, safeHref } from "../lib/markdown";
import { replyDraft } from "../lib/reply";
import { amount, changeRows, codeAround, discussionOf, doneText, groupKey, isChange, itemName, line, openGroups, openReview, place, rowKey, useOpened, useReviews, type ChangeRow, type Review, type ReviewGroup } from "../lib/reviews";
import { cleanBlock } from "../lib/chat";
import { clean } from "../lib/text";
import { useAction, useApi, type ApiState } from "../lib/useApi";
import { Fold, Refs, Talk } from "./Decision";
import { useDirtyClose } from "./DirtyClose";
import { Icon } from "./Icon";
import { Waiting } from "./Orbit";
import { Btn, Dialog, Dot, InlineError, Txt, When } from "./ui";
import { RefText } from "./RefText";

/** 留言的那幾行程式碼 */
function Code({ c }: { c: Review }) {
  const v = useApi<{ items: GitLabChange[] }>(itemPath({ kind: c.kind, project: c.project_id, iid: c.iid }, "changes"));
  const lines = v.data ? codeAround(v.data.items, c) : null;
  return (
    <figure className="rv-code">
      <figcaption className="mono">
        <Txt value={c.file ?? ""} />
        {lines === null && c.line !== null && `:${c.line}`}
      </figcaption>
      {lines !== null && (
        <pre>
          {lines.map((l, i) => (
            <span key={i} className={[l.sign === "+" ? "d-add" : l.sign === "-" ? "d-del" : "", l.at ? "rv-at" : ""].filter(Boolean).join(" ") || undefined}>
              <i>{l.n}</i>
              {l.sign} {cleanBlock(l.text)}
              {"\n"}
            </span>
          ))}
        </pre>
      )}
      {v.initial && <Waiting text="讀取程式碼中" small />}
      {lines === null && !v.initial && <p className="dim">{v.error ? "讀不到程式碼" : "這一行不在變更的前幾個檔案裡"}</p>}
    </figure>
  );
}

const External = ({ href, children }: { href: string; children: ReactNode }) => (
  <a href={href} target="_blank" rel="noopener noreferrer">
    {children}
  </a>
);

/** 所回覆的整串討論；`v`：這個 MR、Issue */
function Replied({ c, v }: { c: Review; v: ApiState<GitLabOverview> }) {
  const notes = ((v.data && discussionOf(v.data.discussions, c)?.notes) || []).filter((n) => !n.system);
  const url = safeHref(v.data?.web_url ?? "");
  if (notes.length === 0) return v.initial ? <Waiting text="讀取留言中" small /> : <p className="dim">{v.error ? "讀不到原本的留言" : "原本的留言不在最近的討論裡"}</p>;
  return (
    <section className="rv-thread" aria-label="討論串">
      <h3>
        討論串 <span className="dim">{notes.length} 則</span>
        {url !== null && <External href={`${url}#note_${notes[0]!.note_id}`}>在 GitLab 開啟</External>}
      </h3>
      <div className="rv-replied" tabIndex={0} role="group" aria-label="討論串的留言">
        {notes.map((n) => (
          <div key={n.note_id}>
            <strong>
              <Txt value={n.author} />
            </strong>
            <Markdown source={n.body} project={c.path} />
            {n.body_truncated && <p className="dim">內容太長，只列出前面的</p>}
          </div>
        ))}
      </div>
    </section>
  );
}

/** MR、Issue 的標題 (連到 GitLab)；`named`：前面加上 `group/app!128` */
function Title({ c, v, named = false }: { c: Review; v: ApiState<GitLabOverview>; named?: boolean }) {
  const name = named ? itemName(c) : "";
  if (!v.data) return named ? <span>{name}</span> : v.initial ? <span className="skel skel-line" aria-hidden="true" /> : null;
  const url = safeHref(v.data.web_url);
  const text = (
    <>
      {name} <Txt value={v.data.title} />
    </>
  );
  return url === null ? (
    <span>{text}</span>
  ) : (
    <External href={url}>
      {text} <Icon name="external" size={13} />
    </External>
  );
}

/** 寫它的對話、Agent 與時間 */
function Where({ c, children }: { c: Review; children?: ReactNode }) {
  const href = useHref();
  return (
    <p className="dc-where">
      {c.chat !== null && c.title !== null && (
        <a href={href({ page: "chats", id: c.chat })}>
          <Txt value={c.title} />
        </a>
      )}
      <span>
        {c.chat !== null && c.title !== null && "· "}
        <Txt value={c.agent} /> · <When ts={c.created_ms} />
        {children}
      </span>
      <HostTag host={c.host} />
    </p>
  );
}

/** 這個 MR、Issue 與寫它的對話 */
function Head({ c, v }: { c: Review; v: ApiState<GitLabOverview> }) {
  const o = v.data;
  return (
    <div className="rv-head">
      <h3>
        <Title c={c} v={v} named />
      </h3>
      {o && (
        <p className="dc-where">
          <span>
            <Txt value={o.author} /> 開的 · {stateText(o.state)}
            {o.source_branch && o.target_branch && (
              <>
                {" · "}
                <Txt value={o.source_branch} /> → <Txt value={o.target_branch} />
              </>
            )}
            {c.kind === "issue" && o.labels.length > 0 && ` · ${o.labels.map(clean).join("、")}`}
          </span>
        </p>
      )}
      <Where c={c} />
    </div>
  );
}

/** MR、Issue 的說明 (展開才顯示) */
function Description({ c, v }: { c: Review; v: ApiState<GitLabOverview> }) {
  const [open, setOpen] = useState(false);
  if (!v.data?.description) return null;
  return (
    <Fold label={`${c.kind === "mr" ? "MR" : "Issue"} 的說明`} open={open} onToggle={() => setOpen(!open)}>
      <div className="rv-replied" tabIndex={0} role="group" aria-label="說明的內容">
        <Markdown source={v.data.description} project={c.path} />
        {v.data.description_truncated && <p className="dim">內容太長，只列出前面的</p>}
      </div>
    </Fold>
  );
}

/** Agent 寫的理由、相關與當時的對話 */
function Reasons({ c }: { c: Review }) {
  const chat = c.title === null ? null : c.chat;
  return (
    <>
      {(c.why !== null || c.refs.length > 0) && (
        <dl className="dc-facts">
          {c.why !== null && (
            <div>
              <dt>為什麼</dt>
              <dd>
                <RefText value={c.why} />
              </dd>
            </div>
          )}
          {c.refs.length > 0 && (
            <div>
              <dt>相關</dt>
              <dd>
                <Refs list={c.refs} chat={chat} />
              </dd>
            </div>
          )}
        </dl>
      )}
      {chat !== null && <Talk path={`/api/reviews/context${query({ id: c.id })}`} agent={c.agent} />}
    </>
  );
}

function One({ c, v }: { c: Review; v: ApiState<GitLabOverview> }) {
  return (
    <>
      {c.file !== null ? <Code c={c} /> : (c.discussion !== null || c.reply_to !== null) && <Replied c={c} v={v} />}
      {c.source === "request_changes" && <p className="dim">要求修改</p>}
      {c.source === "reviewed" && <p className="dim">審查的總結</p>}
      {c.note !== null && <InlineError error={errorText(c.note) ?? clean(c.note)} />}
    </>
  );
}

/** 開始新任務的原因 */
const starts = (r: ChangeRow) => (r.what === "labels" ? "觸發 label：bot 會開始新任務" : "Bot 成為 reviewer 會開始新任務");

/** label 與 reviewer 的變更：現在的，與每一項要不要採用 */
function Changes({ rows, changes, on, v, notes, busy, onToggle }: { rows: readonly ChangeRow[]; changes: readonly Review[]; on: ReadonlySet<string>; v: ApiState<GitLabOverview>; notes: readonly string[]; busy: boolean; onToggle: (r: ChangeRow) => void }) {
  return (
    <>
      {notes.map((n) => (
        <InlineError key={n} error={errorText(n) ?? clean(n)} />
      ))}
      {(["labels", "reviewers"] as const).map((what) => {
        const list = rows.filter((r) => r.what === what);
        if (list.length === 0) return null;
        const now = (what === "labels" ? v.data?.labels : v.data?.reviewers) ?? null;
        const name = what === "labels" ? "Label" : "Reviewer";
        return (
          <section key={what} className="rv-ch" aria-label={name}>
            <h3>{name}</h3>
            {(now !== null || v.error !== null) && (
              <p className="rv-now">
                <span className="dim">現在</span>
                {now === null ? <span className="dim">讀不到</span> : now.length === 0 ? <span className="dim">沒有</span> : now.map((n) => <span key={n} className="tag"><Txt value={n} /></span>)}
              </p>
            )}
            {list.map((r) => (
              <label key={rowKey(r)} className="check rv-ch-r">
                <input type="checkbox" checked={on.has(rowKey(r))} disabled={busy} onChange={() => onToggle(r)} />
                <span className={r.op === "add" ? "c-ok" : "c-bad"}>{r.op === "add" ? "加上" : "移除"}</span>
                <span className="rv-ch-n">
                  <span className="tag">{r.name}</span>
                  {r.starts && <span className="rv-ch-w">{starts(r)}</span>}
                </span>
              </label>
            ))}
            {changes.map((c) => c.source === what && <Reasons key={c.id} c={c} />)}
          </section>
        );
      })}
    </>
  );
}

const choiceLabel = { send: "採用", drop: "略過" } as const;

/** 全部的一覽：點一則回去看 */
function Summary({ items, onPick }: { items: readonly Review[]; onPick: (c: Review) => void }) {
  return (
    <ul className="rv-list">
      {items.map((c) => (
        <li key={c.id}>
          <button type="button" onClick={() => onPick(c)}>
            <Dot tone={c.choice === "send" || c.state === "sent" ? "ok" : c.choice === "drop" ? "off" : "warn"}>{c.choice === null ? "還沒決定" : choiceLabel[c.choice]}</Dot>
            <span className="rv-list-t">{line(c)}</span>
            <span className="dim">{place(c)}</span>
          </button>
        </li>
      ))}
    </ul>
  );
}

const LIST = "list";
/** 變更的那一步 (在留言之後) */
const CHANGES = "changes";
type Step = number | typeof CHANGES | typeof LIST;
type Pass = { id: number; updated_ms: number };

function Body({ items, onClose }: { items: Review[]; onClose: () => void }) {
  const { reload } = useReviews();
  const call = useHostApi();
  const act = useAction();
  // 剛決定的先照新的顯示，不等下一次更新
  const [mine, setMine] = useState<ReadonlyMap<number, Partial<Review>>>(new Map());
  const now = items.map((c) => {
    const m = mine.get(c.id);
    return m && (m.updated_ms ?? 0) > c.updated_ms ? { ...c, ...m } : c;
  });
  const notes = now.filter((c) => !isChange(c));
  const changes = now.filter(isChange);
  const steps: Step[] = [...notes.map((c) => c.id), ...(changes.length > 0 ? [CHANGES as Step] : [])];
  const [at, setAt] = useState<Step>(() => notes.find((c) => c.choice === null)?.id ?? (changes.some((c) => c.choice === null) ? CHANGES : LIST));
  const [text, setText] = useState<string | null>(null);
  const i = steps.indexOf(at);
  const c = notes.find((x) => x.id === at);
  const inChanges = at === CHANGES && changes.length > 0;
  // 每一項要不要採用：還沒按採用前只在畫面上
  const rows = changeRows(changes);
  const [flipped, setFlipped] = useState<ReadonlySet<string>>(new Set());
  const on = new Set(rows.filter((r) => r.keep !== flipped.has(rowKey(r))).map(rowKey));
  const draft = c && text !== null ? replyDraft(c.body, text) : null;
  const leave = useDirtyClose({ dirty: draft?.edited === true, title: "關閉審核", onClose });
  const top = useRef<HTMLDivElement>(null);
  useEffect(() => {
    top.current?.closest(".dialog-b")?.scrollTo(0, 0);
  }, [at]);

  type Decision = Pick<Partial<Review>, "choice" | "body" | "change">;
  /** 記下決定；失敗時為 null */
  const decide = async (r: Review, d: Decision): Promise<Pass | null> => {
    let at: Pass | null = null;
    const kept = (l: readonly { keep: boolean }[]) => l.flatMap((x, k) => (x.keep ? [k] : []));
    await act.run(async () => {
      const body = { id: r.id, ...(d.choice ? { choice: d.choice } : {}), ...(d.body === undefined ? {} : { text: d.body }), ...(d.change ? { keep: { add: kept(d.change.add), remove: kept(d.change.remove) } } : {}) };
      const v = await call<{ updated_ms: number }>("/api/reviews/decide", { method: "POST", body });
      at = { id: r.id, updated_ms: v.updated_ms };
      setMine((m) => new Map(m).set(r.id, { ...m.get(r.id), ...d, note: null, updated_ms: v.updated_ms, ...(d.body === undefined ? {} : { edited: true }) }));
    });
    reload();
    return at;
  };
  /** 決定了這一步：只有一步時直接送出，否則看下一步 */
  const done = async (ready: readonly Pass[]) => {
    if (steps.length === 1) await submit(ready);
    else setAt(steps[i + 1] ?? LIST);
  };
  const pick = async (choice: "send" | "drop") => {
    if (!c) return;
    const seen = c.choice === choice ? c : await decide(c, { choice });
    if (seen !== null) await done([seen]);
  };
  /** 變更：採用勾選的，其他略過 */
  const pickChanges = async (take: ReadonlySet<string>) => {
    const ready: Pass[] = [];
    for (const r of changes) {
      const keep = (op: "add" | "remove") => r.change![op].map((x, k) => ({ ...x, keep: take.has(rowKey({ id: r.id, op, at: k })) }));
      const change = { add: keep("add"), remove: keep("remove") };
      const some = [...change.add, ...change.remove].some((x) => x.keep);
      const seen = await decide(r, some ? { choice: "send", change } : { choice: "drop" });
      if (seen === null) return;
      ready.push(seen);
    }
    setFlipped(new Set());
    await done(ready);
  };
  const sends = notes.filter((x) => x.choice === "send").length + rows.filter((r) => r.keep && changes.some((x) => x.id === r.id && x.choice === "send")).length;
  const decided = now.filter((x) => x.choice !== null);
  const submit = async (ready: readonly Pass[]) => {
    const ok = await act.run(() => call("/api/reviews/submit", { method: "POST", body: { items: ready.map((x) => ({ id: x.id, updated_ms: x.updated_ms })) } }));
    reload();
    if (ok) onClose();
  };
  const first = items[0]!;
  const v = useApi<GitLabOverview>(itemPath({ kind: first.kind, project: first.project_id, iid: first.iid }, "overview"));
  /** 點了到對話的連結：視窗讓開；有沒存的修改時先問 */
  const follow = (e: MouseEvent) => {
    const a = (e.target as Element).closest("a");
    if (!a?.getAttribute("href")?.startsWith("#") || e.metaKey || e.ctrlKey || e.shiftKey) return;
    if (draft?.edited) e.preventDefault();
    leave.close();
  };
  return (
    <>
      <Dialog open title="審核" onClose={leave.close} wide focus=".dialog-f .pri">
        <div className="dialog-b rv" onClick={follow}>
          <div ref={top}>
            <Head c={c ?? items[items.length - 1]!} v={v} />
          </div>
          {i >= 0 && steps.length > 1 && (
            <p className="rv-meta dim" role="status">
              第 {i + 1} 項，共 {steps.length} 項
            </p>
          )}
          <InlineError error={act.error} />
          {!c && !inChanges && <Summary items={now} onPick={(x) => setAt(isChange(x) ? CHANGES : x.id)} />}
          {inChanges && (
            <Changes
              rows={rows}
              changes={changes}
              on={on}
              v={v}
              notes={changes.flatMap((x) => (x.note === null ? [] : [x.note]))}
              busy={act.busy}
              onToggle={(x) => {
                const next = new Set(flipped);
                if (!next.delete(rowKey(x))) next.add(rowKey(x));
                setFlipped(next);
              }}
            />
          )}
          {c && (
            <>
              <Description key={`d${c.id}`} c={c} v={v} />
              <One key={c.id} c={c} v={v} />
              <h3 className="rv-h">要送出的留言</h3>
              {text === null ? (
                <Markdown className="rv-body" source={c.body} project={c.path} />
              ) : (
                <>
                  <textarea className="mono reply-edit" aria-label="留言內容" rows={12} value={text} spellCheck={false} autoFocus onChange={(e) => setText(e.target.value)} />
                  <InlineError error={draft?.error ?? null} />
                </>
              )}
              <Reasons key={`r${c.id}`} c={c} />
            </>
          )}
        </div>
        <div className="dialog-f">
          {c && text !== null ? (
            <>
              <span className="sp" />
              <Btn onClick={() => setText(null)}>取消</Btn>
              <Btn
                primary
                busy={act.busy}
                disabled={draft?.error !== null}
                onClick={() => {
                  if (!draft?.edited) return setText(null);
                  void decide(c, { choice: c.choice, body: draft.text }).then((ok) => ok !== null && setText(null));
                }}
              >
                儲存
              </Btn>
            </>
          ) : (
            <>
              {(i < 0 || i > 0) && <Btn onClick={() => setAt(steps[i < 0 ? steps.length - 1 : i - 1]!)}>上一項</Btn>}
              <span className="sp" />
              {c && (
                <>
                  <Btn disabled={act.busy} aria-pressed={c.choice === "drop"} onClick={() => void pick("drop")}>
                    略過
                  </Btn>
                  <Btn disabled={act.busy} onClick={() => setText(c.body)}>
                    編輯
                  </Btn>
                  <Btn primary busy={act.busy} onClick={() => void pick("send")}>
                    {steps.length === 1 ? "送出" : "採用"}
                  </Btn>
                </>
              )}
              {inChanges && (
                <>
                  <Btn disabled={act.busy} onClick={() => void pickChanges(new Set())}>
                    全部略過
                  </Btn>
                  <Btn primary busy={act.busy} disabled={on.size === 0} onClick={() => void pickChanges(on)}>
                    {steps.length === 1 ? "送出" : "採用"} {on.size} 項
                  </Btn>
                </>
              )}
              {i < 0 && (
                <Btn primary busy={act.busy} disabled={decided.length === 0} onClick={() => void submit(decided)}>
                  {sends > 0 || decided.length === 0 ? `送出 ${sends} 項` : "全部略過"}
                </Btn>
              )}
            </>
          )}
        </div>
      </Dialog>
      {leave.ask}
    </>
  );
}

/** 送出的變更；略過的項目劃掉 */
function DoneChange({ c }: { c: Review }) {
  return (
    <ul className="rv-ch-done">
      {changeRows([c]).map((r) => (
        <li key={rowKey(r)}>
          {r.keep ? (
            <>
              {r.op === "add" ? "加上" : "移除"} {r.name}
            </>
          ) : (
            <span className="dim">
              略過：{r.op === "add" ? "加上" : "移除"} {r.name}
            </span>
          )}
        </li>
      ))}
    </ul>
  );
}

/** 處理完的內容 (只能看) */
function Done({ items, onClose }: { items: Review[]; onClose: () => void }) {
  return (
    <Dialog open title={doneText(items)} onClose={onClose} wide>
      <div className="dialog-b rv">
        <div className="rv-meta dim"><RefText value={itemName(items[0]!)} /></div>
        {items.map((c) => (
          <section key={c.id} className={c.state === "dropped" ? "rv-done off" : "rv-done"}>
            <p className="rv-meta">
              <Dot tone={c.state === "sent" ? "ok" : c.state === "dropped" ? "off" : "run"}>{c.state === "sent" ? "已送出" : c.state === "dropped" ? "略過" : "送出中"}</Dot>
              <span className="dim">{place(c)}</span>
            </p>
            {isChange(c) ? <DoneChange c={c} /> : <Markdown className="rv-body" source={c.body} project={c.path} />}
          </section>
        ))}
      </div>
    </Dialog>
  );
}

/** 掛在 Shell：任何頁面都能打開 */
export function ReviewModal() {
  const { list } = useReviews();
  const opened = useOpened();
  const close = () => openReview(null);
  const items = opened === null ? [] : opened.done ? (list ?? []).filter((c) => opened.done.includes(c.id) && groupKey(c) === opened.key) : (openGroups(list).find((g) => g.key === opened.key)?.items ?? []);
  // 在別的分頁處理完了
  const gone = opened !== null && list !== null && items.length === 0;
  useEffect(() => {
    if (gone) close();
  }, [gone]);
  if (opened === null || items.length === 0) return null;
  return <ItemScope of={items[0]}>{opened.done ? <Done key={opened.key} items={items} onClose={close} /> : <Body key={opened.key} items={items} onClose={close} />}</ItemScope>;
}

/** 對話中列出的項數 (其餘以「還有 N 項」帶過) */
const SHOWN = 3;

/** 待辦頁的卡片：MR、Issue 的標題與寫它的對話 */
function Listed({ c, work }: { c: Review; work: string | null }) {
  const v = useApi<GitLabOverview>(itemPath({ kind: c.kind, project: c.project_id, iid: c.iid }, "overview"));
  return (
    <>
      <Title c={c} v={v} />
      <Where c={c}>{work === WORKING && ` · ${work}`}</Where>
    </>
  );
}

/** 等你審核的留言與變更：一個 MR、Issue 一張；`listed`：在待辦頁；`work`：對話還在不在做 */
export function ReviewCard({ group, listed = false, work = null }: { group: ReviewGroup; listed?: boolean; work?: string | null }) {
  const { items } = group;
  const name = itemName(items[0]!);
  const shown = items.slice(0, items.length === SHOWN + 1 ? SHOWN + 1 : SHOWN);
  const rest = items.filter((c) => c.note !== null && !shown.includes(c));
  return (
    <section className="rv-card" aria-label={`審核 ${name}`}>
      <div className="rv-card-h">
        <div className="rv-card-t">
          <strong>
            {name}：{amount(items)}
          </strong>
          {listed && <Listed c={items[items.length - 1]!} work={work} />}
        </div>
        <Btn primary className="sm" onClick={() => openReview({ key: group.key })}>
          {items.some((c) => c.choice !== null) ? "繼續審核" : "審核"}
        </Btn>
      </div>
      <ul>
          {[...shown, ...rest].map((c) => (
            <li key={c.id}>
              {line(c)} <span className="dim">{place(c)}</span>
              {c.note !== null && <span className="c-bad">沒有送出：{errorText(c.note) ?? clean(c.note)}</span>}
            </li>
          ))}
          {items.length > shown.length + rest.length && <li className="dim">還有 {items.length - shown.length - rest.length} 項</li>}
      </ul>
    </section>
  );
}

/** 對話中處理完的一行 */
export function ReviewDone({ items }: { items: Review[] }) {
  return (
    <p className="rv-line">
      <Icon name={items.some((c) => c.state !== "dropped") ? "check" : "x"} size={14} />
      <span>
        {doneText(items)} <span className="dim">{itemName(items[0]!)}</span>
      </span>
      <button type="button" className="linkbtn" onClick={() => openReview({ key: groupKey(items[0]!), done: items.map((c) => c.id) })}>
        查看
      </button>
    </p>
  );
}
