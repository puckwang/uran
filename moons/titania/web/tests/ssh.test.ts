import { describe, expect, it } from "vitest";
import { errorText } from "../src/lib/coreText";
import { checkSshForm, checkSshUser, EMPTY_SSH, splitSshHost } from "../src/lib/ssh";

const ok = { user: "deploy", host: "prod.example.com", port: "22", name: "prod" };

describe("加入 SSH 主機的表單", () => {
  it("正確的輸入沒有錯誤", () => {
    expect(checkSshForm(ok, [])).toEqual({});
    expect(checkSshForm({ ...ok, host: "192.168.1.10", port: "2222" }, [])).toEqual({});
    expect(checkSshForm({ ...ok, host: "nas.lan" }, [])).toEqual({});
  });

  it("空白的表單每個必填欄位都有錯誤", () => {
    expect(Object.keys(checkSshForm(EMPTY_SSH, [])).sort()).toEqual(["host", "name", "user"]);
  });

  it("帳號不收 pattern 與選項", () => {
    for (const bad of ["", "*", "a?", "a,b", "!root", "-oProxyCommand", "a@b", "a b", "a".repeat(33), "root\n"]) expect(checkSshUser(bad), bad).not.toBeNull();
    for (const good of ["root", "a.b_c-d", "_svc", "a".repeat(32)]) expect(checkSshUser(good), good).toBeNull();
  });

  it("擋下本機、metadata、uran 內部的位址與不合規的主機、port", () => {
    for (const host of ["localhost", "127.0.0.1", "169.254.169.254", "10.231.0.10", "db.internal", "Prod.example.com", "*.example.com", "::1", "-x.example.com"]) expect(checkSshForm({ ...ok, host }, []).host, host).toBeTruthy();
    for (const port of ["", "0", "65536", "022", "2 2"]) expect(checkSshForm({ ...ok, port }, []), port).toEqual({ port: "1 到 65535" });
    expect(checkSshForm({ ...ok, port: "3128" }, []).host).toContain("3128");
  });

  it("名稱重複", () => {
    expect(checkSshForm(ok, [{ name: "prod", destinations: [], fingerprint: null, authorized_key: null }])).toEqual({ name: "已有 prod" });
  });

  it("主機欄位的 主機:port 拆開", () => {
    expect(splitSshHost({ ...ok, host: " prod.example.com:2222 " })).toEqual({ ...ok, port: "2222" });
    expect(splitSshHost(ok)).toEqual(ok);
    expect(splitSshHost({ ...ok, host: "::1" })).toEqual({ ...ok, host: "::1" });
  });

  it("core 的錯誤有中文", () => {
    expect(errorText("no SSH host key from this host; check the host and port, or use `uran ssh add`")).toContain("抓不到");
    expect(errorText("prod already exists; remove it first or choose another name")).toContain("已有 prod");
  });
});
