// 加入的主機：網址、API 路徑、項目的 key 與合併，兩台的同編號不會混在一起

import { describe, expect, it } from "vitest";
import { onHostAlerts, type Alert } from "../src/lib/alerts";
import { errorText, maybeApplied } from "../src/lib/coreText";
import { hostKey, hostOf, hostPath, rehost } from "../src/lib/hostScope";
import { joinByTime, joinChats, pageScope, tagged, unreadOf } from "../src/lib/hosts";
import { cameUp } from "../src/lib/hostUp";
import { spreadHosts } from "../src/components/HostBar";
import { hashOn, href, mergedPage, parseRoute, sideAt } from "../src/lib/router";
import { groupByTask } from "../src/lib/approvals";
import type { ChatView, HostView } from "../src/api/types";

const BAD = ["", ".", "..", "Build", "a/b", "a%2Fb", "../x", "-a", "1a", "a".repeat(33), "ａ", "a\n", "a?x"];

describe("主機的網址", () => {
  it("來回相同，這台電腦的網址不變", () => {
    for (const h of ["#/tasks?id=3", "#/chats/new?agent=main", "#/agents/main?section=tools", "#/settings/network", "#/audit/host?q=decoy"]) {
      expect(href(parseRoute(h))).toBe(h);
      const on = hashOn("build-box", h);
      expect(on).toBe(h.replace("#/", "#/h/build-box/"));
      expect(parseRoute(on)).toEqual({ ...parseRoute(h), host: "build-box" });
      expect(href(parseRoute(on))).toBe(on);
    }
  });

  it("名稱不合格時不當成主機，也不會變成這台電腦的項目", () => {
    for (const b of BAD) {
      const r = parseRoute(`#/h/${b}/tasks?id=3`);
      expect(r.host ?? null, b).toBeNull();
      expect(r.page, b).toBe("overview");
    }
    // 不能疊兩層
    expect(parseRoute("#/h/a/h/b/tasks?id=3")).toMatchObject({ page: "overview" });
  });
});

describe("右分割的 Thread 在另一台主機", () => {
  const ID = "0f8fad5b-d9cb-469f-a165-70867728950e";
  it("網址來回相同；格式不合時不開右分割", () => {
    for (const side of [`vm/${ID}`, `./${ID}`]) {
      const h = `#/chats/7c9e6679-7425-40de-944b-e07fc1f90ae7?side=${side}`;
      expect(parseRoute(h)).toMatchObject({ page: "chats", side });
      expect(href(parseRoute(h))).toBe(h);
    }
    for (const bad of [`../${ID}`, `/${ID}`, `a/b/${ID}`, `VM/${ID}`, `vm/${ID.toUpperCase()}`, "vm/", `vm%2F${ID}`]) expect(sideAt(bad), bad).toBeNull();
  });

  it("`host` 相對於所在的畫面：換到另一台的畫面後指的還是同一台", () => {
    for (const from of [null, "vm"]) {
      for (const to of [null, "vm", "lab"]) {
        for (const x of [{}, { host: "." }, { host: "lab" }]) expect(hostOf(to, rehost(x, from, to))).toBe(hostOf(from, x));
      }
    }
    const x: { id: number; host?: string } = { id: 1 };
    expect(rehost(x, "vm", "vm")).toEqual({ id: 1 });
    expect(rehost(x, null, "vm")).toEqual({ id: 1, host: "." });
  });
});

describe("主機的 API 路徑", () => {
  it("加在 /api/ 後面；不合格時丟出，不送到這台電腦", () => {
    expect(hostPath(null, "/api/tasks?q=")).toBe("/api/tasks?q=");
    expect(hostPath("build-box", "/api/tasks?q=")).toBe("/api/h/build-box/tasks?q=");
    for (const b of BAD.slice(1)) expect(() => hostPath(b, "/api/tasks"), b).toThrow();
    expect(() => hostPath("a", "/healthz")).toThrow();
  });
});

