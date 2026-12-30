// 設定的「備庫」與待辦的「選一台的資料庫」(docs/hosts.md「資料庫」)

import { useState } from "react";
import type { DbAction, DbNodeView, DbPairView } from "../api/types";
import { api } from "../api/client";
import { errorText } from "../lib/coreText";
import { dbFacts, useDbPair } from "../lib/dbPair";
import { formatMs } from "../lib/format";
import { useHereName, useCanConfigure } from "../lib/hosts";
import { clean } from "../lib/text";
import { formatBytes } from "../lib/usage";
import { useAction } from "../lib/useApi";
import { Btn, Confirm, Dot, InfoTip, MessageBar, Tip, type Fact } from "./ui";

const HELP = "備庫即時複製主庫，兩台的 Agent 用同一份資料。\n連不上主庫時，備庫的主機只能讀；要寫就先把備庫升為主庫。\n設為備庫會換掉它現在的資料，換掉前先備份。";
const CHOOSE_HELP = "斷線時兩台都寫過，無法自動合併。\n沒留下的那份會先備份，再換成留下的。";

interface Ask {
  action: DbAction;
  host: string | null;
  title: string;
  message: string;
  confirm: string;
  facts?: Fact[];
  danger?: boolean;
}

const nameOf = (v: DbPairView): string => clean(v.peer ?? "") || "另一台";

/** 換掉資料的確認：寫出會不見的是哪一份 */
function keepAsk(v: DbPairView, here: boolean, me: string): Ask {
  const [kept, gone, lost] = here ? [me, nameOf(v), v.there] : [nameOf(v), me, v.here];
  return {
    action: here ? "keep_here" : "keep_there",
    host: v.peer || null,
    title: `留下${pad(kept)}的資料`,
    message: `${pad(gone).trimStart()}的資料會換成${pad(kept)}的。`,
    confirm: `留下${pad(kept)}的`,
    facts: [
      ["換掉的", lost ? dbFacts(lost) : "—"],
      ["備份", "換掉前先存一份，可以用 uran db restore 還原"],
    ],
    danger: true,
  };
}

/** 英文的主機名稱與中文之間空一格 */
const pad = (name: string): string => (/^[\x21-\x7e]/.test(name) ? ` ${name} ` : name);

function useDo(reload: () => void) {
  const act = useAction();
  const [ask, setAsk] = useState<Ask | null>(null);
  const run = (a: Ask) => void act.run(() => api("/api/db/pair/act", { method: "POST", body: { action: a.action, host: a.host } }), "已送出，狀況會顯示在這裡").then(reload);
  const dialog = (
    <Confirm
      title={ask?.title ?? ""}
      message={ask?.message ?? null}
      facts={ask?.facts}
      confirmLabel={ask?.confirm ?? ""}
      danger={ask?.danger}
      onCancel={() => setAsk(null)}
      onConfirm={() => {
        const a = ask;
        setAsk(null);
        if (a) run(a);
      }}
    />
  );
  return { act, setAsk, dialog };
}

const Written = ({ n }: { n: DbNodeView }) => <span title={n.last_write === null ? undefined : formatMs(n.last_write)}>{dbFacts(n)}</span>;

function State({ v, me }: { v: DbPairView; me: string }) {
  switch (v.state) {
    case "ok":
      return v.problem ? null : v.lag === null ? <Dot tone="run">等備庫接上</Dot> : v.lag < 1024 * 1024 ? <Dot tone="ok">備庫是最新的</Dot> : <Dot tone="run">備庫還差 {formatBytes(v.lag)}</Dot>;
    case "copying":
      return <Dot tone="run">正在複製整份，完成前備庫的主機沒有資料庫可用</Dot>;
    case "working":
      return <Dot tone="run">切換中</Dot>;
    case "choose":
      return <Dot tone="warn">斷線時兩台都寫過，選一台的資料留下</Dot>;
    case "offline":
      return <Dot tone="warn">{v.here.primary ? `${nameOf(v)} 沒有連上，連上後自動補齊` : `連不上 ${nameOf(v)}，${me} 的 Agent 只能讀`}</Dot>;
    default:
      return null;
  }
}

const Problem = ({ text }: { text: string }) => <p className="c-bad db-problem">{errorText(text) ?? clean(text)}</p>;

