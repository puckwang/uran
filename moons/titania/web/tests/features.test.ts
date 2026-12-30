import { describe, expect, it } from "vitest";
import type { ConfigEntry, SettingValue } from "../src/api/types";
import { FEATURE_KEYS, featureState, SECTION_FEATURE, sectionShown, type Feature } from "../src/lib/features";
import { widgetShown } from "../src/lib/dashboard";
import { approveGroups, toggleGroup } from "../src/lib/modes";
import { errorText } from "../src/lib/coreText";
import { FORMS, needsStart, rowsOf } from "../src/lib/settings";

const state = (v: Record<string, SettingValue | null>) => featureState(Object.entries(v).map(([key, value]): ConfigEntry => ({ key, value, writable: true, pending: false })));

describe("可開關的功能", () => {
  it("「功能」頁列出每一個開關，別的分頁沒有", () => {
    const keys = Object.values(FEATURE_KEYS);
    expect(rowsOf(FORMS.features).map((r) => r.key)).toEqual(keys);
    // 流程、排程、遠端控制不必重啟
    expect(keys.filter(needsStart)).toEqual(["gitlab.enabled", "github.enabled", "db.enabled"]);
  });

  it("讀到設定之前都當作關著，讀取失敗時當作開著；只有 true 是開", () => {
    const none = featureState(null);
    expect([none.ready, none.on("flows"), none.setUp("flows")]).toEqual([false, false, false]);
    const failed = featureState(null, "請求失敗");
    expect([failed.ready, failed.on("flows"), failed.setUp("github")]).toEqual([false, true, true]);
    const s = state({ "flows.enabled": true, "schedules.enabled": false, "db.enabled": "true" });
    expect((["flows", "schedules", "db", "gitlab"] as Feature[]).map(s.on)).toEqual([true, false, false, false]);
  });

  it("預設開啟的開關：只有明確關掉才算關", () => {
    const key = "agent.browser_view";
    expect([featureState(null), featureState(null, "請求失敗"), state({}), state({ [key]: true })].map((s) => s.off(key))).toEqual([false, false, false, false]);
    expect(state({ [key]: false }).off(key)).toBe(true);
    expect(errorText("the browser view is turned off (agent.browser_view)")).toContain("瀏覽器畫面已關閉");
  });

  it("GitLab、GitHub 要先填好連線", () => {
    expect(state({ "gitlab.url": "https://g.example" }).setUp("gitlab")).toBe(false);
    expect(state({ "gitlab.url": "https://g.example", "gitlab.bot_username": "" }).setUp("gitlab")).toBe(false);
    expect(state({ "gitlab.url": "https://g.example", "gitlab.bot_username": "bot", "gitlab.projects": [], "gitlab.groups": [] }).setUp("gitlab")).toBe(false);
    expect(state({ "gitlab.url": "https://g.example", "gitlab.bot_username": "bot", "gitlab.projects": [], "gitlab.groups": ["g"] }).setUp("gitlab")).toBe(true);
    expect(state({ "github.app_id": 0, "github.repos": ["a/b"] }).setUp("github")).toBe(false);
    expect(state({ "github.app_id": 12, "github.repos": [], "github.owners": [] }).setUp("github")).toBe(false);
    expect(state({ "github.app_id": 12, "github.repos": ["a/b"] }).setUp("github")).toBe(true);
    expect(state({ "gitlab.enabled": true }).setUp("gitlab")).toBe(true);
    expect(state({}).setUp("flows")).toBe(true);
  });

  it("設定選單：關著的不列，正在看的那一頁除外", () => {
    const off = () => false;
    expect(sectionShown("general", "general", off)).toBe(true);
    for (const s of Object.keys(SECTION_FEATURE) as (keyof typeof SECTION_FEATURE)[]) {
      expect(sectionShown(s, "general", off), s).toBe(false);
      expect(sectionShown(s, s, off), s).toBe(true);
      expect(sectionShown(s, "general", () => true), s).toBe(true);
    }
  });

  it("總覽的 widget 與代核准的分組跟著 GitLab、GitHub", () => {
    const only = (...x: Feature[]) => (f: Feature) => x.includes(f);
    expect((["gitlab", "glmine", "glwatch", "system"] as const).map((w) => widgetShown(w, only()))).toEqual([false, false, false, true]);
    expect(widgetShown("glmine", only("gitlab"))).toBe(true);
    expect(approveGroups(only()).map((g) => g.label)).toEqual(["其他", "權限詢問"]);
    expect(approveGroups(only("gitlab")).map((g) => g.label)).toEqual(["GitLab", "Push", "其他", "權限詢問"]);
    // 只開 GitHub：開 PR、clone 共用 GitLab 的名稱，仍看得到、改得到；全選不動沒列出的
    const hub = approveGroups(only("github"));
    expect(hub.map((g) => g.label)).toEqual(["GitHub", "Push", "其他", "權限詢問"]);
    expect(hub[0]!.items.map((a) => a.value)).toEqual(["create_mr", "clone"]);
    expect(toggleGroup(["comment"], hub[0]!.items, true)).toEqual(["comment", "create_mr", "clone"]);
  });

  it("core 拒絕時的說明", () => {
    const text = (k: string) => `this feature is off (${k}.enabled = false); the user can turn it on in the WebUI under Settings > Features, or with \`uran config set ${k}.enabled true --yes\``;
    expect(errorText(text("flows"))).toBe("流程沒有開啟：到「設定 → 功能」開啟");
    expect(errorText(text("schedules"))).toBe("排程沒有開啟：到「設定 → 功能」開啟");
  });
});