describe("這一頁屬於哪一台", () => {
  it("合在一起的頁依選的主機，其他的依網址", () => {
    expect(pageScope(parseRoute("#/approvals"), "a")).toEqual({ host: "a", solo: false });
    expect(pageScope(parseRoute("#/"), ".")).toEqual({ host: null, solo: true });
    expect(pageScope(parseRoute("#/"), "")).toEqual({ host: null, solo: false });
    // 單一項目只看網址，不受選擇影響
    expect(pageScope(parseRoute("#/h/b/agents"), "a")).toEqual({ host: "b", solo: false });
    expect(pageScope(parseRoute("#/agents"), "a")).toEqual({ host: null, solo: false });
  });
});

describe("合併", () => {
  it("同編號、同名的 key 不同", () => {
    expect(new Set([hostKey(null, 12), hostKey("a", 12), hostKey("b", 12)]).size).toBe(3);
    expect(hostKey(undefined, 12)).toBe("12");
    const rows = [{ id: 1, task_id: 12 }, ...tagged("a", [{ id: 1, task_id: 12 }, { id: 2, task_id: 12 }])];
    expect(groupByTask(rows).map((g) => g.items.length)).toEqual([1, 2]);
  });

  it("多台時新的在前，一台時照原本的順序", () => {
    const join = joinByTime<{ t: number }>((x) => x.t);
    expect(join([{ host: null, data: [{ t: 1 }, { t: 5 }] }])).toEqual([{ t: 1 }, { t: 5 }]);
    expect(join([{ host: null, data: [{ t: 5 }, { t: 1 }] }, { host: "a", data: [{ t: 3 }] }])).toEqual([{ t: 5 }, { t: 3, host: "a" }, { t: 1 }]);
    const chat = (id: string, updated_ms: number) => ({ id, updated_ms }) as ChatView;
    expect(joinChats([{ host: null, data: { chats: [chat("x", 1)], truncated: false } }, { host: "a", data: { chats: [chat("y", 2)], truncated: true } }])).toEqual({ chats: [{ id: "y", updated_ms: 2, host: "a" }, { id: "x", updated_ms: 1 }], runs: [], truncated: true });
  });
});

describe("其他主機的待辦", () => {
  const a = (more: Partial<Alert>): Alert => ({ key: "k", tone: "warn", at: null, text: "x", go: null, ...more });
  it("連到那一台；設定只能看，遷移不能在這裡套用", () => {
    const [q, s, m, d] = onHostAlerts("a", [a({ go: { label: "回答", to: "#/tasks?id=3" } }), a({ go: { label: "設定", to: "#/settings/secrets" } }), a({ migrate: true, sticky: true }), a({ tone: "bad", ack: "default" })]);
    expect(q).toMatchObject({ key: "a/k", host: "a", go: { label: "回答", to: "#/h/a/tasks?id=3" } });
    expect(s!.go).toEqual({ label: "查看", to: "#/h/a/settings/secrets" });
    expect(m).toEqual({ key: "a/k", tone: "warn", at: null, text: "x", host: "a", go: { label: "查看", to: "#/h/a/settings/general" } });
    expect(d!.ack).toBe("default");
    // 由 manager 加密才能自動解鎖：指令要帶那台的名稱
    expect(onHostAlerts("a", [a({ text: "Secret 還沒加密：在終端機執行 uran encrypt on" })])[0]!.text).toBe("Secret 還沒加密：在 manager 的終端機執行 uran encrypt on --host a");
  });
});

