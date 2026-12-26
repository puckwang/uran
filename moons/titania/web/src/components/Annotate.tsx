// 在一張圖片上標註：選元素、方框、箭頭、畫筆，每個標記有編號，可以各寫一句話。完成後交出一個 PNG 檔與每個標記的說明
// (docs/web/components.md)

import { useEffect, useLayoutEffect, useRef, useState, type PointerEvent } from "react";
import type { ElementList } from "../api/types";
import { elementAt, elementMark, extend, paint, stroke, target, toImage, visible, type Mark, type Noted, type Tool } from "../lib/annotate";
import { Icon } from "./Icon";
import { Btn, Dialog, InlineError, Txt } from "./ui";

const TOOLS: readonly { tool: Tool; label: string }[] = [
  { tool: "element", label: "選元素" },
  { tool: "box", label: "方框" },
  { tool: "arrow", label: "箭頭" },
  { tool: "pen", label: "畫筆" },
];

type Marked = Mark & Noted;
type Done = (file: File, marks: readonly Noted[]) => string | null;

/** image：data: 網址，null 時關閉。elements：畫面上的元素，讀不到時為 null (沒有「選元素」)。onDone：收下檔案，不收時回原因 */
export function Annotate({ image, elements = null, title, name, onDone, onClose }: { image: string | null; elements?: ElementList | null; title: string; name: string; onDone: Done; onClose: () => void }) {
  return (
    <Dialog open={image !== null} title={title} full onClose={onClose} focus=".an-tools button">
      {image !== null && <Board image={image} elements={elements} name={name} onDone={onDone} />}
    </Dialog>
  );
}

