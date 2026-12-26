// 接手瀏覽器：畫面上蓋一個看不見的輸入框，滑鼠、鍵盤與輸入法 (中文) 都由它收，送到 Agent 的瀏覽器

import { useHostApi } from "../lib/hosts";
import { useEffect, useRef, type PointerEvent } from "react";
import { ApiError } from "../api/client";
import { enqueue, FLUSH_MS, keyInput, ratio, takeBatch, textInput, type InputEvent } from "../lib/browserInput";

/** 這麼久以內、差不多的位置再按一次算連點 */
const CLICK_MS = 400;
/** 手指移動超過這麼多 px 是捲動，不是點 */
const TAP_PX = 8;

export function BrowserControl({ chat, site, tab, image, onError, onLeave }: { chat: string; site: boolean; tab: string; image: string; onError: (error: string) => void; onLeave: () => void }) {
  const api = useHostApi();
  const ref = useRef<HTMLTextAreaElement>(null);
  const queue = useRef<{ tab: string; event: InputEvent }[]>([]);
  const sending = useRef(false);
  const click = useRef({ at: 0, x: 0, y: 0, count: 0, held: false });
  const touch = useRef<{ x: number; y: number; moved: boolean } | null>(null);
  const gone = useRef(false);

  const flush = async () => {
    if (sending.current) return;
    sending.current = true;
    for (let b = takeBatch(queue.current); b !== null && !gone.current; b = takeBatch(queue.current)) {
      try {
        await api("/api/chats/browser/input", { method: "POST", body: { id: chat, ...b, ...(site ? { site: true } : {}) } });
      } catch (e) {
        // 後面的操作接在沒送到的之後會做錯：一起丟掉
        queue.current = [];
        // 放開沒送到時頁面會一直以為按著：補一次 (只補一次，連不上時不重試)
        const up = b.events.length === 1 && b.events[0]?.type === "up";
        const at = b.events.filter((v) => "x" in v).at(-1);
        if (!up && at && "x" in at) queue.current.push({ tab: b.tab, event: { type: "up", x: at.x, y: at.y, count: 1 } });
        click.current.held = false;
        onError(e instanceof ApiError ? e.message : "操作沒有送出");
      }
      await new Promise((r) => window.setTimeout(r, FLUSH_MS));
    }
    sending.current = false;
  };
  const push = (...events: InputEvent[]) => {
    for (const event of events) enqueue(queue.current, { tab, event });
    void flush();
  };
  const pushed = useRef(push);
  pushed.current = push;

  useEffect(() => {
    gone.current = false;
    const el = ref.current!;
    el.focus({ preventScroll: true });
    // React 的 onWheel 不能取消捲動
    const wheel = (e: WheelEvent) => {
      e.preventDefault();
      const px = e.deltaMode === 0 ? 1 : 40;
      pushed.current({ type: "wheel", ...ratio(e, el.getBoundingClientRect()), dx: Math.round(e.deltaX * px), dy: Math.round(e.deltaY * px) });
    };
    el.addEventListener("wheel", wheel, { passive: false });
    return () => {
      gone.current = true;
      queue.current = [];
      el.removeEventListener("wheel", wheel);
    };
  }, []);

  const at = (e: PointerEvent<HTMLElement>) => ratio(e, e.currentTarget.getBoundingClientRect());
  const press = (e: PointerEvent<HTMLElement>) => {
    const c = click.current;
    const near = e.timeStamp - c.at < CLICK_MS && Math.hypot(e.clientX - c.x, e.clientY - c.y) < TAP_PX;
    click.current = { at: e.timeStamp, x: e.clientX, y: e.clientY, count: near ? (c.count % 3) + 1 : 1, held: true };
    push({ type: "move", ...at(e) }, { type: "down", ...at(e), count: click.current.count });
  };
  const release = (e: PointerEvent<HTMLElement>) => {
    if (!click.current.held) return;
    click.current.held = false;
    push({ type: "up", ...at(e), count: click.current.count });
  };
  const text = (el: HTMLTextAreaElement) => {
    const v = el.value;
    el.value = "";
    if (v !== "") push(...textInput(v));
  };
  return (
    <div className="ch-browser-v held">
      <img src={image} alt="" draggable={false} />
      <textarea
        ref={ref}
        aria-label="操作頁面 (按 F6 離開)"
        autoComplete="off"
        autoCorrect="off"
        autoCapitalize="none"
        spellCheck={false}
        data-1p-ignore=""
        data-lpignore="true"
        onKeyDown={(e) => {
          if (e.key === "F6") {
            e.preventDefault();
            onLeave();
            return;
          }
          const k = keyInput(e.nativeEvent);
          if (k === null) return;
          e.preventDefault();
          e.stopPropagation();
          push(k);
        }}
        onInput={(e) => {
          if (!(e.nativeEvent as globalThis.InputEvent).isComposing) text(e.currentTarget);
        }}
        onCompositionEnd={(e) => text(e.currentTarget)}
        onPointerDown={(e) => {
          if (e.button !== 0) return;
          e.currentTarget.setPointerCapture(e.pointerId);
          if (e.pointerType === "touch") touch.current = { x: e.clientX, y: e.clientY, moved: false };
          else press(e);
        }}
        onPointerMove={(e) => {
          const t = touch.current;
          if (!t) return push({ type: "move", ...at(e) });
          if (!t.moved && Math.hypot(e.clientX - t.x, e.clientY - t.y) < TAP_PX) return;
          push({ type: "wheel", ...at(e), dx: Math.round(t.x - e.clientX), dy: Math.round(t.y - e.clientY) });
          touch.current = { x: e.clientX, y: e.clientY, moved: true };
        }}
        onPointerUp={(e) => {
          const t = touch.current;
          touch.current = null;
          if (t && !t.moved) press(e);
          release(e);
        }}
        onPointerCancel={(e) => {
          touch.current = null;
          release(e);
        }}
        onContextMenu={(e) => e.preventDefault()}
      />
    </div>
  );
}