describe("主機的錯誤", () => {
  it("說明是哪一台；結果不明時不說成失敗", () => {
    expect(errorText("old-mac: cannot connect: Connection refused")).toBe("連不上 old-mac：Connection refused");
    // 主機列與錯誤訊息都說明怎麼處理 (host_link.rs 的 NOT_LIMITED)
    const key = "that computer has this key in ~/.ssh/authorized_keys without command=; delete that line there, then run the `uran host allow` command there and the lines it prints";
    expect(errorText(key)).toContain("再執行 uran host allow");
    expect(errorText(`old-mac: cannot connect: ${key}`)).toBe(`連不上 old-mac：${errorText(key)}`);
    expect(errorText("the secrets and keys of a cannot be changed from here unless its settings follow this computer; which ones exist is changed here")).toContain("a 的 Secret 與金鑰不能從這裡改");
    expect(errorText("the secrets of this uran are locked after a restart: enter the recovery code (uran encrypt unlock)")).toContain("鎖著，沒有寫入");
    expect(errorText("the settings of a cannot be changed from here; if they follow this computer, change them here instead")).toContain("a 的設定不能從這裡改");
    expect(errorText("the settings here follow mac; change them there")).toBe("設定跟著 mac，請到 mac 改");
    expect(errorText("the settings here follow another computer; change them there")).toBe("設定跟著另一台電腦，請到被跟著的電腦改");
    const unknown = "a did not answer in time, so the result is unknown; check there before trying again";
    expect(maybeApplied(unknown)).toBe(true);
    expect(errorText(unknown)).toContain("可能已");
    expect(maybeApplied("a: the connection was lost; try again")).toBe(false);
  });
});

describe("看全部或看一台", () => {
  it("合在一起的頁不帶主機；log 與由項目連到的稽核只看那一台", () => {
    for (const h of ["#/", "#/tasks", "#/approvals", "#/system", "#/system?view=map", "#/usage", "#/schedules", "#/audit", "#/audit/tools", "#/usage?agent=dev", "#/chats?q=x", "#/audit/hosts?outcome=blocked", "#/audit/tools?q=x&all=1"]) {
      expect(mergedPage(parseRoute(h)), h).toBe(true);
      expect(hashOn("vm", h), h).toBe(href(parseRoute(h)));
    }
    for (const h of ["#/audit/daemon", "#/audit/runs", "#/audit/tasks?q=task%3D5", "#/settings/network", "#/agents"]) {
      expect(mergedPage(parseRoute(h)), h).toBe(false);
      expect(hashOn("vm", h), h).toBe(h.replace("#/", "#/h/vm/"));
    }
    expect(pageScope(parseRoute("#/audit/tasks?q=task%3D5"), "vm")).toEqual({ host: null, solo: true });
  });

  it("只加入一台、名稱 16 字以內、視窗夠寬才展開；輸入框一律下拉", () => {
    expect(spreadHosts(["puck-debian"], true, "filter")).toBe(true);
    expect(spreadHosts(["a".repeat(16)], true, "title")).toBe(true);
    expect(spreadHosts(["a".repeat(17)], true, "title")).toBe(false);
    expect(spreadHosts(["vm"], false, "title")).toBe(false);
    expect(spreadHosts(["vm", "nas"], true, "title")).toBe(false);
    expect(spreadHosts(["vm"], true, "composer")).toBe(false);
  });
});

it("重新連上的主機：第一次看到的與一直連著的不算", () => {
  const was = new Map([["a", "retrying"], ["b", "connected"], ["c", "connected"]]);
  const now = [{ name: "a", state: "connected" }, { name: "b", state: "connected" }, { name: "c", state: "retrying" }, { name: "d", state: "connected" }];
  expect(cameUp(was, now)).toEqual(["a"]);
});

it("讀不到的主機：斷線、讀取失敗、讀取中；讀到過的標為不是最新的", () => {
  const h = (state: string) => ({ name: "vm", destination: "p@vm", state, unsent: 0 }) as unknown as HostView;
  expect(unreadOf({ data: 1, error: null }, h("connected"), 0)).toBeNull();
  expect(unreadOf(undefined, h("connected"), 0)).toMatchObject({ why: "loading", stale: false });
  expect(unreadOf({ data: 1, error: "x" }, h("connected"), 0)).toMatchObject({ why: "failed", stale: true });
  expect(unreadOf({ data: null, error: "x" }, h("retrying"), 0)).toMatchObject({ why: "down", stale: false });
});
