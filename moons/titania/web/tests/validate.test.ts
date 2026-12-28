import { describe, expect, it } from "vitest";
import {
  checkAuditQuery,
  checkDomain,
  checkHttpsName,
  checkNoteBody,
  checkPackage,
  checkPassword,
  checkTaskBody,
  checkGitlabTitle,
  checkTaskTitle,
  checkUsername,
  exactPorts,
  nfc,
} from "../src/lib/validate";

const ok = (v: string | null) => expect(v).toBeNull();
const bad = (v: string | null) => expect(v).not.toBeNull();

describe("帳號與密碼", () => {
  it("帳號 [a-z][a-z0-9-]{2,31}", () => {
    for (const u of ["uran", "abc", "a-1", `a${"b".repeat(31)}`]) ok(checkUsername(u));
    for (const u of ["", "ab", "Uran", "1abc", "-abc", "ur an", "urän", `a${"b".repeat(32)}`, "uran\n"]) bad(checkUsername(u));
  });

  it("密碼 12 到 128 個字元，不含控制字元", () => {
    ok(checkPassword("a".repeat(12)));
    ok(checkPassword("a".repeat(128)));
    ok(checkPassword("😀".repeat(12))); // 以字元計，不是 UTF-16
    bad(checkPassword("a".repeat(11)));
    bad(checkPassword("a".repeat(129)));
    bad(checkPassword(`${"a".repeat(12)}\n`));
    bad(checkPassword(`${"a".repeat(12)}\u0000`));
  });
});

describe("任務", () => {
  it("標題 1 到 200 個字元", () => {
    ok(checkTaskTitle("修正登入流程"));
    ok(checkTaskTitle("字".repeat(200)));
    ok(checkTaskTitle("😀".repeat(200)));
    bad(checkTaskTitle(""));
    bad(checkTaskTitle("字".repeat(201)));
    ok(checkGitlabTitle("字".repeat(255)));
    bad(checkGitlabTitle("字".repeat(256)));
    bad(checkGitlabTitle(" "));
  });

  it("標題只有空白時拒絕 (與 proto 的 str::trim 相同)", () => {
    for (const s of [" ", "   ", "\u3000", "\u00A0 ", "\u2003\u3000", " ".repeat(200)]) {
      expect(checkTaskTitle(s)).toBe("不可只有空白");
    }
    // 前後有空白但有內容：通過
    ok(checkTaskTitle(" a "));
    ok(checkTaskTitle("\u3000修 bug"));
    // 零寬、BOM 不是空白 (以字元規則拒絕)
    expect(checkTaskTitle("\uFEFF")).toBe("不可包含零寬字元");
    expect(checkTaskTitle("\u200B")).toBe("不可包含零寬字元");
  });

  it("標題拒絕換行、控制、bidi、零寬字元與非 NFC", () => {
    for (const s of ["a\nb", "a\rb", "a\tb", "a\u202eb", "a\u2066b", "a\u200eb", "a\u061cb", "a\u200bb", "a\ufeffb", "a\u2060b", "é"]) {
      bad(checkTaskTitle(s));
    }
    ok(checkTaskTitle("é"));
  });

  it("內文 0 到 65536 bytes，允許 \\n、不允許 \\r", () => {
    ok(checkTaskBody(""));
    ok(checkTaskBody("第一行\n第二行"));
    ok(checkTaskBody("a".repeat(65536)));
    bad(checkTaskBody("a".repeat(65537)));
    // 中文一字 3 bytes：21845 字 = 65535 bytes，21846 字 = 65538 bytes
    ok(checkTaskBody("字".repeat(21845)));
    bad(checkTaskBody("字".repeat(21846)));
    bad(checkTaskBody("a\r\nb"));
    bad(checkTaskBody("a\tb"));
    bad(checkTaskBody("a\u202eb"));
  });

  it("稽核關鍵字 0 到 100 個字元", () => {
    ok(checkAuditQuery(""));
    ok(checkAuditQuery("x".repeat(100)));
    bad(checkAuditQuery("x".repeat(101)));
    bad(checkAuditQuery("a\nb"));
  });
});

