// 只能在終端機改的設定：指令的引號與資料目錄；不能在 Web 改的都有指令

import settingsRs from "../../../../core/src/commands/settings.rs?raw";
import { describe, expect, it } from "vitest";
import { FORMS, HELP, NOBODY, rowsOf, draftOf, draftText, toValue } from "../src/lib/settings";
import { arg, configGuide, confirmGuide, hostDirect, hostFollow, hostRemove, lit, secretUnset, withHome } from "../src/lib/terminal";

/** core 的級別表：網頁不能直接改的鍵 */
function levels(kind: "ReadOnly" | "Confirm"): string[] {
  return [...settingsRs.matchAll(/^ {4}\("([a-z0-9_.]+)", Level::(\w+)\),$/gm)].filter((m) => m[2] === kind).map((m) => m[1]!);
}

const host = (directs: string[]) => ({ name: "vm", destination: "me@vm:22", fingerprint: null, public_key: null, directs, egress: false });

describe("只能在終端機改的設定", () => {
  it("core 的級別表中唯讀的鍵都有指令，要確認的有確認的指令；ⓘ 不重複寫", () => {
    const ro = levels("ReadOnly");
    expect(ro).toContain("web.port");
    expect(ro).not.toContain("web.dev_port");
    for (const key of ro) {
      const g = configGuide(key, "x");
      expect(g?.steps[0]?.run, key).toMatch(/^uran /);
      expect(g!.effect.length, key).toBeGreaterThan(0);
      expect(HELP[key], key).not.toContain("終端機");
    }
    expect(levels("Confirm")).toEqual(["workspace", "gitlab.url"]);
    for (const key of levels("Confirm")) expect(confirmGuide(key).steps[0]!.run).toBe("uran confirm");
    // 可以在 Web 改的沒有；物件原型的名稱不會被當成設定
    for (const key of ["web.dev_port", "engine", "constructor", "__proto__", ""]) expect(configGuide(key, "x"), key).toBeNull();
  });

  it("帶入的值不會被 shell 解讀", () => {
    for (const v of ["a b", "$(id)", "`id`", "a;b", "a'b", '"', "a\nb", "*", "~", "a&b", "<x>", "#x", "!x", "\\", "", "ａ"]) expect(arg(v), v).toBe(lit(v));
    expect(lit("a'b; id")).toBe("'a'\\''b; id'");
    expect(arg("/home/me/.uran-2")).toBe("/home/me/.uran-2");
    expect(withHome("uran start", null)).toBe("uran start");
    expect(withHome("uran start", "/tmp/x $(id)")).toBe("URAN_HOME='/tmp/x $(id)' uran start");
    expect(configGuide("web.user", "a; rm -rf ~")!.steps[0]!.run).toBe("uran config set web.user 'a; rm -rf ~'");
    expect(secretUnset("x y").steps[0]!.run).toBe("uran secret unset 'x y'");
  });

  it("指令帶目前的值", () => {
    expect(configGuide("web.port", "1781")!.steps[0]!.run).toBe("uran config set web.port 1781 --yes");
    expect(configGuide("web.enabled", true)!.steps[0]!.run).toBe("uran config set web.enabled false");
    expect(configGuide("web.enabled", false)!.steps.map((s) => s.run)).toContain("uran config set web.enabled true --yes");
    expect(configGuide("agent.apt_packages", "ffmpeg\ngit")!.steps[0]!.run).toBe("uran config set agent.apt_packages 'ffmpeg git' --yes");
    expect(configGuide("agent.apt_packages", "")!.steps[0]!.run).toBe("uran config set agent.apt_packages 'ffmpeg' --yes");
  });

  it("主機連線的指令", () => {
    const run = (d: string[]) => hostDirect(host(d)).steps.map((s) => s.run);
    expect(run([])).toEqual(["uran host direct vm --agent main"]);
    expect(run(["a", "b"])).toEqual(["uran host direct vm --agent a --agent b", "uran host direct vm --stop"]);
    expect(run(["*"])[0]).toBe("uran host direct vm --all");
    expect(hostRemove(host([])).steps[0]!.run).toBe("uran host remove vm");
    expect(hostFollow("ssh-ed25519 AAAA uran-host-vm", "vm", false, "manager").steps[0]!.run).toBe("uran host allow 'ssh-ed25519 AAAA uran-host-vm'");
    expect(hostFollow("ssh-ed25519 AAAA uran-host-vm", "vm", true, "manager").steps[0]!.run).toBe("uran host allow 'ssh-ed25519 AAAA uran-host-vm' --follow");
  });
});

describe("沿用全域的清單設成沒有人", () => {
  const row = rowsOf(FORMS.queue).find((r) => r.key === "gitlab.mr.trigger_users")!;
  const read = (value: string[] | null) => draftOf(FORMS.queue, [{ key: row.key, value, writable: true, pending: false, proposed: null }])[row.key]!;
  it("沿用、沒有人、有人三種來回相同", () => {
    for (const v of [null, [], ["a", "b"]]) expect(toValue(row.kind, read(v))).toEqual({ value: v });
    expect(draftText(row.kind, read([]))).toBe("沒有人");
    expect(read([])).toBe(NOBODY);
  });
  it("不沿用的清單清空是空的清單", () => {
    expect(toValue({ t: "list" }, "")).toEqual({ value: [] });
    expect(toValue({ t: "list" }, NOBODY)).toHaveProperty("error");
  });
});
