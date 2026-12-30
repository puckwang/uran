// 只能在終端機改的設定：值旁邊的「編輯指引」，展開後依序是在哪台執行、指令、改了會怎樣。範本在 lib/terminal

import { useState } from "react";
import type { AccessView } from "../api/types";
import { HERE, HostScope, useHereName, useHost, useHosts, useLeader, type HostName } from "../lib/hosts";
import { withHome, type Guide } from "../lib/terminal";
import { clean } from "../lib/text";
import { useApi } from "../lib/useApi";
import { CopyButton, PlainBtn, Spinner } from "./ui";

/** 要執行的那台的指令；讀到它的資料目錄才顯示，免得指令改到另一份設定 */
function Steps({ steps, name }: { steps: Guide["steps"]; name: string }) {
  const { data, error } = useApi<AccessView>("/api/settings/access");
  if (data === null && error === null) return <Spinner />;
  return <StepList steps={steps} name={name} home={data === null ? undefined : data.home} />;
}

/** `home` 不知道時為 undefined */
function StepList({ steps, home, name }: { steps: Guide["steps"]; name: string; home: string | null | undefined }) {
  return (
    <>
      {steps.map((s) => {
        const run = withHome(s.run, home ?? null);
        return (
          <div key={s.run} className="term-step">
            <div className="hosts-cmd">
              <code>{clean(run)}</code>
              <CopyButton text={run} label="指令" />
            </div>
            {s.note && <span className="dim">{clean(s.note)}</span>}
          </div>
        );
      })}
      {home === undefined && <span className="dim">{name} 的資料目錄不是 ~/.uran 時，指令前面要加上 URAN_HOME=</span>}
    </>
  );
}

interface Props {
  guide: Guide;
  /** 每台自己的設定；false 時跟著別台的要到被跟著的那台改 */
  own?: boolean;
  /** 在這一台執行，不是畫面所屬的那台；字串寫成 `{ named }` 時是這裡讀不到的電腦 */
  on?: HostName | { named: string };
  label?: string;
}

export function TerminalOnly({ guide, own = true, on, label = "編輯指引" }: Props) {
  const [open, setOpen] = useState(false);
  const [scope, hosts, leader] = [useHost(), useHosts(), useLeader()];
  const follows = !own && (scope === null ? leader !== null : hosts.some((h) => h.name === scope && h.follow));
  // 這台跟著別台：那台不在這裡的主機清單
  const target = on !== undefined ? on : !follows ? scope : scope === null ? { named: leader || "被跟著的電腦" } : null;
  const here = useHereName();
  const far = target !== null && typeof target === "object";
  // null 為這台電腦：在其他主機的畫面指回來時是 manager
  const name = clean(far ? target.named : (target ?? (scope === null ? here : HERE)));
  return (
    <>
      <PlainBtn className="linkbtn" aria-expanded={open} onClick={() => setOpen(!open)}>
        {open ? "收合" : label}
      </PlainBtn>
      {open && (
        <div className="term">
          <p>
            在 <strong>{name}</strong> 的終端機執行{follows && `，${here} 會跟著改`}：
          </p>
          {far ? (
            <StepList steps={guide.steps} name={name} home={undefined} />
          ) : (
            <HostScope host={target}>
              <Steps steps={guide.steps} name={name} />
            </HostScope>
          )}
          <ul>
            {guide.effect.map((e) => (
              <li key={e}>{clean(e)}</li>
            ))}
          </ul>
        </div>
      )}
    </>
  );
}
