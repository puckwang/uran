// 接手瀏覽器時，把滑鼠與鍵盤換成要送的操作 (docs/web/chats.md「接手」)。內容可能是密碼：不存、不記

export type InputEvent =
  | { type: "move"; x: number; y: number }
  | { type: "down" | "up"; x: number; y: number; count: number }
  | { type: "wheel"; x: number; y: number; dx: number; dy: number }
  | { type: "key"; key: string; shift: boolean; ctrl: boolean }
  | { type: "text"; text: string };

/** 一次最多幾個操作、一次輸入幾個字、捲動多遠 (同 proto) */
export const MAX_EVENTS = 64;
const MAX_TEXT = 2000;
const MAX_SCROLL = 4000;
/** 兩批之間 */
export const FLUSH_MS = 60;

const KEYS = new Set(["Enter", "Tab", "Backspace", "Delete", "Escape", "ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown", "Home", "End", "PageUp", "PageDown"]);

/** 不是文字的按鍵；文字、輸入法組字中與其他快速鍵為 null (由瀏覽器處理，貼上會變成文字) */
export function keyInput(e: Pick<KeyboardEvent, "key" | "shiftKey" | "ctrlKey" | "metaKey" | "altKey" | "isComposing" | "keyCode">): InputEvent | null {
  // Safari 在組字結束後才送選字的 Enter：isComposing 已是 false，keyCode 仍是 229
  if (e.isComposing || e.keyCode === 229 || e.altKey) return null;
  const ctrl = e.ctrlKey || e.metaKey;
  if (ctrl) return e.key.toLowerCase() === "a" ? { type: "key", key: "a", shift: false, ctrl: true } : null;
  return KEYS.has(e.key) ? { type: "key", key: e.key, shift: e.shiftKey, ctrl: false } : null;
}

/** 輸入或貼上的文字：換行統一、去掉其他控制字元，太長時分段 */
export function textInput(raw: string): InputEvent[] {
  // eslint-disable-next-line no-control-regex
  const chars = [...raw.replace(/\r\n?/g, "\n").replace(/[\u0000-\u0008\u000b-\u001f\u007f-\u009f]/g, "")];
  const out: InputEvent[] = [];
  for (let i = 0; i < chars.length; i += MAX_TEXT) out.push({ type: "text", text: chars.slice(i, i + MAX_TEXT).join("") });
  return out;
}

/** 視窗座標 → 畫面寬高的萬分比 */
export function ratio(e: { clientX: number; clientY: number }, r: { left: number; top: number; width: number; height: number }): { x: number; y: number } {
  const at = (n: number, from: number, size: number) => (size > 0 ? Math.min(10_000, Math.max(0, Math.round(((n - from) / size) * 10_000))) : 0);
  return { x: at(e.clientX, r.left, r.width), y: at(e.clientY, r.top, r.height) };
}

/** 排入一個操作：連續的移動只留最後一個，連續的捲動相加 */
export function enqueue<T extends { tab: string; event: InputEvent }>(queue: T[], next: T): void {
  const cap = (n: number) => Math.min(MAX_SCROLL, Math.max(-MAX_SCROLL, n));
  if (next.event.type === "wheel") next.event = { ...next.event, dx: cap(next.event.dx), dy: cap(next.event.dy) };
  const last = queue.at(-1);
  if (last && last.tab === next.tab) {
    const [a, b] = [last.event, next.event];
    if (a.type === "move" && b.type === "move") {
      last.event = b;
      return;
    }
    if (a.type === "wheel" && b.type === "wheel") {
      last.event = { ...b, dx: cap(a.dx + b.dx), dy: cap(a.dy + b.dy) };
      return;
    }
  }
  queue.push(next);
}

/** 一批的大小 (bytes)：加上其他欄位仍小於伺服器的上限 (64 KiB) */
const MAX_BATCH = 60 * 1024;
const size = (e: InputEvent) => new TextEncoder().encode(JSON.stringify(e)).length + 1;

/** 取出下一批：同一個分頁、最多 MAX_EVENTS 個、不超過 MAX_BATCH */
export function takeBatch(queue: { tab: string; event: InputEvent }[]): { tab: string; events: InputEvent[] } | null {
  const tab = queue[0]?.tab;
  if (tab === undefined) return null;
  let n = 0;
  let bytes = 0;
  for (let q = queue[0]; n < MAX_EVENTS && q?.tab === tab; q = queue[n]) {
    bytes += size(q.event);
    if (n > 0 && bytes > MAX_BATCH) break;
    n++;
  }
  return { tab, events: queue.splice(0, n).map((q) => q.event) };
}
