// Secret 與金鑰的「也寫進」：在 manager 選要套用的主機；清單中標出哪台還沒有值。

import type { Item, Target } from "../lib/applyTo";
import { useTargets } from "../lib/applyTo";
import { hashOn } from "../lib/router";
import { InfoTip } from "./ui";

const HELP = "值以 SSH 送到選的主機，存在那台，之後讀不回來。\nmanager 連不上時，那台照樣能用。";
const plainHelp = (host: string) => `那台的 Secret 以明文存在硬碟。要加密，在 manager 的終端機執行：\nuran encrypt on --host ${host}`;

export function ApplyTo({ targets, picked, toggle, disabled }: { targets: readonly Target[]; picked: readonly string[]; toggle: (host: string) => void; disabled?: boolean }) {
  if (targets.length === 0) return null;
  return (
    <fieldset className="sf-keys">
      <legend className="field-l">
        也寫進 <InfoTip id="apply-to-help" text={HELP} label="也寫進的說明" />
      </legend>
      <div className="sf-list">
        {targets.map((t) => (
          <span key={t.host} className="ap-row">
            <label className="check">
              <input type="checkbox" checked={picked.includes(t.host)} disabled={disabled || t.down} onChange={() => toggle(t.host)} />
              {t.host}
            </label>
            {t.down ? <span className="dim">連不上</span> : t.lacks && <span className="c-warn">還沒有值</span>}
            {t.plain && (
              <span className="dim">
                沒有加密存放 <InfoTip id={`apply-plain-${t.host}`} text={plainHelp(t.host)} label={`${t.host} 沒有加密的說明`} />
              </span>
            )}
          </span>
        ))}
      </div>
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
