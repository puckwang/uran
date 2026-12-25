// 建立 token 的連結：帶入名稱、說明與 uran 需要的最小權限 (使用者仍要在對方頁面確認後建立)

/** GitLab fine-grained token 要勾的權限 (沒有預填的網址，顯示在提示裡由使用者在頁面上選) */
export const GITLAB_FINE_GRAINED = "To-Do 讀寫、Code、Merge Request、Work Item、Pipeline 讀與更新、Job 讀、Project 讀、Repository 讀、Branch 讀與建立、Commit 讀、Label 讀、Global Search、Member 讀、User 讀";

/**
 * GitLab 建立 personal access token 的網址 (`/-/user_settings/personal_access_tokens`)，只帶入 name、description：
 * 預設用 fine-grained token (不預選 legacy 的 scope；fine-grained 沒有預填權限的網址)。
 * `gitlab.url` 不是單純的 https 網址 (帳密、query、fragment、其他 scheme) 時為 null，不產生連結。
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
  return `${u.origin}${path}/-/user_settings/personal_access_tokens?${q.toString()}`;
}

/**
 * 建立 GitHub App 的網址，帶入名稱、不用 webhook、不公開，與 connector 需要的 repository 權限
 * (Contents、Pull requests、Workflows 讀寫)。App 名稱在 GitHub 不能重複，由使用者在頁面上改。
 */
export const GITHUB_APP_URL =
  "https://github.com/settings/apps/new?" +
  new URLSearchParams({ name: "uran", url: "https://github.com", public: "false", webhook_active: "false", metadata: "read", contents: "write", pull_requests: "write", workflows: "write" }).toString();

/**
 * GitHub fine-grained PAT 的範本網址：agent 只在 https://github.com 以 git over HTTPS clone、push (沒有 gh、api.github.com 不在白名單)，
 * 所以只要 Contents 讀寫；repository 由使用者在頁面上選。
 */
export const GITHUB_TOKEN_URL =
  "https://github.com/settings/personal-access-tokens/new?" + new URLSearchParams({ name: "uran agent", description: "uran agent: git clone and push over HTTPS", contents: "write" }).toString();
