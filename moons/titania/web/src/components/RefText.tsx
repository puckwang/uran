// 文字中的 GitLab 參照 (`group/project!12`、`group/project#3`) 成為連結，其他照原文。
// 會產生連結，所以不能放在按鈕或另一個連結裡 (那裡用 Txt)。

import type { ReactNode } from "react";
import { linkRefs } from "../lib/gitlab";
import { useGitlabBase } from "../lib/gitlabUrl";
import { hostOf, useHost } from "../lib/hostScope";
import { clean } from "../lib/text";

interface Of {
  /** 文字所屬的項目：清單合併各台、外層沒有 ItemScope 時，用它那一台的 GitLab */
  of?: { host?: string } | null;
  /** 內容所屬的專案，只有編號的 `!12`、`#3` 也換 */
  project?: string | null;
}

function useLinked(text: string, { of, project = null }: Of): ReactNode[] {
  const base = useGitlabBase(hostOf(useHost(), of));
  return linkRefs(text, base, project, false).map((p, i) =>
    typeof p === "string" ? (
      p
    ) : (
      <a key={i} href={p.href} target="_blank" rel="noopener noreferrer">
        {p.text}
      </a>
    ),
  );
}

/** `text` 已經過 clean 或 cleanBlock。有連結時包成一個元素：放在 flex 裡不會被拆開 */
export function Refd({ text, ...of }: { text: string } & Of) {
  const parts = useLinked(text, of);
  return parts.length > 1 ? <span>{parts}</span> : <>{parts}</>;
}

/** 同 Txt，另外連結 GitLab 參照 */
export function RefText({ value, className, ...of }: { value: unknown; className?: string } & Of) {
  return <span className={className}>{useLinked(clean(value), of)}</span>;
}
