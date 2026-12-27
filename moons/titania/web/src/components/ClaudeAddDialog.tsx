// 設定 → Claude 的「新增」：輸入來源 (GitHub 或範圍內的 GitLab 的網址、分支或 commit SHA，或 marketplace 的 plugin) → 取得並預覽
// (分支與 tag 由 core 解析成 commit SHA，預覽顯示) → 確認才寫入。
// 會執行程式的內容 (hook、MCP server 等) 要輸入來源的 repo (例 acme/kit)，與 `uran claude add` 相同。
// 「換 commit」：以原本的來源、種類與名稱開啟，只換 commit SHA (取代同一個項目，流程相同)。
// `request`：開啟時直接取得預覽 (以分支、marketplace 加入的「更新」與 marketplace 的「加入」)

import { useHostApi } from "../lib/hosts";
import { useEffect, useRef, useState, type FormEvent, type ReactNode } from "react";
import { ApiError } from "../api/client";
import type { ClaudeAddKind, ClaudeAddPreview, ClaudeChanged } from "../api/types";
import { announce } from "../lib/announce";
import { codeText, confirmWord, itemsAction, itemsLabel, shownFiles, KIND_OPTIONS, nameError, shaRange, sourceError, zh, type UpdateDraft } from "../lib/claudeAdd";
import { formatBytes } from "../lib/usage";
import { useBusy } from "../lib/useApi";
import { Btn, Dialog, Field, InlineError, RiskNote, SelectField, Txt } from "./ui";

/** 「來源」可以填什麼 */
const SOURCE_HELP = [
  "GitHub 公開 repo，或 GitLab 範圍內專案的網址。可以是一個 Skill，也可以是放了多個 Skill 的資料夾。",
  "簡寫：github:<owner>/<repo>:<分支>[/<路徑>]，或用 @<commit SHA> 代替分支；GitLab 開頭用 gitlab:。",
  "已登錄的 marketplace：<plugin>@<marketplace>。",
  "分支與 tag 會固定成當時的 commit，要換新版時按「更新」。加入後，下次 uran start 生效。",
].join("\n");

