import { describe, expect, it } from "vitest";
import { serviceAbout } from "../src/lib/services";

describe("服務的說明", () => {
  it("已知的服務與 agent 容器", () => {
    expect(serviceAbout("egress")).toContain("Squid");
    expect(serviceAbout("portia")).toContain("npm、NuGet、PyPI");
    expect(serviceAbout("egress-oberon")).toContain("GitLab");
    expect(serviceAbout("oberon-github")).toContain("GitHub App");
    expect(serviceAbout("egress-github")).toContain("api.github.com");
    expect(serviceAbout("telemetry")).toBe(serviceAbout("audit"));
    expect(serviceAbout("agent")).toContain("Claude Code 在這裡執行");
    expect(serviceAbout("agent-env-web")).toBe(serviceAbout("agent"));
    expect(serviceAbout("agent-edit")).toContain("--edit-claude");
  });
  it("不認得的名稱沒有說明 (大小寫、前後空白、原型的鍵)", () => {
    for (const n of ["", "Egress", " egress", "egress ", "nginx", "agent-env-", "agent-env-Web", "agent-env-a/b", "__proto__", "constructor", "toString", "hasOwnProperty"]) expect(serviceAbout(n), n).toBeNull();
  });
});
