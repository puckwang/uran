// 對話的背景工作 (docs/web/chats.md「背景工作」)：在跑什麼、`uran-bg` 的輸出、停止。沒有時不顯示。

import { useHostApi } from "../lib/hosts";
import { useLayoutEffect, useRef, useState } from "react";
import type { ChatJob, ChatJobLog, ChatJobs } from "../api/types";
import { errorText } from "../lib/coreText";
import { cleanBlock } from "../lib/chat";
import { lasted, query } from "../lib/format";
import { clean } from "../lib/text";
import { useAction, useApi } from "../lib/useApi";
import { Icon } from "./Icon";
import { Menu } from "./Menu";
import { Waiting } from "./Orbit";
import { POLL } from "./OverviewContext";
import { Btn, InlineError, MessageBar, Txt } from "./ui";

/** 先顯示幾行輸出，與按「更多輸出」之後 */
const LINES = [10, 500] as const;

/** 這段對話的背景工作；null 時不讀 */
export const useJobs = (chat: string | null) => useApi<ChatJobs>(chat === null ? null : `/api/chats/jobs${query({ id: chat })}`, { ...POLL, keep: true });

function JobList({ chat, list, onStopped }: { chat: string; list: ReturnType<typeof useJobs>; onStopped: (name: string) => void }) {
  const jobs = list.data?.jobs ?? [];
  const shared = jobs.filter((j) => j.name !== undefined).length;
  return (
    <>
      {/* 更新失敗時留著上次的清單：正在看的輸出不收起來 */}
      <InlineError error={list.error} onRetry={list.reload} />
      {jobs.map((j) => (
        <Job
          key={`${j.pid}.${j.start}`}
          chat={chat}
          job={j}
          open={shared === 1}
          onStopped={() => {
            onStopped(clean(j.name ?? j.command));
            list.reload();
          }}
        />
      ))}
    </>
  );
}

/** 對話頁側欄的「背景」分頁 */
export function JobsPanel({ chat, list }: { chat: string; list: ReturnType<typeof useJobs> }) {
  const { notice, setNotice } = useAction();
  return (
    <div className="cs-jobs">
      <MessageBar error={null} notice={notice} />
      <JobList chat={chat} list={list} onStopped={(name) => setNotice(`已停止 ${name}`)} />
      {list.data?.jobs.length === 0 && list.error === null && <p className="empty">沒有在執行的指令</p>}
    </div>
  );
}

/** 右分割的對話 (Thread、流程的步驟、大廳的過程)：標題列的按鈕 */
export function JobsMenu({ chat }: { chat: string }) {
  const list = useJobs(chat);
  const { notice, setNotice } = useAction();
  const jobs = list.data?.jobs ?? [];
  const failed = list.error !== null;
  const text = failed ? "背景 ?" : `背景 ${jobs.length}`;
  return (
    <>
      <MessageBar error={null} notice={notice} />
      {(failed || jobs.length > 0) && (
        <Menu
          panel
          label={failed ? "讀不到背景工作" : `${text}：在背景執行的指令`}
          title={failed ? "讀不到背景工作" : "在背景執行的指令"}
          buttonClass="ch-wakes ch-jobs"
          button={
            <>
              <Icon name="term" size={14} />
              {text}
            </>
          }
        >
          {() => <JobList chat={chat} list={list} onStopped={(name) => setNotice(`已停止 ${name}`)} />}
        </Menu>
      )}
    </>
  );
}

function Job({ chat, job, open, onStopped }: { chat: string; job: ChatJob; open: boolean; onStopped: () => void }) {
  const api = useHostApi();
  const act = useAction();
  const [log, setLog] = useState(open);
  const { name, pid, start } = job;
  const label = clean(name ?? job.command);
  const stop = () => void act.run(() => api("/api/chats/job-stop", { method: "POST", body: { id: chat, ...(name === undefined ? {} : { name }), pid, start } })).then((ok) => ok && onStopped());
  const command = (
    <code title={clean(job.command)}>
      <Txt value={job.command} />
    </code>
  );
  return (
    <div role="group" aria-label={label} className="ch-job">
      <div className="ch-job-h">
        <span className="ch-job-n">{name === undefined ? command : <Txt value={name} />}</span>
        {name !== undefined && (
          <span className="tag" title="這個 Agent 的每段對話都看得到">
            Agent 共用
          </span>
        )}
        <span className="dim num">{lasted(job.seconds)}</span>
        <Btn className="danger sm" aria-label={`停止 ${label}`} busy={act.busy} onClick={stop}>
          停止
        </Btn>
      </div>
      {act.error !== null && (
        <p role="alert" className="ch-job-c c-bad">
          {errorText(act.error) ?? clean(act.error)}
        </p>
      )}
      {name !== undefined && (
        <>
          <p className="ch-job-c">{command}</p>
          <button type="button" aria-expanded={log} aria-label={`${log ? "收起" : "顯示"}輸出：${label}`} className="linkbtn" onClick={() => setLog(!log)}>
            {log ? "收起輸出" : "顯示輸出"}
          </button>
          {log && <Output chat={chat} name={name} />}
        </>
      )}
    </div>
  );
}

function Output({ chat, name }: { chat: string; name: string }) {
  const [lines, setLines] = useState<number>(LINES[0]);
  const { data, error, reload } = useApi<ChatJobLog>(`/api/chats/job-log${query({ id: chat, name, lines })}`, { ...POLL, keep: true });
  const box = useRef<HTMLPreElement>(null);
  /** 使用者往上捲之後，更新時不再捲到最後 */
  const end = useRef(true);
  useLayoutEffect(() => {
    if (end.current && box.current) box.current.scrollTop = box.current.scrollHeight;
  }, [data?.text]);
  if (!data) return error !== null ? <InlineError error={error} onRetry={reload} /> : <Waiting text="讀取輸出中" small />;
  if (data.text === "") return <p className="ch-job-c">還沒有輸出</p>;
  return (
    <>
      <InlineError error={error} onRetry={reload} />
      <pre
        ref={box}
        className="ch-job-log"
        tabIndex={0}
        aria-label={`${clean(name)} 的輸出`}
        onScroll={(e) => {
          const el = e.currentTarget;
          end.current = el.scrollHeight - el.scrollTop - el.clientHeight < 24;
        }}
      >
        {cleanBlock(data.text)}
      </pre>
      {data.more && lines < LINES[1] && (
        <button type="button" className="linkbtn" onClick={() => setLines(LINES[1])}>
          更多輸出
        </button>
      )}
    </>
  );
}