export function ClaudeAddDialog({
  open,
  update = null,
  request = null,
  onClose,
  onAdded,
}: {
  open: boolean;
  /** 更新已加入的項目 (父元件以 key 換掉整個對話框，預設值只在建立時讀) */
  update?: UpdateDraft | null;
  /** 開啟時直接以這個請求取得預覽 (父元件以 key 換掉整個對話框) */
  request?: { title: string; path: "/api/settings/claude/add" | "/api/settings/claude/update"; body: Record<string, string> } | null;
  onClose: () => void;
  onAdded: (item: string) => void;
}) {
  const api = useHostApi();
  const [source, setSource] = useState(update?.source ?? "");
  const [kind, setKind] = useState<ClaudeAddKind | "">(update?.kind ?? "");
  const [name, setName] = useState(update?.name ?? "");
  const [typed, setTyped] = useState("");
  const [preview, setPreview] = useState<ClaudeAddPreview | null>(null);
  const [errors, setErrors] = useState<{ source?: string | null; name?: string | null; form?: string | null }>({});
  const { busy, run } = useBusy();
  /** 這次開啟的取消信號：關閉時中止還在取得的預覽，之後才回來的不再套用 */
  const opened = useRef(new AbortController());
  const sourceRef = useRef<HTMLInputElement>(null);
  // 更新：開啟時選取來源裡的 commit SHA，直接貼上新的 (在 Dialog 開啟並聚焦之後執行)
  useEffect(() => {
    const el = sourceRef.current;
    const r = open && update && el ? shaRange(el.value) : null;
    if (el && r) {
      el.focus();
      el.setSelectionRange(r[0], r[1]);
    }
  }, [open, update]);
  // request：開啟時取得一次預覽 (失敗時顯示錯誤，只能關閉)
  const requested = useRef(false);
  useEffect(() => {
    if (!open || !request || requested.current) return;
    requested.current = true;
    void run(async () => {
      const { signal } = opened.current;
      try {
        const p = await api<ClaudeAddPreview>(request.path, { method: "POST", body: request.body, signal });
        if (!signal.aborted) setPreview(p);
      } catch (err) {
        if (!signal.aborted) setErrors({ form: err instanceof ApiError ? err.message : "請求失敗" });
      }
    });
  }, [open, request, run]);
  const close = () => {
    opened.current.abort();
    opened.current = new AbortController();
    setSource("");
    setKind("");
    setName("");
    setTyped("");
    setPreview(null);
    setErrors({});
    onClose();
  };
  const fail = (err: unknown) => setErrors({ form: err instanceof ApiError ? err.message : "請求失敗" });
  const fetchPreview = async (e: FormEvent) => {
    e.preventDefault();
    const local = { source: sourceError(source), name: nameError(name.trim()) };
    setErrors(local);
    if (local.source || local.name) return;
    await run(async () => {
      const { signal } = opened.current;
      try {
        const body: Record<string, string> = { source: source.trim() };
        if (kind) body.kind = kind;
        if (name.trim()) body.name = name.trim();
        const p = await api<ClaudeAddPreview>("/api/settings/claude/add", { method: "POST", body, signal });
        if (signal.aborted) return;
        setPreview(p);
        setTyped("");
      } catch (err) {
        if (!signal.aborted) fail(err);
      }
    });
  };
  const confirm = async (e: FormEvent) => {
    e.preventDefault();
    if (!preview) return;
    await run(async () => {
      const { signal } = opened.current;
      try {
        await api<ClaudeChanged>("/api/settings/claude/add/confirm", { method: "POST", body: { token: preview.token, typed } });
        onAdded(itemsLabel(preview.items));
        if (!signal.aborted) close();
      } catch (err) {
        // 確認送出後關閉：對話框已經不在，錯誤改用通知
        if (signal.aborted) announce({ error: err instanceof ApiError ? err.message : "請求失敗" });
        else fail(err);
      }
    });
  };
  const word = preview === null ? null : confirmWord(preview);
  const yes = word !== null;
  const replacing = preview !== null && preview.items.every((i) => i.replacing);
  const shown = preview === null ? [] : shownFiles(preview.files);
  return (
    <Dialog open={open} title={request ? request.title : update ? `換 commit：${update.item}` : "新增 Skill、Rule 或 Plugin"} onClose={close} wide>
      {request && !preview ? (
        <>
          <div className="dialog-b">
            {busy && <p className="mute">取得中…</p>}
            <InlineError error={errors.form ?? null} />
          </div>
          <div className="dialog-f">
            <Btn onClick={close}>取消</Btn>
          </div>
        </>
      ) : !preview ? (
        <form onSubmit={(e) => void fetchPreview(e)} noValidate>
          <div className="dialog-b">
            <Field label="來源" error={errors.source} help={update ? undefined : SOURCE_HELP} htmlFor="cl-add-source">
              <input
                id="cl-add-source"
                name="source"
                className="mono"
                value={source}
                onChange={(e) => setSource(e.target.value)}
                placeholder="https://github.com/<owner>/<repo>/tree/main/skills/<名稱>"
                spellCheck={false}
                autoCapitalize="none"
                autoFocus
                ref={sourceRef}
              />
            </Field>
            {!update && (
              <>
                <SelectField label="種類" name="kind" value={kind} options={KIND_OPTIONS} onChange={setKind} />
                <Field label="名稱 (選填)" error={errors.name}>
                  <input name="name" className="mono" value={name} placeholder="路徑的最後一段" onChange={(e) => setName(e.target.value)} spellCheck={false} autoCapitalize="none" />
                </Field>
              </>
            )}
            {update && (
              <RiskNote
                tone="plain"
                headline="換成新的 commit。先列出內容，確認後才取代。"
                facts={[
                  ["項目", <Txt key="i" className="mono" value={update.item} />],
                  ["commit", "完整的 40 字元 SHA (分支與 tag 會移動)"],
                  ["生效", "下次 uran start (沒有 session 時重建 agent)"],
                ]}
                notes={["名稱與種類沿用原本的：換了路徑也是取代這個項目。"]}
              />
            )}
            <InlineError error={errors.form ?? null} />
          </div>
          <div className="dialog-f">
            <Btn type="submit" primary busy={busy}>
              取得並預覽
            </Btn>
            <Btn onClick={close}>取消</Btn>
          </div>
        </form>
      ) : (
        <form onSubmit={(e) => void confirm(e)} noValidate>
          <div className="dialog-b">
            <RiskNote
              tone={yes ? "warn" : "plain"}
              headline={
                preview.runs_code.length > 0 ? (
                  <>
                    會在每個 agent 容器內執行程式：<Txt value={preview.runs_code.map(zh).join("、")} />
                  </>
                ) : yes ? (
                  <>有 {preview.binaries} 個二進位檔，uran 無法顯示內容。</>
                ) : (
                  <>
                    {replacing ? "取代" : "加入"} <Txt className="mono" value={itemsLabel(preview.items)} />：所有 Agent 讀得到。
                  </>
                )
              }
              facts={[
                ["項目", <Txt key="i" className="mono" value={preview.items.map((i) => (i.replacing && !replacing ? `${i.item} (取代)` : i.item)).join("、")} />],
                ...(preview.source ? [["來源", <Txt key="s" className="mono" value={preview.source} />] as [string, ReactNode]] : []),
                ["動作", itemsAction(preview.items)],
                ["檔案", `${preview.files_total} 個 · ${formatBytes(preview.bytes_total)}${preview.binaries > 0 ? ` · 二進位 ${preview.binaries} 個` : ""}`],
                ...(preview.ignored > 0 ? [["不加入", `${preview.ignored} 個不屬於任何 Skill 的檔案`] as [string, ReactNode]] : []),
              ]}
              notes={[preview.note ? zh(preview.note) : null, yes ? `確認前先看下方標示「會執行」的檔案內容 (設定檔呼叫的腳本與二進位檔請到來源查看)；信任來源 ${word} 才輸入它 (大小寫、空白都要相同)。` : null]}
            />
            <ul className="cl-files" aria-label="檔案">
              {shown.map((f) => (
                <li key={f.path}>
                  <Txt className="mono" value={f.path} />
                  <span className="mute">
                    {formatBytes(f.bytes)}
                    {f.binary && " · 二進位"}
                  </span>
                  {typeof f.text === "string" && (
                    <details className="cl-code" open>
                      <summary>會執行：內容</summary>
                      <pre className="pre" aria-label={`${f.path} 的內容`}>{codeText(f.text)}</pre>
                    </details>
                  )}
                </li>
              ))}
              {preview.files_total > shown.length && <li className="mute">… 另有 {preview.files_total - shown.length} 個檔案</li>}
            </ul>
            {yes && (
              <Field label={`輸入 ${word} 確認`}>
                <input name="typed" className="mono" value={typed} onChange={(e) => setTyped(e.target.value)} spellCheck={false} autoCapitalize="none" autoComplete="off" />
              </Field>
            )}
            <InlineError error={errors.form ?? null} />
          </div>
          <div className="dialog-f">
            <Btn type="submit" primary={!yes} className={yes ? "danger" : undefined} busy={busy} disabled={yes && typed !== word}>
              {replacing ? "取代" : "加入"}
            </Btn>
            {request ? (
              <Btn onClick={close}>取消</Btn>
            ) : (
              <Btn
                onClick={() => {
                  setPreview(null);
                  setErrors({});
                }}
              >
                返回
              </Btn>
            )}
          </div>
        </form>
      )}
    </Dialog>
  );
}
