// 轉送在這台電腦的位址：這台電腦的轉送用它的主機 port；其他主機的由這台電腦另開一個 port (docs/hosts.md)，可以自己選

import { useState, type FormEvent } from "react";
import { api, ApiError } from "../api/client";
import type { ForwardView } from "../api/types";
import { forwardAt, httpsUrl } from "../lib/forwards";
import { errorText } from "../lib/coreText";
import { HERE, ReadOnlyScope, useHost } from "../lib/hosts";
import { checkHostPort } from "../lib/validate";
import { Btn, Dialog, Field, Tip } from "./ui";

/** `web`：網頁用連結，其他 (資料庫) 只列位址 */
export function ForwardAt({ f, web = false, onChanged }: { f: ForwardView; web?: boolean; onChanged?: () => void }) {
  const host = useHost();
  const [asking, setAsking] = useState(false);
  const at = forwardAt(f, host);
  const url = f.https ? httpsUrl(f.https, at) : `${web ? "http://" : ""}127.0.0.1:${at}`;
  return (
    <span className="fwd-at">
      {at !== null ? (
        web ? (
          <a className="mono" href={url} target="_blank" rel="noopener noreferrer">
            {url}
          </a>
        ) : (
          <span className="mono">{url}</span>
        )
      ) : f.local_error ? (
        <>
          <span className="chip warn">{HERE} 開不了</span>
          <Tip text={`${errorText(f.local_error) ?? f.local_error}${f.https ? "。\nHTTPS 轉送在兩台要用同一個 port：把其中一台的 web.dev_port 改成別的。" : ""}`} />
        </>
      ) : (
        <span className="dim">{f.active ? "開啟中…" : "—"}</span>
      )}
      {host !== null && !f.https && onChanged && (at !== null || f.local_error) && (
        <button type="button" className="linkish" aria-label={`更換 ${f.port} 在 ${HERE} 的 port`} onClick={() => setAsking(true)}>
          更換
        </button>
      )}
      {asking && host !== null && (
        // 只改這台電腦的，設定頁唯讀時也可以
        <ReadOnlyScope on={false}>
          <PortDialog
            host={host}
            f={f}
            onClose={() => setAsking(false)}
            onSaved={() => {
              setAsking(false);
              onChanged?.();
            }}
          />
        </ReadOnlyScope>
      )}
    </span>
  );
}

function PortDialog({ host, f, onClose, onSaved }: { host: string; f: ForwardView; onClose: () => void; onSaved: () => void }) {
  const [port, setPort] = useState(f.local_port ? String(f.local_port) : "");
  const [err, setErr] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const save = async (e: FormEvent) => {
    e.preventDefault();
    const bad = port === "" ? null : checkHostPort(port);
    setErr(bad);
    if (bad || busy) return;
    setBusy(true);
    try {
      await api("/api/hosts/port", { method: "POST", body: { host, port: f.port, ...(port === "" ? {} : { local_port: Number(port) }) } });
      onSaved();
    } catch (x) {
      setErr(x instanceof ApiError ? (errorText(x.message) ?? x.message) : "請求失敗");
      setBusy(false);
    }
  };
  return (
    <Dialog open title={`${host} 的 ${f.port} 在 ${HERE} 用哪個 port`} onClose={onClose}>
      <form onSubmit={(e) => void save(e)} noValidate>
        <div className="dialog-b">
          <Field label={`${HERE} 的 port`} error={err ?? undefined}>
            <input name="local_port" className="mono" inputMode="numeric" value={port} placeholder="自動選" onChange={(e) => setPort(e.target.value)} autoFocus />
          </Field>
        </div>
        <div className="dialog-f">
          <Btn type="submit" primary busy={busy}>
            儲存
          </Btn>
          <Btn onClick={onClose}>取消</Btn>
        </div>
      </form>
    </Dialog>
  );
}