/** 「設定 → 資料庫」：沒有加入主機、也沒有配對時不顯示 */
export function DbPairCard() {
  const pair = useDbPair();
  const can = useCanConfigure();
  const me = useHereName();
  const { act, setAsk, dialog } = useDo(pair.reload);
  const v = pair.data;
  if (!v || (v.state === "single" && v.hosts.length === 0)) return null;
  const peer = nameOf(v);
  const host = v.peer || null;
  const row = (name: string, n: DbNodeView, here: boolean) => (
    <li key={name}>
      <span className="db-host">{name}</span>
      <Dot tone={n.copying ? "run" : n.primary ? "ok" : "off"}>{n.copying ? "複製中" : n.primary ? "主庫" : "備庫"}</Dot>
      {!n.copying && <Written n={n} />}
      <span className="sp" />
      {v.state === "choose" && v.decides && (
        <Btn className="sm" disabled={act.busy} onClick={() => setAsk(keepAsk(v, here, me))}>
          留下{pad(name)}的
        </Btn>
      )}
      {v.state === "ok" && v.decides && !n.primary && v.lag !== null && (
        <Btn
          className="sm"
          disabled={act.busy}
          onClick={() =>
            setAsk({
              action: here ? "switch_here" : "switch_there",
              host,
              title: "換主庫",
              message: `主庫換到${pad(name)}，不會遺失資料。Agent 的資料庫連線會斷幾秒。`,
              confirm: "換主庫",
            })
          }
        >
          換成主庫
        </Btn>
      )}
      {v.state === "offline" && here && !n.primary && !n.copying && (
        <Btn
          className="sm"
          disabled={act.busy}
          onClick={() =>
            setAsk({
              action: "promote",
              host,
              title: "升為主庫",
              message: `${me} 會開始寫自己的資料。${peer} 還沒送過來的不在裡面；如果兩台都寫了，連上後要選一台的留下。`,
              confirm: "升為主庫",
              danger: true,
            })
          }
        >
          升為主庫
        </Btn>
      )}
    </li>
  );
  return (
    <section className="fcard db-pair" aria-label="備庫">
      <h3>
        備庫
        <InfoTip id="db-pair-help" text={HELP} />
      </h3>
      <MessageBar error={act.error ?? pair.error} notice={act.notice} onClose={act.error ? () => act.setError(null) : undefined} />
      {v.problem && <Problem text={v.problem} />}
      <ul>
        {v.state !== "single" && (
          <>
            <li>
              <State v={v} me={me} />
              <span className="sp" />
              {(v.decides || v.state === "offline") && (
                <Btn
                  className="sm"
                  disabled={act.busy}
                  onClick={() =>
                    setAsk({
                      action: "stop",
                      host,
                      title: "停止複製",
                      message: "兩台各自留著現在的資料，之後不再互相複製。",
                      confirm: "停止複製",
                      danger: true,
                    })
                  }
                >
                  停止複製
                </Btn>
              )}
            </li>
            {row(me, v.here, true)}
            {v.there && row(peer, v.there, false)}
          </>
        )}
        {v.hosts.map((h) => {
          const why = h.problem && (errorText(h.problem) ?? clean(h.problem));
          return (
            <li key={h.name}>
              <span className="db-host">{h.name}</span>
              <span className="dim">{h.size === null ? "" : `現有 ${formatBytes(h.size)}`}</span>
              {why && <Tip text={why} />}
              <span className="sp" />
              <Btn
                className="sm"
                disabled={act.busy || !can || why !== null}
                aria-label={`把 ${h.name} 設為備庫`}
                onClick={() =>
                  setAsk({
                    action: "standby",
                    host: h.name,
                    title: `把 ${h.name} 設為備庫`,
                    message: `${h.name} 現在的資料會換成 ${me} 的。複製完成前，${h.name} 沒有資料庫可用。`,
                    confirm: "設為備庫",
                    facts: [
                      ["換掉的", h.size === null ? "—" : formatBytes(h.size)],
                      ["備份", "換掉前先存一份，兩台都有"],
                      ["密碼", `${me} 的資料庫密碼會送到 ${h.name}`],
                    ],
                    danger: true,
                  })
                }
              >
                設為備庫
              </Btn>
            </li>
          );
        })}
      </ul>
      {dialog}
    </section>
  );
}

/** 待辦：斷線時兩台都寫過 */
export function DbChooseCard({ v, reload }: { v: DbPairView; reload: () => void }) {
  const me = useHereName();
  const { act, setAsk, dialog } = useDo(reload);
  const sides: [string, DbNodeView | null, boolean][] = [
    [me, v.here, true],
    [nameOf(v), v.there, false],
  ];
  return (
    <section className="rv-card rs-card" aria-label="選一台的資料庫">
      <div className="rv-card-h">
        <strong>兩台的資料庫都寫過，留下哪一台的</strong>
        <InfoTip id="db-choose" text={CHOOSE_HELP} />
      </div>
      <ul>
        {sides.map(([name, n, here]) => (
          <li key={name}>
            <span className="rs-what">
              <strong>{name}</strong>
              {n && <Written n={n} />}
            </span>
            <Btn className="sm" disabled={act.busy} onClick={() => setAsk(keepAsk(v, here, me))}>
              留下{pad(name)}的
            </Btn>
          </li>
        ))}
      </ul>
      {v.problem && <Problem text={v.problem} />}
      <MessageBar error={act.error} notice={act.notice} onClose={act.error ? () => act.setError(null) : undefined} />
      {dialog}
    </section>
  );
}
