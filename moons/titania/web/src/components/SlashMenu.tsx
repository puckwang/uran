// 輸入框的 `/` 選單 (docs/web/chats.md「/ 指令」)：Agent 的 Skill、指令與存起來的流程。
// 焦點留在輸入框，上下鍵移動、Enter 或 Tab 選取、Esc 關閉。

import { useEffect, useId, useRef, useState, type KeyboardEvent, type ReactNode } from "react";
import type { FlowBrief, SlashCommand, SlashCommands } from "../api/types";
import { query } from "../lib/format";
import { commandOf, flowChoices } from "../lib/flows";
import { commandChoices, insertSlash, mayName, slashParts, typingSlash } from "../lib/slash";
import { clean } from "../lib/text";
import { useApi } from "../lib/useApi";
import { Icon, type IconName } from "./Icon";

interface Choice {
  key: string;
  icon: IconName;
  name: string;
  /** 參數或步數 */
  hint: string;
  about: string;
  /** 選了之後輸入框的內容與游標 */
  text: string;
  caret: number;
}

/**
 * 輸入框的選單：鍵盤操作與目前的項目；沒有可選的時 `list` 為 null。
 * `typed`：名稱已經打完，Enter 直接送出 (`moved`：用上下鍵選過)
 */
export function useTextMenu<T extends { key: string }>(text: string, choices: readonly T[], o: { label: string; pick: (c: T) => void; row: (c: T) => ReactNode; typed?: (c: T, moved: boolean) => boolean }) {
  const id = useId();
  const [at, setAt] = useState(0);
  const [closed, setClosed] = useState<string | null>(null);
  const box = useRef<HTMLUListElement>(null);
  const [moved, setMoved] = useState(false);
  useEffect(() => (setAt(0), setMoved(false)), [text]);
  const open = choices.length > 0 && closed !== text;
  const active = Math.min(at, choices.length - 1);
  useEffect(() => {
    // 新版瀏覽器會回傳 Promise，不能當成 effect 的清除函式
    void box.current?.children[active]?.scrollIntoView({ block: "nearest" });
  }, [active, open]);
  const onKey = (e: KeyboardEvent): boolean => {
    if (!open || e.nativeEvent.isComposing || e.metaKey || e.ctrlKey) return false;
    const now = choices[active]!;
    if (e.key === "ArrowDown" || e.key === "ArrowUp") setMoved(true), setAt((active + (e.key === "ArrowDown" ? 1 : choices.length - 1)) % choices.length);
    else if (e.key === "Enter" && o.typed?.(now, moved)) return false;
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

/** 這個 Agent 的對話可以用的 Skill 與指令；`on`：需要時才讀 */
export function useCommands(agent: string, on: boolean): readonly SlashCommand[] {
  return useApi<SlashCommands>(agent !== "" && on ? `/api/chats/commands${query({ agent })}` : null).data?.commands ?? NONE;
}
const NONE: SlashCommand[] = [];

/** 輸入框的 `/`：任何位置都列出 Skill，開頭另有流程與指令；`marks` 標出會用到的 Skill。回傳的交給 Composer */
export function useSlashMenu(agent: string, text: string, flows: readonly FlowBrief[], onText: (t: string) => void) {
  const [at, setAt] = useState(text.length);
  const [want, setWant] = useState<{ at: number } | null>(null);
  // 只在剛打完字的位置列出：游標之後移到別的 `/名稱`，上下鍵仍是移動游標
  const [spot, setSpot] = useState({ text, at });
  if (spot.text !== text) setSpot({ text, at });
  else if (spot.at !== at && spot.at !== -1) setSpot({ text, at: -1 });
  const commands = useCommands(agent, typingSlash(text, at) !== null || mayName(text));
  const typing = spot.text === text && spot.at === at ? typingSlash(text, at, commands) : null;
  const start = typing?.from === 0;
  const choices: Choice[] = [
    ...flowChoices(text.trimStart(), flows).map((f): Choice => ({ key: `flow ${f.id}`, icon: "flow", name: clean(f.name), hint: `${f.steps} 步`, about: "", text: commandOf(f.name), caret: commandOf(f.name).length })),
    ...(typing === null ? [] : commandChoices(typing.word, start, commands)).map((c): Choice => {
      const next = insertSlash(text, typing!.from, at, c.name);
      return { key: c.name, icon: "wand", name: `/${clean(c.name)}`, hint: clean(c.hint ?? ""), about: clean(c.description ?? ""), text: next.text, caret: next.caret };
    }),
  ];
  const menu = useTextMenu(`${text}\n${typing?.from ?? -1}`, choices, {
    label: "流程與 Skill",
    pick: (c) => {
      onText(c.text);
      setAt(c.caret);
      setWant({ at: c.caret });
    },
    // 名稱已經打完
    // 其他位置只打了 `/`：沒選過就照常送出
    typed: (c, moved) => c.text === `${text} ` || (typing !== null && (c.key === typing.word || (!start && typing.word === "" && !moved))),
    row: (c) => (
      <>
        <Icon name={c.icon} size={14} />
        <span>{c.name}</span>
        {c.hint !== "" && <span className="dim fm-hint">{c.hint}</span>}
        {c.about !== "" && <span className="dim fm-about">{c.about}</span>}
      </>
    ),
  });
  const parts = slashParts(text, commands);
  return { menu, caret: { onMove: setAt, want }, marks: parts.some((p) => typeof p === "object") ? parts : undefined };
}
