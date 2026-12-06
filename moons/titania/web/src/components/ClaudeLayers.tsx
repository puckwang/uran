// 「設定的層級」：CLAUDE.md 或 settings.json 由哪些層組成、目前編輯的是哪一層 (預設收合成一行)

import { useId, useState } from "react";
import { claudeLayers, layerSummary, type ClaudeFileKind, type ClaudeScope } from "../lib/claudeLayers";
import { clean } from "../lib/text";
import { Icon } from "./Icon";

export function ClaudeLayers({ file, scope, env, agent }: { file: ClaudeFileKind; scope: ClaudeScope; env?: string; agent?: string }) {
  const [open, setOpen] = useState(false);
  const id = useId();
  const l = claudeLayers(file, scope, { env: env === undefined ? undefined : clean(env), agent: agent === undefined ? undefined : clean(agent) });
  const title = file === "memory" ? "CLAUDE.md" : "settings.json";
  return (
    <div className={open ? "layers open" : "layers"} role="group" aria-label={`${title} 設定的層級`}>
      <div className="layers-h">
        <Icon name="list" size={14} />
        <span className="layers-s">
          設定的層級 · {layerSummary(l, scope)}
        </span>
        <button type="button" className="linkbtn" aria-expanded={open} aria-controls={id} onClick={() => setOpen((v) => !v)}>
          {open ? "收合" : "層級說明"}
        </button>
      </div>
      {open && (
        <div id={id} className="layers-b">
          <p className="layers-rule">
            {title} ({l.rule})
          </p>
          <ol className="layers-l">
            {l.layers.map((x, i) => {
              const on = x.id === l.current;
              return (
                <li key={x.id} className={on ? "on" : undefined} aria-current={on ? "true" : undefined}>
                  <span className="layers-n">{i + 1}</span>
                  <span className="layers-name">{x.name}</span>
                  <span className="layers-d">{x.detail}</span>
                  {on && <span className="chip run">目前編輯</span>}
                </li>
              );
            })}
          </ol>
        </div>
      )}
    </div>
  );
}
