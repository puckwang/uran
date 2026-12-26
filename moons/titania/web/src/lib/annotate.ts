// 在畫面上標註 (components/Annotate)：標記的形狀與畫法。座標是圖片的像素

import type { ElementList, PageElement } from "../api/types";
import { clean } from "./text";

/** element 是畫面上的一個元素，畫成方框 */
export type Tool = "element" | "box" | "arrow" | "pen";
export type Point = readonly [x: number, y: number];
/** element、box、arrow 只有起點與終點；pen 是經過的點 */
export interface Mark {
  tool: Tool;
  points: readonly Point[];
}
/** 標記的元素名稱 (沒有對到時為空) 與你寫的一句話 */
export interface Noted {
  label: string;
  note: string;
}

/** 視窗座標 → 圖片的像素，超出時取邊界 */
export function toImage(e: { clientX: number; clientY: number }, r: { left: number; top: number; width: number; height: number }, size: { width: number; height: number }): Point {
  const at = (n: number, from: number, shown: number, full: number) => (shown > 0 ? Math.round(Math.min(1, Math.max(0, (n - from) / shown)) * full) : 0);
  return [at(e.clientX, r.left, r.width, size.width), at(e.clientY, r.top, r.height, size.height)];
}

/** 拖曳到 p：畫筆加一點，其他換終點 */
export function extend(m: Mark, p: Point): Mark {
  return { ...m, points: m.tool === "pen" ? [...m.points, p] : [m.points[0] ?? p, p] };
}

/** 太小的是誤觸，不留 */
export function visible(m: Mark, min: number): boolean {
  const [xs, ys] = [m.points.map((p) => p[0]), m.points.map((p) => p[1])];
  return m.points.length > 1 && Math.max(Math.max(...xs) - Math.min(...xs), Math.max(...ys) - Math.min(...ys)) >= min;
}

/** 線的粗細：圖片縮小後仍看得清楚 */
export const stroke = (width: number): number => Math.max(3, Math.round(width / 320));

/** 箭頭兩翼的端點 */
export function wings([x1, y1]: Point, [x2, y2]: Point, size: number): [Point, Point] {
  const a = Math.atan2(y2 - y1, x2 - x1);
  const wing = (d: number): Point => [Math.round(x2 - size * Math.cos(a + d)), Math.round(y2 - size * Math.sin(a + d))];
  return [wing(Math.PI / 6), wing(-Math.PI / 6)];
}

/** 介面少用的顏色：和頁面上的紅色按鈕、錯誤訊息分得開 */
const INK = "#d6249f";

const isBox = (m: Mark) => m.tool === "box" || m.tool === "element";

/** 畫出圖片與標記。每個標記有編號，訊息裡可以說「2 這裡」；白邊讓線在任何底色上都看得到 */
export function paint(g: CanvasRenderingContext2D, image: CanvasImageSource, marks: readonly Mark[], width: number, height: number): void {
  g.clearRect(0, 0, width, height);
  g.drawImage(image, 0, 0, width, height);
  const w = stroke(width);
  g.lineCap = g.lineJoin = "round";
  marks.forEach((m, i) => {
    const [a, b] = [m.points[0], m.points.at(-1)];
    if (!a || !b) return;
    const path = new Path2D();
    if (isBox(m)) path.rect(Math.min(a[0], b[0]), Math.min(a[1], b[1]), Math.abs(b[0] - a[0]), Math.abs(b[1] - a[1]));
    else {
      path.moveTo(...a);
      for (const p of m.points.slice(1)) path.lineTo(...p);
      if (m.tool === "arrow") {
        const [l, r] = wings(a, b, w * 5);
        path.moveTo(...l);
        path.lineTo(...b);
        path.lineTo(...r);
      }
    }
    for (const [color, line] of [["#fff", w * 2], [INK, w]] as const) {
      g.strokeStyle = color;
      g.lineWidth = line;
      g.stroke(path);
    }
    // 編號在起點 (方框在左上角)，不超出圖片
    const r = w * 4;
    const clamp = (n: number, max: number) => Math.min(Math.max(n, r + w), max - r - w);
    const [x, y] = isBox(m) ? [Math.min(a[0], b[0]), Math.min(a[1], b[1])] : a;
    const [cx, cy] = [clamp(x, width), clamp(y, height)];
    g.beginPath();
    g.arc(cx, cy, r, 0, Math.PI * 2);
    g.fillStyle = INK;
    g.fill();
    g.strokeStyle = "#fff";
    g.lineWidth = w / 2;
    g.stroke();
    g.fillStyle = "#fff";
    g.font = `600 ${r * 1.3}px system-ui, sans-serif`;
    g.textAlign = "center";
    g.textBaseline = "middle";
    g.fillText(String(i + 1), cx, cy);
  });
}

/** 畫面上的一點有哪個元素：包含它的裡面最小的。座標是圖片的像素，`width` 是圖片的寬度 */
export function elementAt(list: ElementList | null, [x, y]: Point, width: number): PageElement | null {
  if (list === null || list.width === 0) return null;
  const k = list.width / width;
  const [px, py] = [x * k, y * k];
  let best: PageElement | null = null;
  // 一樣大時取後面的 (較內層)
  for (const e of list.elements) if (px >= e.x && px <= e.x + e.w && py >= e.y && py <= e.y + e.h && (best === null || e.w * e.h <= best.w * best.h)) best = e;
  return best;
}

/** 元素的外框 → 標記 (圖片的像素，不超出圖片) */
export function elementMark(e: PageElement, list: ElementList, size: { width: number; height: number }): Mark {
  const k = size.width / list.width;
  const at = (x: number, y: number): Point => [Math.round(Math.min(size.width, Math.max(0, x * k))), Math.round(Math.min(size.height, Math.max(0, y * k)))];
  return { tool: "element", points: [at(e.x, e.y), at(e.x + e.w, e.y + e.h)] };
}

/** 標記指的位置：箭頭是尖端，其他是中央 */
export function target(m: Mark): Point {
  const last = m.points.at(-1) ?? [0, 0];
  if (m.tool === "arrow") return last;
  const mid = (i: 0 | 1) => {
    const v = m.points.map((p) => p[i]);
    return (Math.min(...v) + Math.max(...v)) / 2;
  };
  return [mid(0), mid(1)];
}

/** 放進輸入框的文字：哪一頁，與每個標記的元素與你寫的話。都沒有時只寫哪一頁 */
export function describe(page: string | null, marks: readonly Noted[]): string {
  const lines = marks.flatMap(({ label, note }, i) => {
    const [l, n] = [clean(label).replace(/\s+/g, " ").trim(), note.trim()];
    return l === "" && n === "" ? [] : [`${i + 1}. ${[l, n].filter(Boolean).join("：")}`];
  });
  if (lines.length === 0) return page === null ? "" : `${page}：`;
  const named = marks.some((m) => m.label !== "") ? "，元素名稱取自頁面" : "";
  return `${page === null ? "" : `${page} 的`}標註${named}：\n${lines.join("\n")}\n`;
}
