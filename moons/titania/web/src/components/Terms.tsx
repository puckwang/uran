// 條款風險的警告 (判斷在 core，`GET /api/terms`)：A (OAuth 多人)、D (容器沒有 API key) 為紅色、不可關閉；
// C (OAuth 一人) 為灰色說明。條件解除後下一次讀取就消失。帳號以純文字顯示。

import { useHash } from "../lib/hosts";
import type { TermsView } from "../api/types";
import { TERMS_URL } from "../lib/alerts";
import { Callout } from "./Callout";
import { Txt } from "./ui";

/** Anthropic 的條款說明 (使用者點了才開；WebUI 不自行連線) */
export const LEGAL_URL = TERMS_URL;
/** 觸發者 (條款風險的對象) 在任務佇列的設定 */
export const GITLAB_SETTINGS = "#/settings/queue";

/** 停止處理 GitLab 任務 (A、D) */
export const termsStopped = (t: TermsView | null | undefined) => t?.level === "blocked" || t?.level === "key_missing";

export function LegalLink() {
  return (
    <a href={LEGAL_URL} target="_blank" rel="noopener noreferrer">
      條款說明
    </a>
  );
}

/** `single`：也顯示 C；`settings`：A 附「前往設定」(已在設定頁時不附) */
export function TermsCallout({ view, single = false, settings = true }: { view: TermsView | null | undefined; single?: boolean; settings?: boolean }) {
  const onHash = useHash();
  if (!view?.message) return null;
  if (termsStopped(view)) {
    const a = view.level === "blocked";
    return (
      <Callout
        kind="caution"
        actions={
          a && (
            <>
              <LegalLink />
              {settings && (
                <a className="btn sm" href={onHash(GITLAB_SETTINGS)}>
                  前往設定
                </a>
              )}
            </>
          )
        }
      >
        <Txt value={view.message} />
      </Callout>
    );
  }
  if (single && view.level === "single") {
    return (
      <Callout kind="note">
        <Txt value={view.message} />
      </Callout>
    );
  }
  return null;
}
