import { describe, expect, it } from "vitest";
import restartRs from "../../../../core/src/commands/restart.rs?raw";
import type { RestartView } from "../src/api/types";
import { errorText } from "../src/lib/coreText";
import { asksFirst, restartBar, restarted, restartEffects } from "../src/lib/restart";
import { withoutTests } from "./rust";

const view = (v: Partial<RestartView> = {}): RestartView => ({ needed: false, updated: false, restart: true, phase: "idle", turns: 0, services: false, web: false, last: null, ...v });
const now = 10_000_000_000;

describe("重啟的橫幅", () => {
  it("沒有要套用的設定時不顯示", () => {
    expect(restartBar(null)).toBeNull();
    expect(restartBar(view())).toBeNull();
    expect(restartBar(view({ last: { at_ms: now, auto: false, error: null } }), now)).toBeNull();
  });
  it("依狀態", () => {
    expect(restartBar(view({ needed: true }))).toMatchObject({ kind: "needed", error: null });
    expect(restartBar(view({ needed: true, updated: true }))).toMatchObject({ kind: "needed", text: "uran 已更新，重啟後才會換成新版" });
    expect(restartEffects(view({ updated: true, turns: 1 }))[0]).toContain("新版的 uran");
    expect(restartBar(view({ needed: true, phase: "waiting", turns: 2 }))).toMatchObject({ kind: "waiting", text: expect.stringContaining("等 2 個") });
    expect(restartBar(view({ needed: true, phase: "running", turns: 2 }))).toMatchObject({ kind: "running" });
  });
  it("失敗的原因顯示 1 小時", () => {
    const last = { at_ms: now, auto: true, error: "boom" };
    expect(restartBar(view({ needed: true, last }), now + 3_599_999)).toMatchObject({ kind: "needed", error: "boom" });
    expect(restartBar(view({ last }), now + 3_599_999)).toEqual({ kind: "failed", error: "boom" });
    expect(restartBar(view({ last }), now + 3_600_000)).toBeNull();
  });
  it("影響", () => {
    expect(restartEffects(view({ turns: 3 }))[0]).toContain("3 個回合");
    expect(restartEffects(view({ services: true })).join()).toContain("重新登入");
    const moved = restartEffects(view({ services: true, web: true })).join();
    expect(moved).toContain("不會自動恢復");
    expect(moved).toContain("不能連外");
    expect(restartEffects(view()).join()).not.toContain("重新登入");
  });
  it("不必重啟：不說成重啟，按下就開始；會登出或斷線時才先確認", () => {
    const hot = (v: Partial<RestartView> = {}) => view({ needed: true, restart: false, turns: 2, ...v });
    expect(restartBar(hot())).toMatchObject({ kind: "needed", text: "有設定還沒套用" });
    for (const phase of ["waiting", "running"] as const) {
      expect(restartBar(hot({ phase }))).toMatchObject({ kind: "running", text: expect.stringContaining("套用中") });
    }
    expect([hot(), hot({ services: true }), hot({ web: true }), view({ needed: true })].map(asksFirst)).toEqual([false, true, true, true]);
    expect(restartEffects(hot({ services: true })).join()).toMatch(/不會中斷.*重新登入.*不能連外/);
    expect(restartEffects(hot({ web: true })).join()).toMatch(/密碼有變更：要重新登入/);
  });
  it("只在看到重啟進行後才說已生效", () => {
    const ok = view({ last: { at_ms: now, auto: false, error: null } });
    expect(restarted(view({ phase: "running" }), ok)).toBe(true);
    expect(restarted(view({ phase: "waiting" }), ok)).toBe(true);
    expect(restarted(null, ok)).toBe(false);
    expect(restarted(view(), ok)).toBe(false);
    // 等待中把設定改回原樣：last 是更早的那次
    expect(restarted(view({ phase: "waiting", last: ok.last }), ok)).toBe(false);
    expect(restarted(view({ phase: "waiting" }), view({ needed: true, last: ok.last }))).toBe(false);
    expect(restarted(view({ phase: "running" }), view({ last: { at_ms: now, auto: false, error: "x" } }))).toBe(false);
  });
});

describe("core 的錯誤訊息有中文", () => {
  const src = withoutTests(restartRs);
  for (const m of ["uran is about to restart to apply settings, so no new turn can start; try again after the restart, or cancel it on the System page", "no settings are waiting for a restart", "uran is restarting to apply settings; try again in a minute", "a restart is already running", "the restart has already started and cannot be canceled", "no restart is waiting", "the uran executable was moved or removed; run `uran start` in a terminal", "`uran start` ended without a result; see the daemon log"]) {
    it(m, () => {
      expect(src).toContain(m);
      expect(errorText(m)).not.toBeNull();
    });
  }
});
