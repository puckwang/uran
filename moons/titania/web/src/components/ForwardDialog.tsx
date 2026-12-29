// 轉送容器的 port (暫時或永久)：開啟的網址 (主機的 port，或勾選 HTTPS 後的名稱)、期間 (只有暫時)、風險

import { useState, type FormEvent } from "react";
import { ApiError } from "../api/client";
import type { ConfigView, ForwardStart, ListeningPort } from "../api/types";
import { errorText, isHostPortError, isHttpsNameError } from "../lib/coreText";
import { endAt } from "../lib/format";
import { FORWARD_MAX, forwardUrl, httpsUrl } from "../lib/forwards";
import { HERE, useHost } from "../lib/hosts";
import { useTick } from "../lib/stamp";
import { clean } from "../lib/text";
import { useApi } from "../lib/useApi";
import { checkHostPort, checkHttpsName, checkMinutes } from "../lib/validate";
import { Btn, Dialog, Field, InfoTip, InlineError, RiskNote, type Fact } from "./ui";

/** 「用 HTTPS 開啟」的說明 (ⓘ) */
const HTTPS_HELP = "用你取的名稱當網址，例如 https://app.localhost。\n沒勾時用 http://127.0.0.1 加上主機的 port。\n第一次使用要建置 HTTPS proxy，約需幾分鐘。\n瀏覽器說憑證不受信任時，先在終端機執行一次 uran web trust。";

export function ForwardDialog({
  port,
  permanent,
  name: initialName,
  hostPort,
  onClose,
  onSubmit,
}: {
  port: ListeningPort;
  permanent: boolean;
  /** 勾選 HTTPS 時先填的名稱 (空字串時要使用者輸入) */
  name: string;
  /** 主機的 port 的初始值 (空字串時要使用者輸入)；永久轉送固定同容器的 port */
  hostPort: string;
  onClose: () => void;
  /** 丟出錯誤時顯示在欄位下方，成功才關閉 */
  onSubmit: (body: ForwardStart, url: string) => Promise<void>;
}) {
  const where = useHost();
  const [https, setHttps] = useState(false);
  const [name, setName] = useState(initialName);
  const [minutes, setMinutes] = useState("30");
  const [host, setHost] = useState(permanent ? String(port.port) : hostPort);
  const [err, setErr] = useState<{ https?: string | null; minutes?: string | null; host?: string | null; form?: string | null }>({});
  const [busy, setBusy] = useState(false);
  const devPort = useApi<ConfigView>("/api/settings/config").data?.entries.find((x) => x.key === "web.dev_port")?.value;
  // 對話框一直開著時，結束的時刻跟著往後
  useTick(10_000);
  const minutesOk = checkMinutes(minutes, FORWARD_MAX) === null;
  /** 確認後開啟的網址；欄位還不合格時為 null */
  const url = https ? (checkHttpsName(name) ? null : httpsUrl(name, typeof devPort === "number" ? devPort : null)) : checkHostPort(host) ? null : forwardUrl(Number(host));
  // 其他主機的 http 轉送：這台電腦另開的 port 可能不同，開始後才知道
  const there = where !== null && !https ? `${where} 與 ${HERE} 的 127.0.0.1` : null;
  const facts: Fact[] = [
    ["轉送", `${clean(port.environment)} 的 port ${port.port} → ${there ?? url ?? "主機"}`],
    ["網頁可以", "連到任何網站、讀取本機 localhost 的其他服務"],
    ["期間", permanent ? "寫進設定，直到你停止" : "到期後自動停止"],
    ["建議", "只開啟你信任的內容，用完就停止"],
  ];
  const submit = async (e: FormEvent) => {
    e.preventDefault();
    const bad = {
      https: https ? checkHttpsName(name) : null,
      minutes: permanent ? null : checkMinutes(minutes, FORWARD_MAX),
      host: https ? null : checkHostPort(host),
    };
    setErr(bad);
    if (bad.https || bad.minutes || bad.host || busy) return;
    setBusy(true);
    try {
      const body: ForwardStart = { environment: port.environment, port: port.port, minutes: permanent ? FORWARD_MAX : Number(minutes), permanent };
      if (https) body.https = name;
      else if (Number(host) !== port.port) body.host_port = Number(host);
      await onSubmit(body, url ?? "");
      onClose();
    } catch (x) {
      const msg = x instanceof ApiError ? x.message : "請求失敗";
      const field = x instanceof ApiError ? x.field : undefined;
      if (https && (field === "https" || isHttpsNameError(msg))) setErr({ https: msg });
      else if (!https && (field === "host_port" || isHostPortError(msg))) setErr({ host: msg });
      else if (field === "minutes") setErr({ minutes: msg });
      else setErr({ form: errorText(msg) ?? msg });
    } finally {
      setBusy(false);
    }
  };
  return (
    <Dialog open title={permanent ? "永久轉送" : `暫時轉送 ${clean(port.environment)} 的 ${port.port}`} onClose={onClose}>
      <form onSubmit={(e) => void submit(e)} noValidate>
        <div className="dialog-b">
          <RiskNote headline={permanent ? "永久轉送會一直放寬，重啟後仍會轉送。" : "Agent 的網頁會在你的瀏覽器執行，不受 egress 白名單限制。"} facts={facts} />
          <div className="check-row fwd-https">
            <label className="check">
              <input type="checkbox" checked={https} onChange={(e) => setHttps(e.target.checked)} />
              用 HTTPS 開啟
            </label>
            <InfoTip id="fwd-https-help" text={HTTPS_HELP} label="用 HTTPS 開啟的說明" />
          </div>
          {https && (
            <Field label="名稱" error={err.https}>
              <span className="fwd-name">
                <input name="https" className="mono" value={name} maxLength={63} spellCheck={false} autoCapitalize="none" autoComplete="off" onChange={(e) => setName(e.target.value)} />
                <span className="lz-unit mono">.localhost</span>
              </span>
            </Field>
          )}
          {!https && !permanent && (
            <Field label="主機 port" error={err.host}>
              <input name="host_port" className="mono" inputMode="numeric" value={host} onChange={(e) => setHost(e.target.value)} />
            </Field>
          )}
          {!permanent && (
            <Field label="期間" error={err.minutes}>
              <span className="lz-min">
                <input name="minutes" inputMode="numeric" value={minutes} onChange={(e) => setMinutes(e.target.value)} />
                <span className="lz-unit">分鐘 (1–{FORWARD_MAX})</span>
                <span className="lz-end" aria-live="polite">
                  {minutesOk ? `將於 ${endAt(Number(minutes))} 結束` : ""}
                </span>
              </span>
            </Field>
          )}
          <InlineError error={err.form ?? null} />
        </div>
        <div className="dialog-f">
          <Btn type="submit" primary={!permanent} className={permanent ? "danger" : undefined} busy={busy}>
            {permanent ? "確認永久轉送" : "確認轉送"}
          </Btn>
          <Btn onClick={onClose}>取消</Btn>
        </div>
      </form>
    </Dialog>
  );
}
