// 套件資料：授權、下載數、star、原始碼、漏洞 (lib/packageInfo)。決定要不要允許套件時顯示。

import { useHostApi } from "../lib/hosts";
import { useCallback, useEffect, useState } from "react";
import { ApiError } from "../api/client";
import type { PackageInfo as Info } from "../api/types";
import { Warnings } from "./ApprovalSummary";
import { errorText } from "../lib/coreText";
import { packageFacts } from "../lib/packageInfo";
import { packagePage } from "../lib/packages";
import { clean } from "../lib/text";

type State = { info: Info } | { error: string } | null;

/** 查過的結果：切換頁面、展開收合時不重查 */
const CACHE_MS = 10 * 60_000;
const cache = new Map<string, { at: number; info: Info }>();

const reason = (e: unknown) => (e instanceof ApiError ? (errorText(e.message) ?? e.message) : "請求失敗");

/** 不是單一套件 (萬用字元) 時沒有資料可查 */
export function PackageInfo({ eco, name }: { eco: string; name: string }) {
  return packagePage(eco, name) === null ? null : <Loaded eco={eco} name={name} />;
}

function Loaded({ eco, name }: { eco: string; name: string }) {
  const api = useHostApi();
  const [state, setState] = useState<State>(null);
  const load = useCallback(() => {
    let gone = false;
    const key = `${eco} ${name}`;
    const old = cache.get(key);
    if (old !== undefined && Date.now() - old.at < CACHE_MS) {
      setState({ info: old.info });
      return undefined;
    }
    setState(null);
    api<Info>("/api/packages/info", { method: "POST", body: { ecosystem: eco, name } })
      .then((info) => {
        if (info.unchecked === null) cache.set(key, { at: Date.now(), info });
        if (!gone) setState({ info });
      })
      .catch((e: unknown) => !gone && setState({ error: reason(e) }));
    return () => {
      gone = true;
    };
  }, [eco, name]);
  useEffect(load, [load]);
  if (state === null) return <p className="dim pk-info" role="status">正在查套件資料…</p>;
  if ("error" in state) {
    return (
      <p className="dim pk-info" role="status">
        查不到套件資料：{clean(state.error)}{" "}
        <button type="button" className="linkbtn" onClick={() => void load()}>
          重試
        </button>
      </p>
    );
  }
  const f = packageFacts(state.info);
  return (
    <div className="pk-info" role="group" aria-label="套件資料">
      <Warnings list={f.warnings} />
      <dl className="ap-fields">
        {f.fields.map((x) => (
          <div key={x.label} className={x.value.includes("\n") ? "ap-field-l" : undefined}>
            <dt>{x.label}</dt>
            <dd>{clean(x.value)}</dd>
          </div>
        ))}
        {f.repo !== null && (
          <div>
            <dt>原始碼</dt>
            <dd>
              <a href={f.repo.url} target="_blank" rel="noopener noreferrer">
                {f.repo.name}
              </a>
              {!f.repo.verified && <span className="dim"> (套件作者自己填的)</span>}
            </dd>
          </div>
        )}
      </dl>
    </div>
  );
}
