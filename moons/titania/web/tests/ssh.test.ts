import { describe, expect, it } from "vitest";
import { errorText } from "../src/lib/coreText";
import { checkPrivateKey, checkSshForm, checkSshUser, EMPTY_SSH, splitSshHost, sshFormOf } from "../src/lib/ssh";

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
    expect(checkSshForm(ok, [{ name: "prod", destinations: [], fingerprint: null, authorized_key: null, host_fingerprints: [] }])).toEqual({ name: "已有 prod" });
  });

  it("主機欄位的 主機:port 拆開", () => {
    expect(splitSshHost({ ...ok, host: " prod.example.com:2222 " })).toEqual({ ...ok, port: "2222" });
    expect(splitSshHost(ok)).toEqual(ok);
    expect(splitSshHost({ ...ok, host: "::1" })).toEqual({ ...ok, host: "::1" });
  });

  it("修改時的表單由目的地拆出；多個目的地不能改", () => {
    const key = { name: "prod", fingerprint: null, authorized_key: null, host_fingerprints: [] };
    expect(sshFormOf({ ...key, destinations: ["deploy@prod.example.com:2222"] })).toEqual({ ...ok, port: "2222" });
    expect(sshFormOf({ ...key, destinations: ["a@x.example:22", "b@x.example:22"] })).toBeNull();
  });

  it("貼上的私鑰", () => {
    const file = "-----BEGIN OPENSSH PRIVATE KEY-----\r\nb3BlbnNzaA==\r\n-----END OPENSSH PRIVATE KEY-----\n";
    expect(checkPrivateKey(file)).toBeNull();
    expect(checkPrivateKey(" ")).toContain("請貼上");
    expect(checkPrivateKey("-----BEGIN RSA PRIVATE KEY-----\nAAAA\n-----END RSA PRIVATE KEY-----")).toContain("ssh-keygen -p");
    for (const bad of ["ssh-ed25519 AAAA", file.slice(0, 50), file.replace("b3Bl", "密")]) expect(checkPrivateKey(bad), bad).toContain("BEGIN");
    expect(checkPrivateKey(file.replace("b3Bl", "A".repeat(5200)))).toContain("5 KiB");
  });

  it("core 的錯誤有中文", () => {
    for (const e of ["the key has a passphrase, which the signing container cannot ask for; use a dedicated key without one", "the private key is incomplete or damaged; copy the whole file", "other already uses this key in default", "nothing changed: x"]) expect(errorText(e), e).toMatch(/[一-龥]/);
    expect(errorText("no SSH host key from this host; check the host and port, or use `uran ssh add`")).toContain("抓不到");
    expect(errorText("prod already exists; remove it first or choose another name")).toContain("已有 prod");
  });
});
