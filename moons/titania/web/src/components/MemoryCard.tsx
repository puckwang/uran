// 待辦的「記憶」：另一台的 Agent 改了什麼，收進這台或不收 (docs/hosts.md「記憶」)

import { useId, useState } from "react";
import type { MemoryFile, MemoryView } from "../api/types";
import { api } from "../api/client";
import { HERE, HostTag } from "../lib/hosts";
import { clashes, memoryKind, memoryName } from "../lib/memories";
import { clean } from "../lib/text";
import { useAction } from "../lib/useApi";
import { Btn, Dot, InfoTip, MessageBar } from "./ui";

/** 兩台都改了同一段：用哪一台的 */
function Pick({ name, host, theirs, onPick }: { name: string; host: string; theirs: boolean; onPick: (theirs: boolean) => void }) {
  const group = useId();
  return (
    <span className="mm-pick" role="radiogroup" aria-label={`${name} 用哪一台的`}>
      <span className="c-warn">兩台改了同一段，用</span>
      <label>
        <input type="radio" name={group} checked={!theirs} onChange={() => onPick(false)} />
        {HERE} 的
      </label>
      <label>
        <input type="radio" name={group} checked={theirs} onChange={() => onPick(true)} />
        {host} 的
      </label>
    </span>
  );
}

function File({ f, host, theirs, onPick }: { f: MemoryFile; host: string; theirs: boolean; onPick: (theirs: boolean) => void }) {
  const name = memoryName(f.name);
  return (
    <li>
      <div className="mm-file">
        <span className="dim">{memoryKind(f.kind)}</span>
        <strong>{name}</strong>
        {f.hidden > 0 && <Dot tone="warn">有 {f.hidden} 個看不見的字元，顯示為 �</Dot>}
        {f.long && <Dot tone="warn">超過 200 行或 25 KB，後面的 Agent 讀不到</Dot>}
        {clashes(f) && <Pick name={name} host={host} theirs={theirs} onPick={onPick} />}
      </div>
      {/* 可以捲動：鍵盤也要能進去 */}
      <pre className="pre gl-diff mm-diff" tabIndex={0} aria-label={`${name} 的差異`}>
        {f.hunks.map((h, i) => (
          <span key={i}>
            <span className="d-hunk">
              第 {h.line} 行{h.clash && " (兩台都改了)"}
              {"\n"}
            </span>
            {h.old.map((l, k) => (
              <span key={`o${k}`} className="d-del">
                - {clean(l)}
                {"\n"}
              </span>
            ))}
            {h.new.map((l, k) => (
              <span key={`n${k}`} className="d-add">
                + {clean(l)}
                {"\n"}
              </span>
            ))}
          </span>
        ))}
      </pre>
    </li>
  );
}

export function MemoryCard({ m, reload }: { m: MemoryView; reload: () => void }) {
  const act = useAction();
  const [theirs, setTheirs] = useState<readonly string[]>([]);
  const agent = clean(m.agent);
  const decide = (accept: boolean) =>
    void act
      .run(() => api("/api/memories/decide", { method: "POST", body: { from: m.from, agent: m.agent, digest: m.digest, accept, ...(accept && theirs.length > 0 ? { theirs } : {}) } }), accept ? `已收進 ${HERE} 的 ${agent}` : "沒有收下")
      .then(reload);
  const label = `${m.from} 的 ${agent} 改了記憶`;
  return (
    <section className="rv-card mm-card" aria-label={label}>
      <div className="rv-card-h">
        <strong>{agent} 改了記憶</strong>
        <HostTag host={m.from} always />
        <InfoTip id={`memory-${m.from}-${m.agent}`} text={`收下：寫進 ${HERE} 的 ${agent}，再送到其他主機。\n不收：${m.from} 留著自己的，再改過才會再問。`} />
        <span className="sp" />
        {m.waiting ? (
          <Dot tone="run">等 {agent} 做完這個回合再寫入</Dot>
        ) : (
          <>
            <Btn className="sm" disabled={act.busy} onClick={() => decide(false)}>
              不收
            </Btn>
            <Btn className="sm" disabled={act.busy || m.cut} onClick={() => decide(true)}>
              收下
            </Btn>
          </>
        )}
      </div>
      {m.cut && (
        <p>
          差異太長，沒有全部列出。在終端機看完再決定：<code>{`uran host memory ${m.from} ${agent}`}</code>
        </p>
      )}
      <ul>
        {m.files.map((f) => (
          <File key={f.name} f={f} host={m.from} theirs={theirs.includes(f.name)} onPick={(on) => setTheirs((l) => (on ? [...l.filter((n) => n !== f.name), f.name] : l.filter((n) => n !== f.name)))} />
        ))}
      </ul>
      <MessageBar error={act.error} notice={act.notice} onClose={act.error ? () => act.setError(null) : undefined} />
    </section>
  );
}
