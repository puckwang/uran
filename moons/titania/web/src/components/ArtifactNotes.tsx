// 看 Artifact 時，輸入框上方的選項與留言 (docs/web/artifacts.md「留言」)；和輸入的文字一次送出

import type { ArtifactView } from "../api/types";
import { AGAIN, type ArtifactDraft, type Note } from "../lib/artifactDraft";
import { clean } from "../lib/text";
import { Icon } from "./Icon";

export function ArtifactNotes({ a, version, draft, onChoice, onShow, onRemove }: { a: ArtifactView; version: number; draft: ArtifactDraft; onChoice: (c: string | null | undefined) => void; onShow: (n: Note) => void; onRemove: (n: Note) => void }) {
  const choices = [...a.options.map((o) => ({ value: o as string | null, label: clean(o) })), ...(a.options.length > 0 ? [{ value: null, label: AGAIN }] : [])];
  if (choices.length === 0 && draft.notes.length === 0) return null;
  return (
    <div className="ar-say">
      {choices.length > 0 && (
        <div className="ar-opts" role="group" aria-label="選一個">
          {choices.map((c) => {
            const on = draft.choice === c.value;
            return (
              // 再按一次取消
              <button key={c.label + String(c.value === null)} type="button" className={on ? "ar-opt on" : "ar-opt"} aria-pressed={on} onClick={() => onChoice(on ? undefined : c.value)}>
                {on && <Icon name="check" size={14} />}
                {c.label}
                {c.value !== null && c.value === a.recommended && <span className="tag">推薦</span>}
                {!a.waiting && a.answer !== null && c.value === a.answer && <span className="tag">上次選的</span>}
              </button>
            );
          })}
        </div>
      )}
      {draft.notes.length > 0 && (
        <ol className="ar-notes" aria-label="還沒送出的留言">
          {draft.notes.map((n, i) => (
            <li key={n.key}>
              <button type="button" className="ar-note-b" title="在頁面上看這個位置" onClick={() => onShow(n)}>
                <span className="ar-n">{i + 1}</span>
                <span className="ar-note-t">
                  <span>{n.text}</span>
                  <span className="dim">
                    {n.label}
                    {n.version !== version && ` (第 ${n.version} 版)`}
                  </span>
                </span>
              </button>
              <button type="button" className="icon-btn sm" aria-label={`刪除第 ${i + 1} 則留言`} title="刪除" onClick={() => onRemove(n)}>
                <Icon name="x" size={14} />
              </button>
            </li>
          ))}
        </ol>
      )}
    </div>
  );
}
