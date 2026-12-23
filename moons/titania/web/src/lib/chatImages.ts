// 對話中的圖片 (Agent 以 Read、MCP tool 讀到的)：分段讀回，組成 data: 網址 (CSP 只允許 data: 的圖片)。
// 類型只認 core 由檔頭判斷的四種；內容是 Agent 提供的，只放進 <img>。

import { api } from "../api/client";
import type { ChatImage, ImagePart } from "../api/types";
import { query } from "./format";

const MIME = new Set(["image/png", "image/jpeg", "image/webp", "image/gif"]);
/** core 的上限 (4 MiB) 以 512 KiB 一段 */
const MAX_PARTS = 8;

/** 沒有保存的原因 (core 的 `skipped`)；`off` 是你關閉的，不顯示 */
const SKIPPED: Record<string, string> = {
  type: "不支援的圖片格式",
  size: "圖片超過 4 MiB",
  pixels: "圖片的寬高太大",
  count: "這次的圖片超過 20 張",
  // 0.6.1 以前的紀錄
  full: "這段對話的圖片已達 64 MiB",
  error: "圖片存檔失敗",
};
export const skippedText = (reason: string): string => SKIPPED[reason] === undefined ? "圖片沒有保存" : `${SKIPPED[reason]}，沒有保存`;

/** 要顯示的圖片與它在事件中的編號 */
export const visibleImages = (images: readonly ChatImage[] | undefined): { image: ChatImage; n: number }[] =>
  (images ?? []).map((image, n) => ({ image, n })).filter((x) => x.image.skipped !== "off");

export function imageSize(bytes: number): string {
  return bytes < 1024 * 1024 ? `${Math.max(1, Math.round(bytes / 1024))} KB` : `${(bytes / 1024 / 1024).toFixed(1)} MB`;
}

/** 每段各自編碼的 base64 → 一個 data: 網址；類型不在清單內、不是 base64 時為 null */
export function dataUrl(mime: string, parts: readonly string[]): string | null {
  if (!MIME.has(mime) || !parts.every((p) => /^[A-Za-z0-9+/]+={0,2}$/.test(p))) return null;
  // 段的長度不是 3 的倍數：中間有 padding，解碼後再合併編碼
  if (parts.length === 1) return `data:${mime};base64,${parts[0]}`;
  try {
    return `data:${mime};base64,${btoa(parts.map((p) => atob(p)).join(""))}`;
  } catch {
    return null;
  }
}

/** 讀過的圖片 (捲動、收合再展開時不重讀)；最多 [`KEEP`] 張 */
const KEEP = 24;
const loaded = new Map<string, string>();
const keyOf = (chat: string, seq: number, n: number) => `${chat}/${seq}/${n}`;
export const cachedImage = (chat: string, seq: number, n: number): string | null => loaded.get(keyOf(chat, seq, n)) ?? null;

/** 瀏覽器解不開的：重試時重新讀取 */
export const dropImage = (chat: string, seq: number, n: number): void => void loaded.delete(keyOf(chat, seq, n));
/** 登出、session 失效時清除 */
export const clearImages = (): void => loaded.clear();

/** 讀一張圖片：data: 網址；已清除時為 `gone`。讀取失敗時丟出 ApiError */
export async function loadImage(chat: string, seq: number, n: number): Promise<{ url: string } | "gone" | "bad"> {
  const hit = cachedImage(chat, seq, n);
  if (hit !== null) return { url: hit };
  const get = (part: number): Promise<ImagePart> => api(`/api/chats/image${query({ id: chat, seq, n, part })}`);
  const first = await get(0);
  if (first.parts === 0) return "gone";
  if (first.parts > MAX_PARTS) return "bad";
  const data = [first.data];
  for (let part = 1; part < first.parts; part++) {
    const next = await get(part);
    if (next.parts !== first.parts) return "gone";
    data.push(next.data);
  }
  const url = dataUrl(first.mime, data);
  if (url === null) return "bad";
  loaded.set(keyOf(chat, seq, n), url);
  if (loaded.size > KEEP) loaded.delete(loaded.keys().next().value!);
  return { url };
}