function Board({ image, elements, name, onDone }: { image: string; elements: ElementList | null; name: string; onDone: Done }) {
  const canvas = useRef<HTMLCanvasElement>(null);
  const [img, setImg] = useState<HTMLImageElement | null>(null);
  const [tool, setTool] = useState<Tool>(elements !== null && elements.elements.length > 0 ? "element" : "box");
  const [marks, setMarks] = useState<readonly Marked[]>([]);
  const [draft, setDraft] = useState<Mark | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    const i = new Image();
    i.onload = () => setImg(i);
    i.onerror = () => setError("讀不到這張畫面");
    i.src = image;
  }, [image]);
  useEffect(() => {
    const g = canvas.current?.getContext("2d");
    if (g && img) paint(g, img, draft ? [...marks, draft] : marks, img.naturalWidth, img.naturalHeight);
  }, [img, marks, draft]);
  const undo = () => setMarks((m) => m.slice(0, -1));
  const notes = useRef<HTMLOListElement>(null);
  const added = useRef(false);
  /** 加上標記，焦點移到它的說明 */
  const add = (m: Mark, label: string) => {
    added.current = true;
    setMarks((all) => [...all, { ...m, label, note: "" }]);
  };
  useLayoutEffect(() => {
    if (added.current) notes.current?.querySelector<HTMLElement>("li:last-child input")?.focus();
    added.current = false;
  }, [marks]);
  const under = (p: readonly [number, number]) => (img === null ? null : elementAt(elements, p, img.naturalWidth));
  // 畫過之後焦點不在這裡面：由整個視窗收
  useEffect(() => {
    const key = (e: KeyboardEvent) => {
      // 正在改說明時是文字的復原
      if (e.target instanceof HTMLInputElement && e.target.value !== "") return;
      if (e.key.toLowerCase() !== "z" || !(e.metaKey || e.ctrlKey) || e.shiftKey) return;
      e.preventDefault();
      undo();
    };
    window.addEventListener("keydown", key);
    return () => window.removeEventListener("keydown", key);
  }, []);

  // 畫到一半的：放開時畫面可能還沒更新到最後的位置，不從 state 讀。只認開始畫的那根手指
  const drawing = useRef<{ pointer: number; mark: Mark } | null>(null);
  const draw = (pointer: number, mark: Mark | null) => {
    drawing.current = mark && { pointer, mark };
    setDraft(mark);
  };
  const at = (e: PointerEvent<HTMLCanvasElement>) => toImage(e, e.currentTarget.getBoundingClientRect(), e.currentTarget);
  /** 換成目前的位置；不是在畫的那根手指時為 null */
  const drag = (e: PointerEvent<HTMLCanvasElement>) => (drawing.current?.pointer === e.pointerId ? extend(drawing.current.mark, at(e)) : null);

  const [busy, setBusy] = useState(false);
  const here = useRef(false);
  useEffect(() => {
    here.current = true;
    return () => {
      here.current = false;
    };
  }, []);
  const done = () => {
    setBusy(true);
    canvas.current?.toBlob((b) => {
      // 產生圖片時已關閉：不加入
      if (!here.current) return;
      setBusy(false);
      setError(b === null ? "圖片沒有產生，請再試一次" : onDone(new File([b], name, { type: "image/png" }), marks));
    }, "image/png");
  };
  return (
    <div className="an">
      <div className="an-tools">
        <div className="seg" role="group" aria-label="標註的形狀">
          {TOOLS.filter((t) => t.tool !== "element" || (elements?.elements.length ?? 0) > 0).map((t) => (
            <button key={t.tool} type="button" className={tool === t.tool ? "on" : ""} aria-pressed={tool === t.tool} onClick={() => (setTool(t.tool), setDraft(null))}>
              {t.label}
            </button>
          ))}
        </div>
        <Btn disabled={marks.length === 0} onClick={undo}>
          復原
        </Btn>
        <span className="sp" />
        <Btn primary busy={busy} disabled={img === null} onClick={done}>
          加入對話
        </Btn>
      </div>
      <InlineError error={error} />
      <div className="an-v">
        <canvas
          ref={canvas}
          width={img?.naturalWidth ?? 0}
          height={img?.naturalHeight ?? 0}
          role="img"
          aria-label={`${tool === "element" ? "點選元素" : "拖曳標註"}，目前 ${marks.length} 個標記`}
          // 按下的預設動作會移走焦點，所以放開才加
          onClick={(e) => {
            const hit = tool === "element" ? under(toImage(e, e.currentTarget.getBoundingClientRect(), e.currentTarget)) : null;
            if (!hit || !elements) return;
            add(elementMark(hit, elements, e.currentTarget), hit.label);
            setDraft(null);
          }}
          onPointerDown={(e) => {
            if (e.button !== 0 || drawing.current || tool === "element") return;
            e.currentTarget.setPointerCapture(e.pointerId);
            draw(e.pointerId, { tool, points: [at(e)] });
          }}
          onPointerLeave={() => tool === "element" && setDraft(null)}
          onPointerMove={(e) => {
            if (tool === "element") {
              const hit = under(at(e));
              setDraft(hit && elements && elementMark(hit, elements, e.currentTarget));
              return;
            }
            const m = drag(e);
            if (m) draw(e.pointerId, m);
          }}
          onPointerUp={(e) => {
            const m = drag(e);
            if (!m) return;
            draw(e.pointerId, null);
            if (visible(m, stroke(e.currentTarget.width) * 2)) add(m, under(target(m))?.label ?? "");
          }}
          onPointerCancel={(e) => drag(e) && draw(e.pointerId, null)}
        />
      </div>
      {marks.length > 0 && (
        <ol ref={notes} className="an-notes" aria-label="標記的說明">
          {marks.map((m, i) => (
            <li key={i}>
              <span className="an-n">{i + 1}</span>
              {m.label !== "" && <Txt className="an-label" value={m.label} />}
              <input
                aria-label={`標記 ${i + 1} 的說明`}
                placeholder="要怎麼改"
                maxLength={500}
                value={m.note}
                onChange={(e) => {
                  const note = e.currentTarget.value;
                  setMarks((all) => all.map((x, j) => (j === i ? { ...x, note } : x)));
                }}
              />
              <button type="button" className="icon-btn sm" aria-label={`刪除標記 ${i + 1}`} title="刪除" onClick={() => setMarks((all) => all.filter((_, j) => j !== i))}>
                <Icon name="x" size={14} />
              </button>
            </li>
          ))}
        </ol>
      )}
    </div>
  );
}