describe("網域 (parse_web_domain)", () => {
  it("接受正規形式", () => {
    for (const d of ["example.com", "pypi.org", "xn--fiqs8s.example.tw", "api.example.co.uk", "internal.example.com", "localhost.example.com", "a-b.example.com"]) {
      ok(checkDomain(d));
    }
  });

  it("不替使用者修正：大寫、空白、前導點", () => {
    for (const d of ["Example.com", " example.com", "example.com ", ".example.com", ""]) bad(checkDomain(d));
  });

  it("拒絕危險或不合格的網域", () => {
    for (const d of [
      "com",
      "localhost",
      "example.com.",
      "[::1]",
      "co.uk",
      "com.tw",
      "nip.io",
      "10.0.0.1.nip.io",
      "x.sslip.io",
      "a..b",
      "-a.com",
      "a-.com",
      "a_b.com",
      "*.example.com",
      "example.com/path",
      "exa mple.com",
      "例子.com",
      `${"a".repeat(64)}.com`,
      "host.docker.internal",
      "printer.local",
      "router.home.arpa",
      "nas.lan",
      "x.localhost",
    ]) {
      bad(checkDomain(d));
    }
  });

  it("只寫 IP：那台的 80、443 (與 domain.rs 的測試相同)", () => {
    for (const d of ["192.168.1.10", "10.0.0.5"]) ok(checkDomain(d));
    for (const d of [
      ...["127.0.0.1", "127.9.9.9", "0.0.0.0", "169.254.169.254", "100.100.100.200", "224.0.0.1", "255.255.255.255", "10.231.0.5"],
      ...[".192.168.1.10", "192.168.1.10.", "192.168.1.010", "192.168.1.300", "192.168.1", "127.1", "0x7f.0.0.1", "2130706433", "192.168.1.0/24", "192.168.1.*", "::1", "１９２.168.1.10", "192.168.1.10\nexample.com"],
    ]) {
      bad(checkDomain(d));
    }
    expect(exactPorts("192.168.1.10")).toEqual([80, 443]);
    expect(exactPorts("a.example:22")).toEqual([22]);
    expect(exactPorts("a.example")).toBeNull();
  });

  it("host:port：單一主機的一個 TCP port，可用 IP 與內網名稱 (與 domain.rs 的測試相同)", () => {
    for (const d of ["prod.example.com:22", "192.168.1.10:22", "10.0.0.5:65535", "db.corp:1433", "nas.home.arpa:22", "example.com:443"]) ok(checkDomain(d));
    for (const d of [
      ...["a.example:", "a.example:0", "a.example:022", "a.example:65536", "a.example:+22", "a.example:22x", "a.example:22:22", "a.example: 22", ":22"],
      ...["a.example:3128", "a.example:5140", "audit.invalid:22", "portia:8443", "10.231.0.5:22", "portia.dns.podman:22"],
      ...["localhost:22", "x.localhost:22", "127.0.0.1:22", "0.0.0.0:22", "169.254.169.254:80", "100.100.100.200:80", "224.0.0.1:22"],
      ...["host.docker.internal:22", "host.containers.internal:22", "host.lima.internal:22", "host.orb.internal:22", "metadata.google.internal:80"],
      ...["0x7f.0.0.1:22", "2130706433:22", "127.1:22", "0177.0.0.1:22", "192.168.1.010:22", "[::1]:22", "192.168.1.0/24:22", "192.168.1.300:22"],
      ...[".example.com:22", "*.example.com:22", "com.tw:22", "10.0.0.1.nip.io:22", "db.internal:5432", "user@a.example:22", "a.example.:22", "A.example:22"],
    ]) {
      bad(checkDomain(d));
    }
  });

  it("總長 253", () => {
    const label = "a".repeat(63);
    const d253 = `${label}.${label}.${label}.${"a".repeat(57)}.com`; // 63*3+57+4 個點與 com = 253
    expect(d253.length).toBe(253);
    ok(checkDomain(d253));
    bad(checkDomain(`a${d253}`));
  });
});

describe("套件 (parse_package)", () => {
  it("npm", () => {
    for (const n of ["left-pad", "@types/node", "lodash.get", "@scope/*", "a~b", "JSONStream", "@Corp/UI"]) ok(checkPackage("npm", n));
    for (const n of ["", "a b", "a+b", "@corp%2fui", "%4aSONStream", "JSONStre\u0430m", "a".repeat(215)]) bad(checkPackage("npm", n));
  });

  it("nuget 與 pypi", () => {
    for (const n of ["Newtonsoft.Json", "requests", "zope.*", "my_pkg-1"]) {
      ok(checkPackage("nuget", n));
      ok(checkPackage("pypi", n));
    }
    for (const n of ["@scope/x", "a/b", "a~b", ""]) {
      bad(checkPackage("pypi", n));
      bad(checkPackage("nuget", n));
    }
    ok(checkPackage("pypi", "a".repeat(214)));
  });

  it("未知生態系", () => {
    bad(checkPackage("cargo", "serde"));
  });
});

describe("HTTPS 名稱 (proto 的 HttpsName)", () => {
  it("小寫英數與 -，頭尾不能是 -，不收 punycode", () => {
    for (const n of ["app", "a", "my-api-2", "1", "a".repeat(63)]) ok(checkHttpsName(n));
    for (const n of ["", "App", "a.b", "-a", "a-", "a_b", "xn--a", "a b", "a:80", "a/b", "é", "*", "a\n", "app.localhost", "a".repeat(64)]) bad(checkHttpsName(n));
  });
});

describe("看不見的字元", () => {
  it("與 proto 相同：tag 字元、行分隔、soft hyphen 拒絕", () => {
    for (const bad of ["a\u00ADb", "a\u2028b", "a\u2029b", "ok\u{E0001}\u{E0068}", "a\u3164b", "a\u2062b"]) {
      expect(checkTaskTitle(bad)).not.toBeNull();
    }
    expect(checkTaskTitle("\u2764\uFE0F")).toBeNull();
  });
});

describe("GitLab 的留言與描述", () => {
  it("上限以 UTF-8 bytes 計，可用換行與 tab，不可用零寬字元", () => {
    ok(checkNoteBody(""));
    ok(checkNoteBody("a\n\tb"));
    ok(checkNoteBody("a".repeat(65536)));
    // 21846 個中文字為 65538 bytes
    bad(checkNoteBody("中".repeat(21846)));
    bad(checkNoteBody("👩\u200d💻"));
    bad(checkNoteBody("a\u202eb"));
  });

  it("送出前轉成 NFC 就通過檢查", () => {
    for (const s of ["e\u0301", "\ufa0c", "\u1100\u1161"]) {
      bad(checkTaskBody(s));
      ok(checkTaskBody(nfc(s)));
    }
    // 不改其他字元：隱藏字元照樣擋下
    bad(checkTaskBody(nfc("a\u200bb")));
  });
});
