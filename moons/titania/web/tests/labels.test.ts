import { describe, expect, it } from "vitest";
import { containerLabel, isBadOutcome, loginEventText, originText, outcomeText, summaryFields } from "../src/lib/labels";
import { endAt } from "../src/lib/format";
import { checkMinutes } from "../src/lib/validate";
import { domainCovered } from "../src/lib/environments";
import { blockedByAllowlist, lookalikeDomain, versionOf } from "../src/pages/Audit";
import { systemHealth } from "../src/pages/Overview";

describe("稽核的顯示", () => {
  it("summary 的欄位：同名取第一個，沒有 = 的略過", () => {
    const f = summaryFields("actor=uran reason=idle via=web reason=user junk =x");
    expect(f.get("actor")).toBe("uran");
    expect(f.get("reason")).toBe("idle");
    expect(f.get("via")).toBe("web");
    expect(f.has("junk")).toBe(false);
    expect(f.has("")).toBe(false);
  });

  it("登入、登出事件的中文", () => {
    const f = (s: string) => summaryFields(s);
    expect(loginEventText("web_login", f("actor=uran"))).toBe("登入");
    expect(loginEventText("web_login_failed", f("user=mallory failures=5"))).toBe("登入失敗");
    expect(loginEventText("web_logout", f("actor=uran"))).toBe("登出");
    expect(loginEventText("web_logout", f("reason=user"))).toBe("登出");
    expect(loginEventText("web_logout", f("reason=idle"))).toBe("閒置登出");
    expect(loginEventText("web_logout", f("reason=expired"))).toBe("到期登出");
    expect(loginEventText("web_logout", f("reason=others count=3"))).toBe("登出其他 session ×3");
    expect(loginEventText("web_logout", f("reason=others count=x"))).toBe("登出其他 session");
    // 不認得的原因、事件以清洗後的原文顯示
    expect(loginEventText("web_logout", f("reason=a\u202eb"))).toBe("登出 (a�b)");
    expect(loginEventText("web_x\u200b", f(""))).toBe("web_x�");
  });

  it("主機稽核的來源：伺服器的 origin 優先，否則同 core 的判斷", () => {
    const f = (s: string) => summaryFields(s);
    expect(originText("settings_changed", f("via=web actor=uran"))).toBe("WebUI");
    expect(originText("web_csp_violation", f(""))).toBe("WebUI");
    expect(originText("task", f("actor=auto-1"))).toBe("daemon");
    expect(originText("task", f("actor=user"))).toBe("CLI");
    // 大小寫不同不算 (與 core 相同，位元組完全相等)
    expect(originText("settings_changed", f("via=WEB"))).toBe("CLI");
    expect(originText("settings_changed", f("via=web"), "cli")).toBe("CLI");
    expect(originText("task", f(""), "daemon")).toBe("daemon");
  });

  it("結果的中文與拒絕原因", () => {
    expect(outcomeText("ok")).toBe("成功");
    expect(outcomeText("failed")).toBe("失敗");
    expect(outcomeText("blocked")).toBe("封鎖");
    expect(outcomeText("allow")).toBe("放行");
    expect(outcomeText("deny:not-allowlisted")).toBe("拒絕：不在白名單");
    expect(outcomeText("deny:unattributed-request")).toBe("拒絕：無法辨識的請求");
    expect(outcomeText("deny:no-upstream-route")).toBe("拒絕：沒有對應的上游");
    expect(outcomeText("deny:x\u202e")).toBe("拒絕：x�");
    expect(outcomeText("deny:__proto__")).toBe("拒絕：__proto__");
    expect(outcomeText("toString")).toBe("toString");
    expect(outcomeText("failed:upstream-auth-failed")).toBe("失敗：上游拒絕憑證");
    expect(outcomeText("failed:constructor")).toBe("失敗：constructor");
    expect(isBadOutcome("failed:http-404")).toBe(true);
    expect(isBadOutcome("failed") && isBadOutcome("blocked") && isBadOutcome("deny:x")).toBe(true);
    expect(isBadOutcome("ok") || isBadOutcome("allowed") || isBadOutcome("allow")).toBe(false);
  });

  it("容器狀態的中文", () => {
    expect(containerLabel("running")).toEqual({ text: "執行中", tone: "ok" });
    expect(containerLabel("exited")).toEqual({ text: "已停止", tone: "bad" });
    expect(containerLabel("constructor")).toEqual({ text: "constructor", tone: "off" });
  });
});

