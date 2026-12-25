// 在畫面上標註 (components/Annotate)：標記的形狀與畫法。座標是圖片的像素

export type Tool = "box" | "arrow" | "pen";
export type Point = readonly [x: number, y: number];
/** box、arrow 只有起點與終點；pen 是經過的點 */
export interface Mark {
  tool: Tool;
  points: readonly Point[];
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

const RED = "#e5262b";

/** 畫出圖片與標記。每個標記有編號，訊息裡可以說「2 這裡」；白邊讓紅線在任何底色上都看得到 */
export function paint(g: CanvasRenderingContext2D, image: CanvasImageSource, marks: readonly Mark[], width: number, height: number): void {
  g.clearRect(0, 0, width, height);
  g.drawImage(image, 0, 0, width, height);
  const w = stroke(width);
  g.lineCap = g.lineJoin = "round";
  marks.forEach((m, i) => {
    const [a, b] = [m.points[0], m.points.at(-1)];
    if (!a || !b) return;
    const path = new Path2D();
    if (m.tool === "box") path.rect(Math.min(a[0], b[0]), Math.min(a[1], b[1]), Math.abs(b[0] - a[0]), Math.abs(b[1] - a[1]));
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
    for (const [color, line] of [["#fff", w * 2], [RED, w]] as const) {
      g.strokeStyle = color;
      g.lineWidth = line;
      g.stroke(path);
    }
    // 編號在起點 (方框在左上角)，不超出圖片
    const r = w * 4;
    const clamp = (n: number, max: number) => Math.min(Math.max(n, r + w), max - r - w);
    const [x, y] = m.tool === "box" ? [Math.min(a[0], b[0]), Math.min(a[1], b[1])] : a;
    const [cx, cy] = [clamp(x, width), clamp(y, height)];
    g.beginPath();
    g.arc(cx, cy, r, 0, Math.PI * 2);
    g.fillStyle = RED;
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
