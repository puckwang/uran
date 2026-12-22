#!/usr/bin/env bash
# 容器啟動：整理環境變數、初始化 ~/.claude.json、git 與 NuGet 設定，然後執行 CMD (閒置的 sleep)
set -euo pipefail

# compose 會把未填的變數傳成空字串；空值視同未設定，避免干擾 Claude Code 的 auth 判斷
for v in ANTHROPIC_API_KEY CLAUDE_CODE_OAUTH_TOKEN GITHUB_TOKEN; do
  if [[ -z "${!v:-}" ]]; then unset "$v"; fi
done

if [[ -z "${ANTHROPIC_API_KEY:-}" && -z "${CLAUDE_CODE_OAUTH_TOKEN:-}" ]]; then
  echo "[entrypoint] warn: ANTHROPIC_API_KEY and CLAUDE_CODE_OAUTH_TOKEN are both unset" >&2
fi
if [[ -z "${GITHUB_TOKEN:-}" ]]; then
  echo "[entrypoint] warn: GITHUB_TOKEN is unset; private repos on github.com will fail (github.com also needs to be in the egress allowlist)" >&2
fi

# agent home 由所有 Environment 共用、agent 可寫：以下每一步失敗都只警告，壞掉的檔案或 symlink 不讓全部的容器起不來

# 首次啟動略過互動式 onboarding (無人看守模式需要)
if [[ ! -f "$HOME/.claude.json" ]]; then
  { echo '{"hasCompletedOnboarding":true}' > "$HOME/.claude.json"; } 2>/dev/null ||
    echo "[entrypoint] warn: cannot write ~/.claude.json" >&2
fi

# agent home 由所有 Environment 的容器共用：以下的設定以 flock 依序寫 (同時啟動時 `git config` 會因 ~/.gitconfig.lock 失敗)。
# 開不了或等不到鎖時照樣往下
mkdir -p "$HOME/.cache" 2>/dev/null &&
  { exec 9>>"$HOME/.cache/uran-entrypoint.lock"; } 2>/dev/null && flock -w 60 9 ||
  echo "[entrypoint] warn: cannot lock ~/.cache/uran-entrypoint.lock" >&2
# 容器在 `git config` 途中被結束會留下鎖檔，之後每次都失敗：`git config` 只持有一瞬間，等 2 秒仍在就是殘留的
for _ in {1..20}; do
  [[ -e "$HOME/.gitconfig.lock" ]] || break
  sleep 0.1
done
rm -f -- "$HOME/.gitconfig.lock" 2>/dev/null || echo "[entrypoint] warn: cannot remove ~/.gitconfig.lock" >&2

# 語法錯誤的 git 設定檔 (agent 可改) 會讓每個 `git config` 都失敗：改名保留後重建
for f in "$HOME/.gitconfig" "$HOME/.config/git/config"; do
  # GIT_CONFIG_GLOBAL：只看這個檔案，不因另一個壞掉而失敗
  if [[ -e "$f" ]] && ! GIT_CONFIG_GLOBAL=/dev/null git config -f "$f" --list >/dev/null 2>&1; then
    bad="$f.broken-$(date +%s)"
    mv -f -- "$f" "$bad" 2>/dev/null && echo "[entrypoint] warn: $f cannot be parsed; moved to $bad" >&2 ||
      echo "[entrypoint] warn: $f cannot be parsed or moved" >&2
  fi
done
# 設定失敗只警告，不讓所有 Environment 的容器起不來。gset：單值的鍵，已有多個值時全部換掉
gconf() { git config --global "$@" || echo "[entrypoint] warn: git config failed: $*" >&2; }
gset() { gconf --replace-all "$1" "$2"; }

# Git：credential helper 只對 https://github.com 回傳 GITHUB_TOKEN；github.com 預設不在 egress 白名單 (使用者以 uran network allow 加入)
# egress 只放行 443，SSH remote 改走 HTTPS
gset credential.helper env
key="url.https://github.com/.insteadOf"
git config --global --unset-all "$key" 2>/dev/null || true
gconf --add "$key" "git@github.com:"
gconf --add "$key" "ssh://git@github.com/"
# GitLab 的 repo：origin 是唯讀的 mirror (/mirrors/)，`git push`、`git fetch`、`git pull` 經 git-remote-uran 轉給 uran
git config --global --unset-all url.uran::.pushInsteadOf 2>/dev/null || true
key="url.uran::.insteadOf"
git config --global --unset-all "$key" 2>/dev/null || true
gconf --add "$key" "/mirrors/"