describe("一鍵允許的條件", () => {
  it("仿冒網域的標示：含 xn-- (不分大小寫) 或非 ASCII 字元", () => {
    for (const d of ["xn--pple-43d.com", "XN--pple-43d.com", "a.xn--fiqs8s", "аpple.com", "exa\u200bmple.com"]) expect(lookalikeDomain(d), d).toBe(true);
    for (const d of ["github.com", "x-n.example.com", "xn-.example.com", "pypi.org"]) expect(lookalikeDomain(d), d).toBe(false);
  });
  it("網站：可以加入白名單的列 (80、443 加網域；其他 port 與 IP 加 host:port)", () => {
    expect(blockedByAllowlist("github.com:443", "CONNECT")).toEqual({ domain: "github.com" });
    expect(blockedByAllowlist("github.com:443", "GET")).toEqual({ domain: "github.com" });
    expect(blockedByAllowlist("github.com:80", "GET")).toEqual({ domain: "github.com" });
    // http 沒有寫 port 為 80
    expect(blockedByAllowlist("github.com", "GET")).toEqual({ domain: "github.com" });
    // CONNECT 的其他 port、IP：加 host:port
    expect(blockedByAllowlist("github.com:22", "CONNECT")).toEqual({ domain: "github.com:22" });
    expect(blockedByAllowlist("github.com:80", "CONNECT")).toEqual({ domain: "github.com:80" });
    expect(blockedByAllowlist("192.168.1.10:443", "CONNECT")).toEqual({ domain: "192.168.1.10:443" });
    expect(blockedByAllowlist("192.168.1.10:8080", "GET")).toEqual({ domain: "192.168.1.10:8080" });
    expect(blockedByAllowlist("192.168.1.10", "GET")).toEqual({ domain: "192.168.1.10:80" });
    expect(blockedByAllowlist("nas.lan", "GET")).toEqual({ domain: "nas.lan:80" });
    expect(blockedByAllowlist("github.com:8080", "POST")).toEqual({ domain: "github.com:8080" });
    // 本機、metadata、uran 內部不提供
    for (const [h, m] of [
      ["169.254.169.254:80", "CONNECT"],
      ["127.0.0.1:22", "CONNECT"],
      ["audit.invalid:5140", "CONNECT"],
      ["db.internal:5432", "CONNECT"],
      ["169.254.169.254", "GET"],
      ["127.0.0.1:8080", "GET"],
      ["10.231.0.5:8080", "GET"],
      ["github.com", "CONNECT"],
    ] as const) {
      expect("why" in blockedByAllowlist(h, m), `${h} ${m}`).toBe(true);
    }
    // 不是網域 (Squid 的不完整請求、IP、大寫)：不提供
    expect("why" in blockedByAllowlist("error:transaction-end-before-headers", "-")).toBe(true);
    expect("why" in blockedByAllowlist("GitHub.com:443", "CONNECT")).toBe(true);
    expect("why" in blockedByAllowlist("[::1]:443", "CONNECT")).toBe(true);
  });

  it("網域是否已在白名單 (含子網域的項目也涵蓋網域本身；不可只比對字尾)", () => {
    const list = [
      { domain: "api.example.com", include_subdomains: false },
      { domain: ".crates.io", include_subdomains: true },
    ];
    expect(domainCovered("api.example.com", list)).toBe(true);
    expect(domainCovered("x.api.example.com", list)).toBe(false);
    expect(domainCovered("crates.io", list)).toBe(true);
    // 只寫 IP 的項目涵蓋它的 80、443，不含其他 port
    const ip = [{ domain: "10.0.0.5", include_subdomains: false, paused: false }];
    expect(domainCovered("10.0.0.5:80", ip)).toBe(true);
    expect(domainCovered("10.0.0.5:8080", ip)).toBe(false);
    expect(domainCovered("10.0.0.50:80", ip)).toBe(false);
    expect(domainCovered("static.crates.io", list)).toBe(true);
    expect(domainCovered("evilcrates.io", list)).toBe(false);
    expect(domainCovered("example.com", list)).toBe(false);
    expect(domainCovered("a.com", null)).toBe(false);
  });

  it("套件的版本欄只留版本", () => {
    expect(versionOf("download 1.3.0")).toBe("1.3.0");
    expect(versionOf("metadata -")).toBe("—");
    expect(versionOf("2.0.0")).toBe("2.0.0");
    expect(versionOf("")).toBe("—");
  });
});

describe("auto、學習模式、系統狀態", () => {
  it("分鐘數只收半形整數 1..=max", () => {
    expect(checkMinutes("1", 60)).toBeNull();
    expect(checkMinutes("60", 60)).toBeNull();
    for (const bad of ["0", "61", "", "１", "1.0", " 1", "+1", "1e1", "00061"]) expect(checkMinutes(bad, 60), bad).not.toBeNull();
    expect(checkMinutes("1440", 1440)).toBeNull();
  });

  it("結束時間：同一天只有時:分，跨日加月/日", () => {
    const now = new Date(2026, 11, 3, 19, 22, 40).getTime();
    expect(endAt(30, now)).toBe("19:52");
    expect(endAt(38, now)).toBe("20:00");
    expect(endAt(158, now)).toBe("22:00");
    expect(endAt(280, now)).toBe("12/04 00:02");
    expect(endAt(1440, now)).toBe("12/04 19:22");
  });

  it("系統 widget 的狀態取最嚴重的", () => {
    expect(systemHealth(0, [10, 20, null])).toEqual({ tone: "ok", text: "正常" });
    // 預設門檻 70%、85% (四捨五入到整數後比較)；可在系統 widget 的齒輪調整
    expect(systemHealth(0, [10, 69.4])).toEqual({ tone: "ok", text: "正常" });
    expect(systemHealth(0, [10, 69.5])).toEqual({ tone: "warn", text: "用量偏高" });
    expect(systemHealth(0, [10, 84.4])).toEqual({ tone: "warn", text: "用量偏高" });
    expect(systemHealth(0, [10, 84.6])).toEqual({ tone: "bad", text: "用量過高" });
    expect(systemHealth(0, [10, 84.6], { warn: 90, bad: 95 })).toEqual({ tone: "ok", text: "正常" });
    expect(systemHealth(2, [10])).toEqual({ tone: "bad", text: "2 個服務停止" });
  });
});
