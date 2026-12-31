import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { RefText } from "../src/components/RefText";
import { setGitlabUrl } from "../src/lib/gitlabUrl";
import { HostContext } from "../src/lib/hostScope";

const show = (value: string, host: string | null = null) => renderToStaticMarkup(createElement(HostContext.Provider, { value: host }, createElement(RefText, { value })));

describe("文字中的 GitLab 參照", () => {
  beforeEach(() => setGitlabUrl(null, "https://gitlab.example.com/"));
  afterEach(() => vi.restoreAllMocks());

  it("只連結完整的參照，其他照原文並跳脫", () => {
    expect(show("看g/p!12的修改、!3、@bob <b>")).toBe('<span>看<a href="https://gitlab.example.com/g/p/-/merge_requests/12" target="_blank" rel="noopener noreferrer">g/p!12</a>的修改、!3、@bob &lt;b&gt;</span>');
    expect(show("g/p\u202e!12")).not.toContain("<a ");
  });
  it("各主機用自己的 GitLab；沒有設定或網址不能用時照原文", () => {
    expect(show("g/p!12", "lab")).toBe("<span>g/p!12</span>");
    setGitlabUrl("lab", "https://other.example");
    expect(show("g/p!12", "lab")).toContain('href="https://other.example/g/p/-/merge_requests/12"');
    // 合併各台的清單：依項目自己的主機
    expect(renderToStaticMarkup(createElement(RefText, { value: "g/p!12", of: { host: "lab" } }))).toContain("https://other.example/");
    setGitlabUrl(null, "javascript:alert(1)");
    expect(show("g/p!12")).toBe("<span>g/p!12</span>");
  });
});