# git 的輸出預設精簡 (省 agent 的用量)：log 一行一個 commit、status 短格式、fetch 精簡、不印提示；
# alias：lg (最近 20 個 commit)、ds (diff 只列檔案與行數)、ss (show 只列檔案與行數)、bl (blame 不列作者與時間)
for kv in 'format.pretty=format:%h|%an|%ar|%s' status.short=true status.branch=true fetch.output=compact \
  advice.statusHints=false advice.detachedHead=false advice.skippedCherryPicks=false \
  'alias.lg=log -n 20' 'alias.ds=diff --stat' 'alias.ss=show --stat' 'alias.bl=blame -s'; do
  gset "${kv%%=*}" "${kv#*=}"
done

# 把其餘的參數各附加為一行：上層目錄不存在時先建立，檔尾沒有換行時先補上。寫不進去只警告 (便利的設定，不影響啟動)
append() {
  {
    mkdir -p -- "$(dirname -- "$1")" &&
      { [[ ! -s "$1" || -z "$(tail -c 1 -- "$1")" ]] || echo >>"$1"; } &&
      printf '%s\n' "${@:2}" >>"$1"
  } 2>/dev/null || echo "[entrypoint] warn: cannot write $1" >&2
}

# 全域 .gitignore：~/.gitignore_global (已設其他 core.excludesFile 時加到那個檔案)，預設排除 .DS_Store
ignore="$(git config --global --get core.excludesFile 2>/dev/null)" || ignore=""
if [[ -z "$ignore" ]]; then
  ignore="$HOME/.gitignore_global"
  gset core.excludesFile "$ignore"
fi
ignore="${ignore/#\~/$HOME}"
if [[ "$ignore" == "$HOME"/* && ! -L "$ignore" ]] && ! grep -qxF '.DS_Store' "$ignore" 2>/dev/null; then
  append "$ignore" .DS_Store
fi

# 全域 .gitattributes：~/.gitattributes_global (已設其他 core.attributesFile 時加到那個檔案)。
# lock 檔與產生的檔案 (minify、source map) 不列 diff (省 agent 的用量)；要看時 `git diff --text -- <檔案>`
attrs="$(git config --global --get core.attributesFile 2>/dev/null)" || attrs=""
if [[ -z "$attrs" ]]; then
  attrs="$HOME/.gitattributes_global"
  gset core.attributesFile "$attrs"
fi
attrs="${attrs/#\~/$HOME}"
if [[ "$attrs" == "$HOME"/* && ! -L "$attrs" ]] && ! grep -qF '# uran: no diff for lock files' "$attrs" 2>/dev/null; then
  append "$attrs" '# uran: no diff for lock files' \
    'package-lock.json -diff' 'npm-shrinkwrap.json -diff' 'yarn.lock -diff' 'pnpm-lock.yaml -diff' 'bun.lock -diff' \
    'Cargo.lock -diff' 'poetry.lock -diff' 'uv.lock -diff' 'Pipfile.lock -diff' 'composer.lock -diff' 'Gemfile.lock -diff' \
    'go.sum -diff' 'packages.lock.json -diff' '*.min.js -diff' '*.min.css -diff' '*.js.map -diff' '*.css.map -diff'
fi

# NuGet 沒有指定來源的環境變數：以使用者層級設定檔指向 Portia (檔案不存在時才寫入)
nuget_dir="$HOME/.nuget/NuGet"
# 舊版的設定 (http://portia:8080) 換成新的 (HTTPS)；使用者自己改過的其他設定不動
if [[ -f "$nuget_dir/NuGet.Config" ]] && grep -q 'http://portia:8080' "$nuget_dir/NuGet.Config"; then
  rm -f "$nuget_dir/NuGet.Config" 2>/dev/null || true
fi
if [[ ! -f "$nuget_dir/NuGet.Config" ]]; then
  { mkdir -p "$nuget_dir" && cp /opt/uran/nuget.config "$nuget_dir/NuGet.Config"; } 2>/dev/null ||
    echo "[entrypoint] warn: cannot write ~/.nuget/NuGet/NuGet.Config; NuGet restores will not use portia" >&2
fi

# 放開鎖 (不讓 CMD 繼承)
exec 9>&-
exec "$@"
