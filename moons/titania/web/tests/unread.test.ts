import { describe, expect, it } from "vitest";
import { isUnread, markSeen, mergeSeen, parseSeen, SEEN_MAX } from "../src/lib/unread";

const chat = (id: string, state: string, updated_ms: number) => ({ id, state, updated_ms });

describe("對話的完成未讀", () => {
  it("讀不出的紀錄以當下為基準", () => {
    for (const raw of [null, "", "x", "[]", '{"base":"1","ids":{}}', '{"base":1,"ids":[]}']) expect(parseSeen(raw, 500)).toEqual({ base: 500, ids: {} });
    expect(parseSeen('{"base":10,"ids":{"a":20,"b":"x","c":null}}', 500)).toEqual({ base: 10, ids: { a: 20 } });
  });
  it("回合結束且比看過的新才算未讀；執行中、等回答、封存、目前開著的不算", () => {
    const seen = parseSeen('{"base":100,"ids":{"a":200}}', 0);
    expect(isUnread(chat("a", "idle", 201), seen, null)).toBe(true);
    expect(isUnread(chat("a", "idle", 200), seen, null)).toBe(false);
    expect(isUnread(chat("b", "review", 101), seen, null)).toBe(true);
    expect(isUnread(chat("b", "failed", 101), seen, null)).toBe(true);
    expect(isUnread(chat("b", "idle", 100), seen, null)).toBe(false);
    for (const st of ["running", "waiting", "closed"]) expect(isUnread(chat("b", st, 999), seen, null)).toBe(false);
    expect(isUnread(chat("a", "idle", 999), seen, "a")).toBe(false);
    // 原型上的名稱不當成紀錄
    expect(isUnread(chat("constructor", "idle", 101), seen, null)).toBe(true);
  });
  it("記下看過只往後、超過上限丟最舊的", () => {
    const s0 = parseSeen(null, 100);
    expect(markSeen(s0, "a", 50)).toBe(s0);
    const s1 = markSeen(s0, "a", 150);
    expect(s1.ids.a).toBe(150);
    expect(markSeen(s1, "a", 140)).toBe(s1);
    let s = s0;
    for (let i = 0; i < SEEN_MAX + 5; i++) s = markSeen(s, `c${i}`, 1000 + i);
    expect(Object.keys(s.ids)).toHaveLength(SEEN_MAX);
    expect(s.ids.c0).toBeUndefined();
    expect(s.ids[`c${SEEN_MAX + 4}`]).toBe(1000 + SEEN_MAX + 4);
    // 丟掉的不變回未讀：基準提高到丟掉的時間
    expect(s.base).toBe(1004);
    for (let i = 0; i < 5; i++) expect(isUnread(chat(`c${i}`, "idle", 1000 + i), s, null)).toBe(false);
    expect(isUnread(chat("c0", "idle", 1005), s, null)).toBe(true);
  });
  it("合併另一個視窗的紀錄：各取較晚的，沒有新的時回原物件", () => {
    const a = parseSeen('{"base":100,"ids":{"x":200,"y":300}}', 0);
    expect(mergeSeen(a, parseSeen('{"base":100,"ids":{"x":250,"y":150,"z":400,"old":90}}', 0))).toEqual({ base: 100, ids: { x: 250, y: 300, z: 400 } });
    expect(mergeSeen(a, parseSeen('{"base":50,"ids":{"x":200,"old":90}}', 0))).toBe(a);
    expect(mergeSeen(a, parseSeen("壞掉的內容", 0))).toBe(a);
    expect(mergeSeen(a, parseSeen('{"base":120,"ids":{}}', 0)).base).toBe(120);
  });
});
