import { describe, expect, it } from "vitest";
import protoRs from "../../proto/src/schedules.rs?raw";
import type { ScheduleView } from "../src/api/types";
import { checkSchedule, cronText, EMPTY_SCHEDULE, formOf, fromCron, lastChat, lastOf, scheduleBody, SCHEDULE_TEXT_MAX, sortSchedules, stateOf, toCron, watchText, wakesOf, type ScheduleForm } from "../src/lib/schedules";

const form = (x: Partial<ScheduleForm> = {}): ScheduleForm => ({ ...EMPTY_SCHEDULE, agent: "main", title: "晨間", text: "整理", ...x });
const view = (x: Partial<ScheduleView> = {}): ScheduleView => ({ id: 1, kind: "recurring", on: null, agent: "main", chat: null, title: "晨間", text: "整理", cron: "0 9 * * *", state: "active", same_chat: false, catch_up: true, by_agent: false, created_ms: 1, next_ms: 10, last_ms: null, last_result: null, note: null, last_chat: null, last_chat_state: null, ...x });

describe("排程的頻率與 cron", () => {
  it.each([
    [{ freq: "hourly", minute: "5" }, "5 * * * *", "每小時的 5 分"],
    [{ freq: "daily", time: "09:00" }, "0 9 * * *", "每天 09:00"],
    [{ freq: "daily", time: "23:59" }, "59 23 * * *", "每天 23:59"],
    [{ freq: "weekdays", time: "00:05" }, "5 0 * * 1-5", "週一到週五 00:05"],
    [{ freq: "weekly", time: "18:30", weekday: "0" }, "30 18 * * 0", "每週日 18:30"],
    [{ freq: "custom", cron: " */30  9-18 * * 1-5 " }, "*/30 9-18 * * 1-5", "*/30 9-18 * * 1-5"],
  ] as [Partial<ScheduleForm>, string, string][])("%o", (x, cron, text) => {
    expect(toCron(form(x))).toBe(cron);
    expect(cronText(cron)).toBe(text);
    // 讀回來再存一次不變
    expect(toCron(fromCron(cron))).toBe(cron);
  });

  it("認不得的留在自訂，不改寫；星期 7 也是星期日", () => {
    for (const c of ["0 9,18 * * *", "0 24 * * *", "60 * * * *", "0 9 1 * *", "00 9 * * *", "0 09 * * *", ""]) {
      expect(fromCron(c), c).toMatchObject({ freq: "custom", cron: c });
    }
    expect(cronText("0 9 * * 7")).toBe("每週日 09:00");
  });

  it("欄位不完整時不送出", () => {
    for (const x of [{ freq: "daily", time: "" }, { freq: "daily", time: "24:00" }, { freq: "daily", time: "9:00" }, { freq: "hourly", minute: "60" }, { freq: "hourly", minute: "" }, { freq: "custom", cron: "0 9 * *" }, { freq: "custom", cron: "0 9 * * MON" }, { freq: "custom", cron: "@daily" }] as Partial<ScheduleForm>[]) {
      expect(checkSchedule(form(x)).cron, JSON.stringify(x)).not.toBeNull();
    }
    expect(Object.values(checkSchedule(form())).every((v) => v === null)).toBe(true);
  });
});

