import { describe, expect, it } from "vitest";
import dashboardRs from "../../../../core/src/commands/web_dashboard.rs?raw";
import { href } from "../src/lib/router";
import { approvalRowLink, GITLAB_OP } from "../src/pages/OverviewWidgets";

describe("總覽的列", () => {
  it("待核准：有任務的開任務面板；不屬於任務的 (core 傳 0) 到核准頁", () => {
    expect(href(approvalRowLink(12))).toBe("#/?task=12");
    expect(href(approvalRowLink(0))).toBe("#/approvals");
  });

  it("GitLab widget：core 分類的每個操作與清單都有中文名稱", () => {
    const body = /fn gitlab_kind\([\s\S]*?\n}\n/.exec(dashboardRs)![0];
    // `"a" | "b" =>`：match 左邊的操作名稱 (右邊是種類)
    const ops = [...body.matchAll(/((?:"[a-z_]+"\s*\|?\s*)+)=>/g)].flatMap((m) => [...m[1]!.matchAll(/"([a-z_]+)"/g)].map((x) => x[1]!));
    expect(ops).toContain("comment_on");
    const kinds = ["mr", "issue"];
    expect([...ops, "list_mrs", "list_issues", "fetch_repo"].filter((o) => !kinds.includes(o) && !Object.hasOwn(GITLAB_OP, o))).toEqual([]);
  });
});
