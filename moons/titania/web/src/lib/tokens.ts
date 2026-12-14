// 建立 token 的連結：帶入名稱、說明與 uran 需要的最小權限 (使用者仍要在對方頁面確認後建立)

/** GitLab bot token 的 scope：To-Do、留言、MR、Issue 都走 REST API，clone 與 push 走 git over HTTPS，`api` 都涵蓋 */
export const GITLAB_SCOPES = ["api"] as const;

/**
 * GitLab 建立 personal access token 的網址 (`/-/user_settings/personal_access_tokens`，14.1 起可預填 name、scopes)。
 * `gitlab.url` 不是單純的 https 網址 (帳密、query、fragment、其他 scheme) 時為 null，不產生連結。
 * Fine-grained token 沒有預填的網址，只能在頁面上選。
 */
export function gitlabTokenUrl(base: string | null | undefined): string | null {
  const raw = (base ?? "").trim();
  if (raw === "") return null;
  let u: URL;
  try {
    u = new URL(raw);
  } catch {
    return null;
  }
  if (u.protocol !== "https:" || u.hostname === "" || u.username !== "" || u.password !== "" || u.search !== "" || u.hash !== "") return null;
  // 安裝在子路徑 (https://host/gitlab) 時保留路徑
  const path = u.pathname.replace(/\/+$/, "");
  const q = new URLSearchParams({ name: "uran-bot", description: "uran GitLab connector (oberon)" });
  return `${u.origin}${path}/-/user_settings/personal_access_tokens?${q.toString()}&scopes=${GITLAB_SCOPES.join(",")}`;
}

/**
 * GitHub fine-grained PAT 的範本網址：agent 只在 https://github.com 以 git over HTTPS clone、push (沒有 gh、api.github.com 不在白名單)，
 * 所以只要 Contents 讀寫；repository 由使用者在頁面上選。
 */
export const GITHUB_TOKEN_URL =
  "https://github.com/settings/personal-access-tokens/new?" + new URLSearchParams({ name: "uran agent", description: "uran agent: git clone and push over HTTPS", contents: "write" }).toString();
