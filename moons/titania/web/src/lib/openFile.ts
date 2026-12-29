// 在電腦上以本機的 App 開啟對話提到的檔案 (`POST /api/chats/file-open`，docs/web/chats.md「檔案」)

import { ApiError } from "../api/client";
import type { FileOpened } from "../api/types";
import type { HostApi } from "./hosts";

export interface Opened {
  ok: boolean;
  text: string;
}

/** 設定 `web.text_app` 的 App 在按鈕上的名稱 */
export const APP_NAMES: Record<string, string> = { default: "文字編輯器", zed: "Zed", vscode: "VS Code", cursor: "Cursor", sublime: "Sublime Text" };

const SAID: Record<Exclude<FileOpened["state"], "many">, string> = {
  opened: "已開啟",
  revealed: "已顯示檔案的位置",
  missing: "找不到這個檔案，可能已移動或刪除",
  refused: "這個檔案可能含有機密，或不在可以開啟的位置",
  folder: "這是資料夾，只能複製路徑",
  large: "檔案超過 20 MiB，只能複製路徑",
  stopped: "Agent 的容器沒有在執行，啟動後才能開",
  noapp: "設定的 App 沒有安裝在「應用程式」資料夾",
};

export function openedText(r: FileOpened): Opened | "many" {
  if (r.state === "many") return "many";
  const ok = r.state === "opened" || r.state === "revealed";
  return { ok, text: ok && r.copy ? (r.state === "opened" ? "已開啟唯讀副本，改了不會寫回去" : "已顯示唯讀副本的位置，改了不會寫回去") : SAID[r.state] };
}

/** reveal：只在 Finder 顯示位置。同名的有好幾個時為 `many` */
export async function openFile(api: HostApi, chat: string, path: string, reveal: boolean): Promise<Opened | "many"> {
  try {
    return openedText(await api<FileOpened>("/api/chats/file-open", { method: "POST", body: { id: chat, path, reveal } }));
  } catch (e) {
    return { ok: false, text: e instanceof ApiError ? e.message : "無法開啟檔案" };
  }
}
