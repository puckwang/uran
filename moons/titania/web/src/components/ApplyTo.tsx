// Secret 與金鑰的「同步至」：在 manager 選要套用的主機；清單中標出哪台還沒有值。

import type { Item, Target } from "../lib/applyTo";
import { useTargets } from "../lib/applyTo";
import { useHosts } from "../lib/hosts";
import { downTip, useHostTick } from "../lib/hostStatus";
import { hashOn } from "../lib/router";
import { InfoTip, Tip } from "./ui";

const HELP = "只在這次儲存時送過去，之後改值要再勾選一次。\n值以 SSH 送到選的主機，存在它的硬碟，之後讀不回來。\nmanager 連不上時，選的主機照樣能用。";
const plainHelp = (host: string) => `${host} 的 Secret 以明文存在硬碟。要加密，在 manager 的終端機執行：\nuran encrypt on --host ${host}`;

/** 那台連不上的原因 */
export function useDownTip(): (host: string) => string {
  const hosts = useHosts();
  const now = useHostTick(hosts);
  return (name) => {
    const h = hosts.find((x) => x.name === name);
    return (h && downTip(h, now)) ?? "連不上";
  };
}

export const PlainNote = ({ host, id = host }: { host: string; id?: string }) => (
  <span className="dim">
    沒有加密存放 <InfoTip id={`apply-plain-${id}`} text={plainHelp(host)} label={`${host} 沒有加密的說明`} />
  </span>
);

export function ApplyTo({ targets, picked, toggle, disabled }: { targets: readonly Target[]; picked: readonly string[]; toggle: (host: string) => void; disabled?: boolean }) {
  const why = useDownTip();
  if (targets.length === 0) return null;
  const help = <InfoTip id="apply-to-help" text={HELP} label="同步至的說明" />;
  const list = (
    <div className="sf-list">
      {targets.map((t) => (
        <span key={t.host} className="ap-row">
          <label className="check">
            <input type="checkbox" checked={picked.includes(t.host)} disabled={disabled || t.down} onChange={() => toggle(t.host)} />
            {t.host}
          </label>
          {t.down ? <Tip tone="bad" text={why(t.host)} /> : t.lacks && <span className="c-warn">還沒有值</span>}
          {t.plain && <PlainNote host={t.host} />}
        </span>
      ))}
    </div>
  );
  return (
    <fieldset className="sf-keys" aria-label="同步至">
      <legend className="field-l">
        同步至
        {help}
      </legend>
      {list}
    </fieldset>
  );
}

/** 清單中的一筆：還沒有值的主機，連到那台填 */
export function LackedBy({ item, to }: { item: Item; to: string }) {
  const lack = useTargets(item).filter((t) => t.lacks);
  if (lack.length === 0) return null;
  return (
    <span className="ap-lack c-warn">
      還沒有值：
      {lack.map((t, i) => (
        <span key={t.host}>
          {i > 0 && "、"}
          <a href={hashOn(t.host, to)}>{t.host}</a>
        </span>
      ))}
    </span>
  );
}
