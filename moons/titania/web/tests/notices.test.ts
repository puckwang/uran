import { expect, it } from "vitest";
import type { NoticeView } from "../src/api/types";
import { addSeen, closeNotices, hasNotice, openNotices } from "../src/lib/notices";

const n = (id: number, created = "2026-12-22T00:00:00Z"): NoticeView => ({ id, created, agent: "main", kind: "action", text: `n${id}` });
const ids = (l: NoticeView[]) => l.map((x) => x.id);

it("關閉一則或全部；之後的新通知照常顯示", () => {
  const list = [n(3), n(2), n(1)];
  const one = closeNotices("[]", list, [n(2)]);
  expect(ids(openNotices(list, one, () => true))).toEqual([3, 1]);
  const all = closeNotices(one, list, list);
  expect(ids(openNotices([n(4), ...list], all, () => true))).toEqual([4]);
});

it("不能關的 (還能取消的主對話核准) 一律列出", () => {
  const list = [n(2), n(1)];
  expect(ids(openNotices(list, closeNotices("[]", list, list), (x) => x.id !== 2))).toEqual([2]);
});

it("由備份還原後編號重複的新通知仍顯示；已不在清單的不再記", () => {
  const closed = closeNotices("[]", [n(1)], [n(1)]);
  expect(ids(openNotices([n(1, "2026-12-23T00:00:00Z")], closed, () => true))).toEqual([1]);
  expect(closeNotices(closed, [n(5)], [n(5)])).toBe('["5@2026-12-22T00:00:00Z"]');
});

it("壞掉的紀錄當成沒有關閉", () => {
  for (const bad of ["", "x", "{}", "[1]"]) expect(ids(openNotices([n(1)], bad, () => true))).toEqual([1]);
});

it("看過的：只認記下的那幾則", () => {
  const list = [n(3), n(2), n(1)];
  const raw = addSeen("[]", [n(3), n(1)]);
  expect(list.map(hasNotice(raw))).toEqual([true, false, true]);
  // 清單較短的分頁不會刪掉別的分頁記的，也不重寫 (兩個分頁互相覆寫會停不下來)
  expect(addSeen(raw, [n(1)])).toBe(raw);
  expect(addSeen(raw, [])).toBe(raw);
  const many = Array.from({ length: 600 }, (_, i) => n(i + 1));
  const kept = addSeen(raw, many);
  expect((JSON.parse(kept) as string[]).length).toBe(500);
  expect(addSeen(kept, many.slice(-100))).toBe(kept);
});
