// 輸入框的流程選單 (docs/web/flows.md)：輸入 `/` 時列出存起來的流程。焦點留在輸入框，上下鍵移動、Enter 或 Tab 選取、Esc 關閉。

import { useEffect, useId, useState, type KeyboardEvent } from "react";
import type { FlowBrief } from "../api/types";
import { commandOf, flowChoices } from "../lib/flows";
import { clean } from "../lib/text";
import { Icon } from "./Icon";

/** 選單的內容與鍵盤操作；沒有可選的時 `list` 為 null */
export function useFlowMenu(text: string, flows: readonly FlowBrief[], onText: (t: string) => void) {
  const id = useId();
  const choices = flowChoices(text, flows);
  const [at, setAt] = useState(0);
  const [closed, setClosed] = useState<string | null>(null);
  useEffect(() => setAt(0), [text]);
  const open = choices.length > 0 && closed !== text;
  const active = Math.min(at, choices.length - 1);
  const pick = (f: FlowBrief) => onText(commandOf(f.name));
  const onKey = (e: KeyboardEvent): boolean => {
    if (!open || e.nativeEvent.isComposing) return false;
    if (e.key === "ArrowDown" || e.key === "ArrowUp") setAt((active + (e.key === "ArrowDown" ? 1 : choices.length - 1)) % choices.length);
    else if ((e.key === "Enter" && !e.shiftKey) || (e.key === "Tab" && !e.shiftKey)) pick(choices[active]!);
    else if (e.key === "Escape") setClosed(text);
    else return false;
    return true;
  };
  const list = open ? (
    <ul id={id} role="listbox" className="fm" aria-label="流程">
      {choices.map((f, i) => (
        // 按下時不讓輸入框失去焦點
        <li key={f.id} id={`${id}-${i}`} role="option" aria-selected={i === active} onMouseDown={(e) => e.preventDefault()} onClick={() => pick(f)}>
          <Icon name="flow" size={14} />
          <span>{clean(f.name)}</span>
          <span className="dim">{f.steps} 步</span>
        </li>
      ))}
    </ul>
  ) : null;
  return { list, onKey, aria: { "aria-controls": open ? id : undefined, "aria-activedescendant": open ? `${id}-${active}` : undefined } };
}
