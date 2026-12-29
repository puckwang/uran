// 可暫停的清單 (網域、套件、SSH 登入、Agent 的 Secret、機密檔案) 共用的暫停與恢復：一次送出選取的，恢復前先確認。

import { useState } from "react";
import { useReadOnly } from "../lib/hosts";
import { partition, type Pausable } from "../lib/pausing";
import type { useAction } from "../lib/useApi";
import { Btn, Cmd, Confirm, Txt } from "./ui";

type Fact = NonNullable<Parameters<typeof Confirm>[0]["facts"]>[number];

export interface PauseText {
  /** 「2 個」後面的名稱，也是對話框的標題 (例如「網域」) */
  unit: string;
  /** 恢復後會怎樣 */
  resume: readonly Fact[];
  /** 暫停前要確認的影響；null：不用確認，直接暫停 */
  pause: (items: readonly Pausable[]) => Effect | null;
}

interface Effect {
  facts: readonly Fact[];
  notes?: readonly string[];
}

/** 中文後面接英文的名稱時空一格 (「2 個 Secret」) */
const join = (text: string, unit: string) => (/^[A-Za-z]/.test(unit) ? `${text} ${unit}` : text + unit);

/** `send` 一次送出整批，回傳要附在訊息後面的說明 */
export function usePausing<T extends Pausable>({ text, act, send, onDone, disabled = false }: { text: PauseText; act: ReturnType<typeof useAction>; send: (items: readonly T[], paused: boolean) => Promise<readonly string[]>; onDone: (ok: boolean) => void; disabled?: boolean }) {
  const locked = useReadOnly();
  /** 確認中的項目 (按下時的選取) */
  const [asking, setAsking] = useState<{ items: readonly T[]; paused: boolean } | null>(null);
  const off = disabled || locked || act.busy;

  const run = async (items: readonly T[], paused: boolean) => {
    const verb = paused ? "已暫停" : "已恢復";
    const ok = await act.run(async () => {
      const more = await send(items, paused);
      act.setNotice([items.length === 1 ? `${verb} ${items[0]!.label}` : join(`${verb} ${items.length} 個`, text.unit), ...more].join("；"));
    });
    // 失敗時清單可能在別處改過：也重新讀取
    onDone(ok);
  };
  const ask = (items: readonly T[], paused: boolean) => {
    if (items.length === 0) return;
    if (!paused || text.pause(items) !== null) setAsking({ items, paused });
    else void run(items, paused);
  };

  const verb = asking?.paused ? "暫停" : "恢復";
  const effect: Effect | null = asking === null ? null : asking.paused ? text.pause(asking.items) : { facts: text.resume };
  const dialog = (
    <Confirm
      message={asking === null ? null : asking.items.length === 1 ? `${verb} ${asking.items[0]!.label}？` : `${join(`${verb} ${asking.items.length} 個`, text.unit)}？`}
      title={join(verb, text.unit)}
      confirmLabel={verb}
      facts={[
        ...(asking !== null && asking.items.length > 1
          ? [
              [
                text.unit,
                <ul className="pause-list">
                  {asking.items.map((x) => (
                    <li key={x.label}>
                      <Txt className="mono" value={x.label} />
                    </li>
                  ))}
                </ul>,
              ] as Fact,
            ]
          : []),
        ...(effect?.facts ?? []),
      ]}
      notes={effect?.notes}
      onCancel={() => setAsking(null)}
      onConfirm={() => {
        const now = asking;
        setAsking(null);
        if (now) void run(now.items, now.paused);
      }}
    />
  );
  return { ask, off, dialog };
}

type Pausing<T extends Pausable> = Pick<ReturnType<typeof usePausing<T>>, "ask" | "off">;

/** 選取的一起暫停、恢復：混著選時各自只處理還沒暫停的、已暫停的 */
export function PauseCmds<T extends Pausable>({ pausing, picked, buttons = false }: { pausing: Pausing<T>; picked: readonly T[]; buttons?: boolean }) {
  const { active, paused } = partition(picked);
  if (buttons)
    return (
      <>
        <Btn disabled={pausing.off || active.length === 0} onClick={() => pausing.ask(active, true)}>
          暫停
        </Btn>
        <Btn disabled={pausing.off || paused.length === 0} onClick={() => pausing.ask(paused, false)}>
          恢復
        </Btn>
      </>
    );
  return (
    <>
      <Cmd icon="pause" label="暫停" disabled={pausing.off || active.length === 0} onClick={() => pausing.ask(active, true)} />
      <Cmd icon="play" label="恢復" disabled={pausing.off || paused.length === 0} onClick={() => pausing.ask(paused, false)} />
    </>
  );
}

/** 一列的暫停或恢復 */
export function PauseBtn<T extends Pausable>({ pausing, item }: { pausing: Pausing<T>; item: T }) {
  const verb = item.paused ? "恢復" : "暫停";
  return (
    <Btn className="sm" aria-label={`${verb} ${item.label}`} disabled={pausing.off} onClick={() => pausing.ask([item], !item.paused)}>
      {verb}
    </Btn>
  );
}

export const PauseState = ({ paused, on = "允許" }: { paused: boolean; on?: string }) => (paused ? <span className="c-warn">已暫停</span> : <span className="dim">{on}</span>);
