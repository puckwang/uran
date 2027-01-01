// 建立 token 的連結：帶入名稱、說明與 uran 需要的最小權限 (使用者仍要在對方頁面確認後建立)

/** GitLab token 的名稱 */
export const GITLAB_TOKEN_NAME = "uran-bot";

/** 建立頁的一個分頁：[資源, 權限]，名稱照 GitLab 畫面上的 */
export interface PermissionTab {
  tab: string;
  rows: readonly (readonly [string, readonly string[]])[];
}

/**
 * GitLab fine-grained token 要勾的權限 (oberon 呼叫的 API 需要的；沒有預填權限的網址，由使用者在頁面上選)。
 * 依據為 GitLab 的 `config/authz/permission_groups/assignable_permissions`；docs/gitlab/README.md 的表與它相同
 */
export const GITLAB_PERMISSIONS: readonly PermissionTab[] = [
  {
    tab: "Group and project",
    rows: [
      ["Branch", ["Read", "Create"]],
      ["Code", ["Download", "Push"]],
      ["Commit", ["Read"]],
      ["Global Search", ["Use"]],
      ["Job", ["Read"]],
      ["Label", ["Read"]],
      ["Markdown Upload", ["Read"]],
      ["Member", ["Read"]],
      ["Merge Request", ["Read", "Create", "Update", "Approve", "Merge"]],
      ["Pipeline", ["Read", "Update"]],
      ["Project", ["Read"]],
      ["Repository", ["Read"]],
      ["Work Item", ["Read", "Create", "Update"]],
    ],
  },
  {
    tab: "User",
    rows: [
      ["Merge Request", ["Read"]],
      ["Project", ["Read"]],
      ["Todo", ["Read", "Update"]],
      ["User", ["Read"]],
      ["Work Item", ["Read"]],
    ],
  },
  { tab: "Global", rows: [["User", ["Read"]]] },
];

/**
 * GitLab 建立 personal access token 的網址 (`/-/user_settings/personal_access_tokens`)，只帶入 name、description。
 * 只有 legacy token 的頁面會讀取它們；fine-grained 的名稱由使用者填。不預選 legacy 的 scope。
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
  const q = new URLSearchParams({ name: GITLAB_TOKEN_NAME, description: "uran GitLab connector (oberon)" });
  return `${u.origin}${path}/-/user_settings/personal_access_tokens?${q.toString()}`;
}

/**
 * 建立 GitHub App 的網址，帶入名稱、不用 webhook、不公開，與 connector 需要的 repository 權限
 * (Contents、Pull requests、Workflows 讀寫)。App 名稱在 GitHub 不能重複，由使用者在頁面上改。
 */
export const GITHUB_APP_URL =
  "https://github.com/settings/apps/new?" +
  new URLSearchParams({ name: "uran", url: "https://github.com", public: "false", webhook_active: "false", metadata: "read", contents: "write", pull_requests: "write", workflows: "write" }).toString();
