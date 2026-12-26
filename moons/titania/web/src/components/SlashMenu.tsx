// 輸入框的 `/` 選單 (docs/web/chats.md「/ 指令」)：存起來的流程與 Agent 的 Skill、指令。
// 焦點留在輸入框，上下鍵移動、Enter 或 Tab 選取、Esc 關閉。

import { useEffect, useId, useRef, useState, type KeyboardEvent, type ReactNode } from "react";
import type { FlowBrief, SlashCommand } from "../api/types";
import { commandChoices } from "../lib/chat";
import { commandOf, flowChoices } from "../lib/flows";
import { clean } from "../lib/text";
import { Icon, type IconName } from "./Icon";

interface Choice {
  key: string;
  icon: IconName;
  name: string;
  /** 參數或步數 */
  hint: string;
  about: string;
  /** 選了之後輸入框的內容 */
  text: string;
}

/**
 * 輸入框的選單：鍵盤操作與目前的項目；沒有可選的時 `list` 為 null。
 * `typed`：名稱已經打完，Enter 直接送出
 */
export function useTextMenu<T extends { key: string }>(text: string, choices: readonly T[], o: { label: string; pick: (c: T) => void; row: (c: T) => ReactNode; typed?: (c: T) => boolean }) {
  const id = useId();
  const [at, setAt] = useState(0);
  const [closed, setClosed] = useState<string | null>(null);
  const box = useRef<HTMLUListElement>(null);
  useEffect(() => setAt(0), [text]);
  const open = choices.length > 0 && closed !== text;
  const active = Math.min(at, choices.length - 1);
  useEffect(() => {
    // 新版瀏覽器會回傳 Promise，不能當成 effect 的清除函式
    void box.current?.children[active]?.scrollIntoView({ block: "nearest" });
  }, [active, open]);
  const onKey = (e: KeyboardEvent): boolean => {
    if (!open || e.nativeEvent.isComposing || e.metaKey || e.ctrlKey) return false;
    const now = choices[active]!;
    if (e.key === "ArrowDown" || e.key === "ArrowUp") setAt((active + (e.key === "ArrowDown" ? 1 : choices.length - 1)) % choices.length);
    else if (e.key === "Enter" && o.typed?.(now)) return false;
    else if ((e.key === "Enter" || e.key === "Tab") && !e.shiftKey) o.pick(now);
    else if (e.key === "Escape") setClosed(text);
    else return false;
    return true;
  };
  const list = open ? (
    <ul ref={box} id={id} role="listbox" className="fm" aria-label={o.label}>
      {choices.map((c, i) => (
        // 按下時不讓輸入框失去焦點
        <li key={c.key} id={`${id}-${i}`} role="option" aria-selected={i === active} onMouseDown={(e) => e.preventDefault()} onClick={() => o.pick(c)}>
          {o.row(c)}
        </li>
      ))}
    </ul>
  ) : null;
  return { list, onKey, aria: { "aria-controls": open ? id : undefined, "aria-activedescendant": open ? `${id}-${active}` : undefined } };
}

/** `/` 選單：流程、Skill 與指令 */
export function useSlashMenu(text: string, flows: readonly FlowBrief[], commands: readonly SlashCommand[], onText: (t: string) => void) {
  const choices: Choice[] = [
    ...flowChoices(text, flows).map((f): Choice => ({ key: `flow ${f.id}`, icon: "flow", name: clean(f.name), hint: `${f.steps} 步`, about: "", text: commandOf(f.name) })),
    ...commandChoices(text, commands).map((c): Choice => ({ key: c.name, icon: "wand", name: `/${clean(c.name)}`, hint: clean(c.hint ?? ""), about: clean(c.description ?? ""), text: `/${c.name} ` })),
  ];
  return useTextMenu(text, choices, {
    label: "流程與 Skill",
    pick: (c) => onText(c.text),
    typed: (c) => c.text === `${text} `,
    row: (c) => (
      <>
        <Icon name={c.icon} size={14} />
        <span>{c.name}</span>
        {c.hint !== "" && <span className="dim fm-hint">{c.hint}</span>}
        {c.about !== "" && <span className="dim fm-about">{c.about}</span>}
      </>
    ),
  });
}
