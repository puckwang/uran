// 在一張圖片上標註：方框、箭頭、畫筆，每個標記有編號。完成後交出一個 PNG 檔 (docs/web/components.md)

import { useEffect, useRef, useState, type PointerEvent } from "react";
import { extend, paint, stroke, toImage, visible, type Mark, type Tool } from "../lib/annotate";
import { Btn, Dialog, InlineError } from "./ui";

const TOOLS: readonly { tool: Tool; label: string }[] = [
  { tool: "box", label: "方框" },
  { tool: "arrow", label: "箭頭" },
  { tool: "pen", label: "畫筆" },
];

/** image：data: 網址，null 時關閉。onDone：收下檔案，不收時回原因 */
export function Annotate({ image, title, name, onDone, onClose }: { image: string | null; title: string; name: string; onDone: (file: File) => string | null; onClose: () => void }) {
  return (
    <Dialog open={image !== null} title={title} full onClose={onClose} focus=".an-tools button">
      {image !== null && <Board image={image} name={name} onDone={onDone} />}
    </Dialog>
  );
}

function Board({ image, name, onDone }: { image: string; name: string; onDone: (file: File) => string | null }) {
  const canvas = useRef<HTMLCanvasElement>(null);
  const [img, setImg] = useState<HTMLImageElement | null>(null);
  const [tool, setTool] = useState<Tool>("box");
  const [marks, setMarks] = useState<readonly Mark[]>([]);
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
  // 畫過之後焦點不在這裡面：由整個視窗收
  useEffect(() => {
    const key = (e: KeyboardEvent) => {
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
      setError(b === null ? "圖片沒有產生，請再試一次" : onDone(new File([b], name, { type: "image/png" })));
    }, "image/png");
  };
  return (
    <div className="an">
      <div className="an-tools">
        <div className="seg" role="group" aria-label="標註的形狀">
          {TOOLS.map((t) => (
            <button key={t.tool} type="button" className={tool === t.tool ? "on" : ""} aria-pressed={tool === t.tool} onClick={() => setTool(t.tool)}>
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
          aria-label={`拖曳標註，目前 ${marks.length} 個標記`}
          onPointerDown={(e) => {
            if (e.button !== 0 || drawing.current) return;
            e.currentTarget.setPointerCapture(e.pointerId);
            draw(e.pointerId, { tool, points: [at(e)] });
          }}
          onPointerMove={(e) => {
            const m = drag(e);
            if (m) draw(e.pointerId, m);
          }}
          onPointerUp={(e) => {
            const m = drag(e);
            if (!m) return;
            draw(e.pointerId, null);
            if (visible(m, stroke(e.currentTarget.width) * 2)) setMarks((all) => [...all, m]);
          }}
          onPointerCancel={(e) => drag(e) && draw(e.pointerId, null)}
        />
      </div>
    </div>
  );
}