describe("排程的表單", () => {
  it("上限與 proto 相同；空白、過長、不允許的字元", () => {
    expect(protoRs).toMatch(/MAX_TEXT: usize = (?:8192|8 \* 1024);/);
    expect(protoRs).toMatch(/MAX_CRON: usize = 120;/);
    expect(checkSchedule(form({ text: "a".repeat(SCHEDULE_TEXT_MAX) })).text).toBeNull();
    // 3 bytes 一個字：2731 字 = 8193 bytes
    expect(checkSchedule(form({ text: "字".repeat(2731) })).text).not.toBeNull();
    expect(checkSchedule(form({ text: " \n" })).text).toBe("不可空白");
    expect(checkSchedule(form({ text: "a\u202eb" })).text).not.toBeNull();
    expect(checkSchedule(form({ title: "" })).title).not.toBeNull();
    expect(checkSchedule(form({ agent: "" })).agent).not.toBeNull();
  });

  it("名稱與內容先轉成 NFC 再檢查、送出", () => {
    const f = form({ title: "cafe\u0301", text: "re\u0301sume\u0301" });
    expect(checkSchedule(f)).toMatchObject({ title: null, text: null });
    expect(scheduleBody(f, null)).toMatchObject({ title: "caf\u00e9", text: "r\u00e9sum\u00e9" });
  });

  it("送出的欄位：新增時沒有 id；修改時由清單的資料填回", () => {
    expect(scheduleBody(form(), null)).toEqual({ agent: "main", title: "晨間", text: "整理", cron: "0 9 * * *", same_chat: false, catch_up: true });
    const v = view({ cron: "5 0 * * 1-5", same_chat: true, catch_up: false });
    expect(scheduleBody(formOf(v), 7)).toEqual({ id: 7, agent: "main", title: "晨間", text: "整理", cron: "5 0 * * 1-5", same_chat: true, catch_up: false });
  });
});

describe("排程的清單", () => {
  it("等你啟用的在前，其他依下一次；喚醒分開並依對話", () => {
    const list = [view({ id: 1, next_ms: null, state: "paused" }), view({ id: 2, next_ms: 20 }), view({ id: 3, next_ms: 10 }), view({ id: 4, state: "proposed", next_ms: null }), view({ id: 5, kind: "wake", chat: "a", next_ms: 9 }), view({ id: 6, kind: "wake", chat: "b", next_ms: 1 }), view({ id: 7, kind: "wake", chat: "a", next_ms: 3 })];
    expect(sortSchedules(list).map((s) => s.id)).toEqual([4, 3, 2, 1]);
    expect(wakesOf(list, "a").map((s) => s.id)).toEqual([7, 5]);
  });

  it("盯 MR 列在排程中，寫出對象；對象當成文字顯示", () => {
    const watch = view({ id: 9, kind: "watch", on: "reviewer alice", chat: "a", cron: null, next_ms: null });
    expect(sortSchedules([watch, view({ id: 1, next_ms: 5 })]).map((s) => s.id)).toEqual([1, 9]);
    expect(wakesOf([watch], "a")).toEqual([]);
    expect(watchText(watch)).toBe("等 alice 審查的 MR 有變動時");
    expect(watchText({ ...watch, on: "g/p!1, g/p!2" })).toBe("g/p!1, g/p!2 有變動時");
    expect(watchText({ ...watch, on: "g/p!1", pipelines: "failed" })).toBe("g/p!1 有變動或 pipeline 失敗時");
    expect(watchText({ ...watch, on: "g/p!1", pipelines: "all" })).toBe("g/p!1 有變動或 pipeline 結束時");
    expect(watchText({ ...watch, on: "g/p!1", pipelines: "constructor" })).toBe("g/p!1 有變動時");
    expect(watchText({ ...watch, on: "g/p\u202e!1" })).not.toContain("\u202e");
    expect(watchText(view())).toBeNull();
  });

  it("狀態與上一次的結果", () => {
    expect(stateOf(view()).label).toBe("啟用中");
    expect(stateOf(view({ state: "paused" })).label).toBe("已暫停");
    expect(stateOf(view({ state: "proposed" })).label).toBe("等你啟用");
    expect(lastOf(view())).toBeNull();
    expect(lastOf(view({ last_result: "started", last_chat_state: "waiting" }))?.label).toBe("等你回答");
    expect(["started", "done", "failed", "missed", "skipped"].map((r) => lastOf(view({ last_result: r }))?.label)).toEqual(["執行中", "完成", "失敗", "錯過", "略過"]);
    expect(["started", "done", "failed", "missed", "skipped"].map((r) => lastChat(view({ last_result: r, last_chat: "c1" })))).toEqual(["c1", "c1", "c1", null, null]);
    // 開始不了：沒有對話可連
    expect(lastChat(view({ last_result: "failed" }))).toBeNull();
  });
});
