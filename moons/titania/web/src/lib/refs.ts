// Agent 列的相關檔案、commit、MR、Issue、網址 (docs/web/confirmations.md)：看得出是什麼就做成連結，其他照原文。純函式。

import { lines, splitPaths, wholePath, type FileRef } from "./filePath";
import { linkRefs } from "./gitlab";
import { chatGitlabBase, safeHref } from "./markdown";

export type Ref = { kind: "file"; text: string; file: FileRef } | { kind: "link"; text: string; href: string } | { kind: "text"; text: string };

export function refOf(text: string, gitlabUrl: unknown): Ref {
  const t = text.trim();
  const url = safeHref(t);
  if (url !== null) return { kind: "link", text: t, href: url };
  // 只有完整的 `group/project!12`：`!12` 看不出是哪個專案
  const [one, more] = linkRefs(t, chatGitlabBase(gitlabUrl), null, false);
  if (more === undefined && typeof one === "object") return { kind: "link", text: t, href: one.href };
  const whole = wholePath(t) ?? inline(t);
  return whole === null ? { kind: "text", text: t } : { kind: "file", text: t, file: whole };
}

/** 沒有副檔名的絕對路徑 */
function inline(t: string): FileRef | null {
  const [one, more] = splitPaths(t);
  return more === undefined && typeof one === "object" && one.text === t ? one.ref : null;
}

export const fileLabel = (f: FileRef): string => f.path.replace(/^\/workspace\//, "") + lines(f);
