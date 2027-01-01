// 建立 token、App 的步驟：展開後留在畫面上，切到 GitLab、GitHub 對照時不會消失

import type { ReactNode } from "react";
import { href } from "../lib/router";
import { GITHUB_APP_URL, GITLAB_PERMISSIONS, GITLAB_TOKEN_NAME, gitlabTokenUrl, type PermissionTab } from "../lib/tokens";
import { Expand } from "./Expand";
import { CopyButton } from "./ui";

function Ext({ to, children }: { to: string; children: ReactNode }) {
  return (
    <a href={to} target="_blank" rel="noopener noreferrer">
      {children}
    </a>
  );
}

const SECRET_PAGE = <a href={href({ page: "settings", section: "secrets" })}>Secret</a>;

function Permissions({ tabs }: { tabs: readonly PermissionTab[] }) {
  return (
    <div>
      {tabs.map((t) => (
        <table key={t.tab}>
          <caption>{t.tab}</caption>
          <tbody>
            {t.rows.map(([name, actions]) => (
              <tr key={name}>
                <th scope="row">{name}</th>
                <td>{actions.join("、")}</td>
              </tr>
            ))}
          </tbody>
        </table>
      ))}
    </div>
  );
}

/** GitLab bot token：依 `gitlab.url` 產生連結；網址未設定或不是 https 時不給。`here`：token 的欄位就在上面 */
export function GitLabTokenGuide({ base, here = false }: { base: string | null; here?: boolean }) {
  const url = gitlabTokenUrl(base);
  if (!url) return <span className="frow-t dim">設定 GitLab 網址後可建立 token</span>;
  return (
    <Expand label="怎麼建立" className="steps">
      <ol>
        <li>
          用 bot 帳號登入 GitLab，開啟 <Ext to={url}>Personal access tokens</Ext>。
        </li>
        <li>
          按 <b>Generate token</b>，選 <b>Fine-grained token</b>。
        </li>
        <li>
          <b>Name</b> 和 <b>Description</b> 都填 <code>{GITLAB_TOKEN_NAME}</code>
          <CopyButton text={GITLAB_TOKEN_NAME} label="名稱" />
        </li>
        <li>
          <b>Group and project access</b> 選 <b>All groups and projects I have access to</b>。
        </li>
        <li>
          在三個分頁勾選資源和權限：
          <div className="steps-p">
            <Permissions tabs={GITLAB_PERMISSIONS.slice(0, 1)} />
            <Permissions tabs={GITLAB_PERMISSIONS.slice(1)} />
          </div>
        </li>
        <li>
          按 <b>Generate token</b>，複製 token，{here ? "貼到上面的欄位後儲存。" : <>貼到 {SECRET_PAGE} 的 gitlab-bot-token。</>}
        </li>
      </ol>
      <p className="dim">
        沒有 Fine-grained token 時，改選 Legacy token，只勾 <b>api</b>。
      </p>
    </Expand>
  );
}

export function GitHubAppGuide() {
  return (
    <Expand label="怎麼建立" className="steps">
      <ol>
        <li>
          開啟 <Ext to={GITHUB_APP_URL}>建立 GitHub App</Ext>，權限已經選好。名稱改成沒人用過的，再按 <b>Create GitHub App</b>。
        </li>
        <li>
          把 <b>General</b> 頁的 App ID 填到上面。
        </li>
        <li>
          在 <b>Credentials</b> 或 <b>General</b> 頁產生 private key，把 .pem 檔全文貼到 {SECRET_PAGE} 的 github-app-key。
        </li>
        <li>
          在 <b>Install App</b> 把 App 安裝到要用的 repo。
        </li>
      </ol>
    </Expand>
  );
}

/** Nexus 的 npm token */
export function NpmTokenGuide() {
  return (
    <div className="steps-dlg">
      <Expand label="Nexus 怎麼取得" className="steps">
        <ol>
          <li>
            管理員在 <b>Security → Realms</b> 啟用 <b>npm Bearer Token Realm</b>。
          </li>
          <li>
            在連得到 Nexus 的電腦執行 <code>{"npm login --registry=<網址> --auth-type=legacy"}</code>。
          </li>
          <li>
            複製 <code>~/.npmrc</code> 裡 <code>_authToken=</code> 後面的整串值，開頭是 <code>NpmToken.</code>。
          </li>
        </ol>
        <p className="dim">
          要撤銷時執行 <code>{"npm logout --registry=<網址>"}</code>。
        </p>
      </Expand>
    </div>
  );
}
