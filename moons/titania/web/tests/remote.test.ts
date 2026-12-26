import { describe, expect, it } from "vitest";
import { remoteHref, remoteStep } from "../src/lib/remote";
import proto from "../../proto/src/agents.rs?raw";

describe("遠端控制", () => {
  it("core 的每個狀態都有自己的文字；要使用者做的附指令", () => {
    const list = /REMOTE_STATES: \[&str; \d+\] = \[([^\]]+)\]/.exec(proto)![1]!;
    const states = [...list.matchAll(/"([a-z]+)"/g)].map((m) => m[1]!);
    expect(states).toHaveLength(7);
    expect(new Set(states.map((s) => remoteStep("main", s).text)).size).toBe(7);
    expect(states.filter((s) => remoteStep("main", s).command)).toEqual(["login", "setup"]);
    expect(remoteStep("main", "setup").command).toBe("uran agent main --remote");
    expect(remoteStep("main", "constructor").text).toBe("啟動中");
  });
  it("只連到 claude.ai/code，其他的改用首頁", () => {
    expect(remoteHref("https://claude.ai/code?environment=env_1a")).toBe("https://claude.ai/code?environment=env_1a");
    for (const bad of [null, undefined, "", "javascript:alert(1)", "https://claude.ai.evil.com/code", "https://claude.ai/code@evil.com", "https://claude.ai/codex", "https://claude.ai/code/%2e%2e/x", "https://claude.ai/code/../x", "https://claude.ai/code\n//evil.com"]) expect(remoteHref(bad), String(bad)).toBe("https://claude.ai/code");
  });
});
