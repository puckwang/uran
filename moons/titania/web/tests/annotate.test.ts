import { expect, test } from "vitest";
import { extend, stroke, toImage, visible, wings, type Mark } from "../src/lib/annotate";

test("視窗座標換成圖片的像素，超出時取邊界", () => {
  const r = { left: 100, top: 50, width: 640, height: 400 };
  const size = { width: 1280, height: 800 };
  expect(toImage({ clientX: 420, clientY: 150 }, r, size)).toEqual([640, 200]);
  expect(toImage({ clientX: 0, clientY: 9999 }, r, size)).toEqual([0, 800]);
  expect(toImage({ clientX: 420, clientY: 150 }, { ...r, width: 0 }, size)).toEqual([0, 200]);
});

test("拖曳：方框與箭頭換終點，畫筆加一點", () => {
  const box: Mark = { tool: "box", points: [[1, 1]] };
  expect(extend(extend(box, [5, 5]), [9, 2]).points).toEqual([[1, 1], [9, 2]]);
  expect(extend(extend({ ...box, tool: "pen" }, [5, 5]), [9, 2]).points).toEqual([[1, 1], [5, 5], [9, 2]]);
});

test("只點一下或太小的不留；畫了一圈回到起點的留", () => {
  expect(visible({ tool: "box", points: [[1, 1]] }, 8)).toBe(false);
  expect(visible({ tool: "box", points: [[1, 1], [5, 4]] }, 8)).toBe(false);
  expect(visible({ tool: "arrow", points: [[1, 1], [1, 40]] }, 8)).toBe(true);
  expect(visible({ tool: "pen", points: [[1, 1], [50, 50], [1, 1]] }, 8)).toBe(true);
});

test("線的粗細隨圖片寬度；箭頭的兩翼在終點後方、左右對稱", () => {
  expect([stroke(320), stroke(1280), stroke(2560)]).toEqual([3, 4, 8]);
  // 向右的箭頭：cos 30° × 20 = 17.3，sin 30° × 20 = 10
  expect(wings([0, 0], [100, 0], 20)).toEqual([[83, -10], [83, 10]]);
});
