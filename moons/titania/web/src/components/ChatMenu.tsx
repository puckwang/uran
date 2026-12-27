// 對話的改名對話框與左側清單每列的「⋯」選單 (改名、封存 (沒有任務的)、取消封存、Agent)

import { useHostApi, useHref } from "../lib/hosts";
import { useState, type FormEvent } from "react";
import { ApiError } from "../api/client";
import type { ChatView } from "../api/types";
import { canClose, canReopen } from "../lib/chat";

import { clean } from "../lib/text";
import { useBusy } from "../lib/useApi";
import { checkTaskTitle, nfc } from "../lib/validate";
import { Icon } from "./Icon";
import { Menu } from "./Menu";
import { Btn, Dialog, Field, InlineError } from "./ui";

/** 標題的上限 (字元，同任務標題) */
const TITLE_MAX = 200;

/** 改名：之後 Agent 不再自動命名這段對話 */
export function RenameChatDialog({ chat, onClose, onDone }: { chat: Pick<ChatView, "id" | "title"> | null; onClose: () => void; onDone: () => void }) {
  const api = useHostApi();
  const [title, setTitle] = useState("");
  const [errors, setErrors] = useState<{ title?: string | null; form?: string | null }>({});
  const { busy, run } = useBusy();
  const [shown, setShown] = useState<string | null>(null);
  // 打開時帶入目前的標題
  if (chat && shown !== chat.id) {
    setShown(chat.id);
    setTitle(clean(chat.title));
    setErrors({});
  }
  if (!chat && shown !== null) setShown(null);
  const submit = async (e: FormEvent) => {
    e.preventDefault();
    if (!chat) return;
    const t = nfc(title.trim());
    const local = { title: checkTaskTitle(t) };
    setErrors(local);
    if (local.title) return;
    await run(async () => {
      try {
        await api("/api/chats/rename", { method: "POST", body: { id: chat.id, title: t } });
        onDone();
        onClose();
      } catch (err) {
        setErrors({ form: err instanceof ApiError ? err.message : "請求失敗" });
      }
    });
  };
  return (
    <Dialog open={chat !== null} title="對話改名" onClose={onClose}>
      <form onSubmit={(e) => void submit(e)} noValidate>
        <div className="dialog-b">
          <Field label="標題" error={errors.title} help="改名後 Agent 不再自動命名這段對話。" htmlFor="chat-title">
            <input id="chat-title" name="title" value={title} maxLength={TITLE_MAX} onChange={(e) => setTitle(e.target.value)} autoFocus />
          </Field>
          <InlineError error={errors.form ?? null} />
        </div>
        <div className="dialog-f">
          <Btn primary type="submit" busy={busy}>
            改名
          </Btn>
          <button type="button" className="btn" onClick={onClose}>
            取消
          </button>
        </div>
      </form>
    </Dialog>
  );
}

/** 左側對話清單一列的「⋯」：改名、封存 / 取消封存、Agent */
export function ChatRowMenu({ c, onRename, onChanged }: { c: ChatView; onRename: () => void; onChanged: () => void }) {
  const api = useHostApi();
  const href = useHref();
  const { busy, run } = useBusy();
  // 失敗 (例如未結束的對話已達上限、Agent 已刪除) 以對話框說明；清單照樣重新讀取
  const [error, setError] = useState<{ title: string; message: string } | null>(null);
  const post = (path: string, title: string) =>
    run(async () => {
      try {
        await api(path, { method: "POST", body: { id: c.id } });
      } catch (e) {
        setError({ title, message: e instanceof ApiError ? e.message : "請求失敗" });
      } finally {
        onChanged();
      }
    });
  return (
    <>
      <Dialog open={error !== null} title={error?.title ?? ""} onClose={() => setError(null)}>
        <div className="dialog-b">
          <InlineError error={error?.message ?? null} />
        </div>
        <div className="dialog-f">
          <button type="button" className="btn" onClick={() => setError(null)}>
            關閉
          </button>
        </div>
      </Dialog>
      <Menu label={`${clean(c.title)} 的操作`} title="對話操作" buttonClass="icon-btn navc-act" disabled={busy} button={<Icon name="more" size={14} />}>
        {({ close }) => (
          <>
            <button
              type="button"
              role="menuitem"
              className="menu-item"
              onClick={() => {
                close();
                onRename();
              }}
            >
              <Icon name="edit" />
              改名
            </button>
            {/* 有任務的對話封存前要確認 (在對話頁) */}
            {canClose(c.state) && c.task_id === null && (
              <button
                type="button"
                role="menuitem"
                className="menu-item"
                onClick={() => {
                  close(true);
                  void post("/api/chats/close", "無法封存");
                }}
              >
                <Icon name="box" />
                封存
              </button>
            )}
            {canReopen(c.state) && (
              <button
                type="button"
                role="menuitem"
                className="menu-item"
                onClick={() => {
                  close(true);
                  void post("/api/chats/reopen", "無法取消封存");
                }}
              >
                <Icon name="refresh" />
                取消封存
              </button>
            )}
            {/* 按鈕 (不是連結)：左側導覽的連結樣式不套到選單 */}
            <button
              type="button"
              role="menuitem"
              className="menu-item"
              onClick={() => {
                close();
                window.location.hash = href({ page: "agent", name: c.agent }).replace(/^#/, "");
              }}
            >
              <Icon name="bot" />
              Agent：{clean(c.agent)}
            </button>
          </>
        )}
      </Menu>
    </>
  );
}
