import { describe, expect, it } from "vitest";
import compose from "../../../../runtime/compose.yml?raw";
import { serviceEnv, serviceInfo } from "../src/lib/services";

describe("服務的說明", () => {
  it("compose 的每個服務都有用途、做什麼、為什麼與網路", () => {
    const names = [...compose.slice(compose.indexOf("\nservices:"), compose.indexOf("\nnetworks:")).matchAll(/^ {2}([a-z-]+):/gm)].map((m) => m[1]!);
    expect(names).toContain("egress-components");
    for (const n of names) {
      const s = serviceInfo(n);
      expect(s, n).not.toBeNull();
      for (const text of Object.values(s!)) expect(text, n).not.toBe("");
    }
  });
  it("網路的說明與 compose 相同：接 outbound 的才能連外", () => {
    const body = compose.slice(compose.indexOf("\nservices:"), compose.indexOf("\nnetworks:"));
    for (const block of body.split(/\n(?= {2}[a-z-]+:\n)/).slice(1)) {
      const name = /^ {2}([a-z-]+):/.exec(block)![1]!;
      const net = serviceInfo(name)!.net;
      // outbound 在它執行的主機上是沒有對外路由的網路 (compose.environments.yml)
      if (name === "uplink") expect(net).toBe("只有內部網路，不能直接連外");
      else if (/^ {4}networks:(?: \[|\n {6})outbound\b/m.test(block)) expect(net, name).toBe("可以連外");
      else if (/^ {4}network_mode: "?none/m.test(block)) expect(net, name).toMatch(/^沒有網路/);
      else expect(net, name).toBe("只有內部網路，不能直接連外");
    }
  });
  it("每個環境的 agent 與簽章容器共用說明", () => {
    expect(serviceInfo("agent-env-web")).toBe(serviceInfo("agent"));
    expect(serviceInfo("ssh-default")!.about).toContain("SSH 私鑰");
    expect(serviceEnv("agent")).toEqual({ kind: "agent", env: "default" });
    expect(serviceEnv("ssh-web")).toEqual({ kind: "ssh", env: "web" });
    expect(serviceEnv("agent-edit")).toBeNull();
  });
  it("不認得的名稱沒有說明 (大小寫、前後空白、原型的鍵)", () => {
    for (const n of ["", "Egress", " egress", "egress ", "nginx", "agent-env-", "agent-env-Web", "agent-env-a/b", "ssh-", "ssh-A", "__proto__", "constructor", "toString", "hasOwnProperty"]) expect(serviceInfo(n), n).toBeNull();
  });
});
