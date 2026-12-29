// 稽核的「全部」：各台分頁讀，合在一起不漏、不重複

import { describe, expect, it } from "vitest";
import type { AuditSummary } from "../src/api/types";
import { joinSummary, mergeLog, stitch } from "../src/lib/auditLog";

const at = (min: number, id = min) => ({ ts: new Date(Date.UTC(2026, 11, 29, 12, min)).toISOString(), id });
const ids = (list: readonly { id: number; host?: string }[]) => list.map((x) => (x.host ? `${x.host}:${x.id}` : String(x.id)));

describe("接上下一頁", () => {
  it("讀的期間多了新紀錄，重複的不再列", () => {
    expect(ids(stitch([at(9), at(8), at(7)], [at(8), at(7), at(6)]))).toEqual(["9", "8", "7", "6"]);
    expect(ids(stitch([at(9), at(8)], [at(7), at(6)]))).toEqual(["9", "8", "7", "6"]);
    expect(ids(stitch([at(9)], []))).toEqual(["9"]);
    // 多了一整頁
    expect(ids(stitch([at(9), at(8)], [at(9), at(8)]))).toEqual(["9", "8"]);
  });
});

describe("合在一起", () => {
  it("由新到舊；某一台還有更早的時，不列比它讀到的更早的", () => {
    const here = { host: null, entries: [at(50), at(40), at(30)], more: true };
    const vm = { host: "vm", entries: [at(45), at(20), at(10)], more: false };
    expect(ids(mergeLog([here, vm]).entries)).toEqual(["50", "vm:45", "40", "30"]);
    expect(mergeLog([here, vm]).more).toBe(true);
    // 這台再讀一頁，到底了
    const all = mergeLog([{ ...here, entries: [...here.entries, at(15)], more: false }, vm]);
    expect(ids(all.entries)).toEqual(["50", "vm:45", "40", "30", "vm:20", "15", "vm:10"]);
    expect(all.more).toBe(false);
  });
  it("一直讀到底，兩台的每一筆都出現一次", () => {
    const rows = { a: Array.from({ length: 23 }, (_, i) => at(59 - i * 2, i)), b: Array.from({ length: 11 }, (_, i) => at(58 - i, 100 + i)) };
    let pages = 1;
    const read = () => mergeLog(Object.entries(rows).map(([host, r]) => ({ host, entries: r.slice(0, pages * 5), more: r.length > pages * 5 })));
    let shown = read();
    while (shown.more) {
      const before = ids(shown.entries);
      pages++;
      shown = read();
      // 已列出的順序不變，新的接在後面
      expect(ids(shown.entries).slice(0, before.length)).toEqual(before);
      expect(shown.entries.length).toBeGreaterThan(before.length);
    }
    expect(new Set(ids(shown.entries)).size).toBe(34);
  });
});

it("摘要加總，缺少的來源不重複", () => {
  const one: AuditSummary = { tool_calls: 412, tool_failures: 7, rejected_tools: 3, egress: 1290, egress_blocked: 15, package_requests: 88, package_denied: 4, unparsed: 1, missing: ["x"] };
  const two: AuditSummary = { tool_calls: 8, tool_failures: 0, rejected_tools: 1, egress: 10, egress_blocked: 5, package_requests: 2, package_denied: 1, unparsed: 0, missing: ["x", "y"] };
  expect(joinSummary([{ host: null, data: one }, { host: "vm", data: two }])).toEqual({ tool_calls: 420, tool_failures: 7, rejected_tools: 4, egress: 1300, egress_blocked: 20, package_requests: 90, package_denied: 5, unparsed: 1, missing: ["x", "y"] });
});
