#!/usr/bin/env bash
# 容器啟動：整理環境變數、初始化 ~/.claude.json、git 與 NuGet 設定，然後執行 CMD (閒置的 sleep)
set -euo pipefail

# compose 會把未填的變數傳成空字串；空值視同未設定，避免干擾 Claude Code 的 auth 判斷
for v in ANTHROPIC_API_KEY CLAUDE_CODE_OAUTH_TOKEN; do
  if [[ -z "${!v:-}" ]]; then unset "$v"; fi
done

if [[ -z "${ANTHROPIC_API_KEY:-}" && -z "${CLAUDE_CODE_OAUTH_TOKEN:-}" ]]; then
  echo "[entrypoint] warn: ANTHROPIC_API_KEY and CLAUDE_CODE_OAUTH_TOKEN are both unset" >&2
fi

# agent home 由所有 Environment 共用、agent 可寫：以下每一步失敗都只警告，壞掉的檔案或 symlink 不讓全部的容器起不來。
# 開 FIFO 會一直等另一端：不是一般檔案 (或指向一般檔案的 symlink) 的不開啟，讀寫另以 timeout 執行 (檢查後才被換掉時也不卡住)
readonly LIMIT=10
limit() { timeout -k 1 "$LIMIT" "$@"; }
odd() { [[ -e "$1" && ! -f "$1" ]]; }
# 改名保留：set_aside <檔案> <原因>
set_aside() {
  local bad
  bad="$1.broken-$(date +%s)"
  if mv -fT -- "$1" "$bad" 2>/dev/null; then
    echo "[entrypoint] warn: $1 $2; moved to $bad" >&2
  else
    echo "[entrypoint] warn: $1 $2 and cannot be moved" >&2
    return 1
  fi
}
# 可以開啟：不存在、是一般檔案，或不是一般檔案而已經移開
usable() { ! odd "$1" || set_aside "$1" "is not a regular file"; }

# 首次啟動略過互動式 onboarding (無人看守模式需要)
if [[ ! -f "$HOME/.claude.json" ]]; then
  { usable "$HOME/.claude.json" &&
    echo '{"hasCompletedOnboarding":true}' | limit tee -- "$HOME/.claude.json" >/dev/null 2>&1; } ||
    echo "[entrypoint] warn: cannot write ~/.claude.json" >&2
fi

# agent home 由所有 Environment 的容器共用：以下的設定以 flock 依序寫 (同時啟動時 `git config` 會因 ~/.gitconfig.lock 失敗)。
# 開不了或等不到鎖時照樣往下。以讀寫模式開啟 (`<>`)：檢查後才換成 FIFO 時也不會等另一端
mkdir -p "$HOME/.cache" 2>/dev/null && usable "$HOME/.cache/uran-entrypoint.lock" &&
  { exec 9<>"$HOME/.cache/uran-entrypoint.lock"; } 2>/dev/null && flock -w 60 9 ||
  echo "[entrypoint] warn: cannot lock ~/.cache/uran-entrypoint.lock" >&2
# 容器在 `git config` 途中被結束會留下鎖檔，之後每次都失敗：`git config` 只持有一瞬間，等 2 秒仍在就是殘留的
for _ in {1..20}; do
  [[ -e "$HOME/.gitconfig.lock" ]] || break
  sleep 0.1
done
rm -f -- "$HOME/.gitconfig.lock" 2>/dev/null || echo "[entrypoint] warn: cannot remove ~/.gitconfig.lock" >&2

# 語法錯誤、不是一般檔案，或讀不完 (例如 include 一個 FIFO) 的 git 設定檔 (agent 可改) 會讓每個 `git config` 都失敗或卡住：
# 改名保留後重建。`-C /`：不讀目前目錄的 repo 設定
for f in "$HOME/.gitconfig" "$HOME/.config/git/config"; do
  usable "$f" && [[ -e "$f" ]] || continue
  # GIT_CONFIG_GLOBAL：只看這個檔案，不因另一個壞掉而失敗
  if ! GIT_CONFIG_GLOBAL=/dev/null limit git -C / config -f "$f" --list >/dev/null 2>&1; then
    set_aside "$f" "cannot be parsed" || true
    continue
  fi
  rc=0
  GIT_CONFIG_GLOBAL="$f" limit git -C / config --list >/dev/null 2>&1 || rc=$?
  [[ $rc != 124 && $rc != 137 ]] || set_aside "$f" "cannot be read within $LIMIT seconds" || true
done
# 移不開的設定檔仍會卡住：逾時一次後，其餘的 `git config` 都不執行
git_stuck=
ggit() {
  [[ -z "$git_stuck" ]] || return 1
  local rc=0
  limit git -C / config --global "$@" || rc=$?
  [[ $rc != 124 && $rc != 137 ]] || git_stuck=1
  return "$rc"
}
# 設定失敗只警告，不讓所有 Environment 的容器起不來。gset：單值的鍵，已有多個值時全部換掉
gconf() { ggit "$@" || echo "[entrypoint] warn: git config failed: $*" >&2; }
gset() { gconf --replace-all "$1" "$2"; }

# 舊版設定的 credential helper (`git-credential-env`) 已移除：留著時 git 每次都警告找不到。使用者自己設的其他 helper 不動
ggit --unset-all credential.helper '^env$' 2>/dev/null || true
# egress 只放行 443，SSH remote 改走 HTTPS (公開 repo；github.com 要先以 uran network allow 加入)
key="url.https://github.com/.insteadOf"
ggit --unset-all "$key" 2>/dev/null || true
gconf --add "$key" "git@github.com:"
gconf --add "$key" "ssh://git@github.com/"
# GitLab、GitHub 的 repo：origin 是唯讀的 mirror (/mirrors/、/mirrors-github/)，`git push`、`git fetch`、`git pull` 經 git-remote-uran 轉給 uran
ggit --unset-all url.uran::.pushInsteadOf 2>/dev/null || true
key="url.uran::.insteadOf"
ggit --unset-all "$key" 2>/dev/null || true
gconf --add "$key" "/mirrors/"
gset url.uran::github/.insteadOf "/mirrors-github/"

# git 的輸出預設精簡 (省 agent 的用量)：log 一行一個 commit、status 短格式、fetch 精簡、不印提示；
# alias：lg (最近 20 個 commit)、ds (diff 只列檔案與行數)、ss (show 只列檔案與行數)、bl (blame 不列作者與時間)
for kv in 'format.pretty=format:%h|%an|%ar|%s' status.short=true status.branch=true fetch.output=compact \
  advice.statusHints=false advice.detachedHead=false advice.skippedCherryPicks=false \
  'alias.lg=log -n 20' 'alias.ds=diff --stat' 'alias.ss=show --stat' 'alias.bl=blame -s'; do
  gset "${kv%%=*}" "${kv#*=}"
done

# 把其餘的參數各附加為一行：上層目錄不存在時先建立，檔尾沒有換行時先補上。寫不進去或不是一般檔案時只警告
# (便利的設定，不影響啟動)
append() {
  {
    ! odd "$1" && mkdir -p -- "$(dirname -- "$1")" &&
      { { [[ ! -s "$1" || -z "$(limit tail -c 1 -- "$1")" ]] || echo; } && printf '%s\n' "${@:2}"; } |
      limit tee -a -- "$1" >/dev/null
  } 2>/dev/null || echo "[entrypoint] warn: cannot write $1" >&2
}

# git 設定指向的全域檔案 (路徑放在 REPLY)：global_file <鍵> <預設檔案>。沒有設定時設為預設檔案。
# 指向 FIFO 等時所有 Environment 的 git 都會卡住：預設檔案改名移開；別的路徑不移動 (可能是別的用途)，改用預設檔案。
# 目錄 git 只警告、不會卡住，照舊；/dev/null (含指向它的 symlink) 是使用者停用，保留不動
global_file() {
  local cur
  cur="$(ggit --type=path --get "$1" 2>/dev/null)" || cur=""
  REPLY="${cur:-$2}"
  if [[ "$REPLY" != "$2" && ! "$REPLY" -ef /dev/null && ! -d "$REPLY" ]] && odd "$REPLY"; then
    echo "[entrypoint] warn: $1 is $REPLY, which is not a regular file; using $2" >&2
    REPLY="$2"
  fi
  [[ "$REPLY" != "$2" || "$2" -ef /dev/null ]] || usable "$2" || true
  [[ "$REPLY" == "$cur" ]] || gset "$1" "$REPLY"
}

# 全域 .gitignore：~/.gitignore_global (已設其他 core.excludesFile 時加到那個檔案)，預設排除 .DS_Store
global_file core.excludesFile "$HOME/.gitignore_global"
ignore="$REPLY"
if [[ "$ignore" == "$HOME"/* && ! -L "$ignore" ]] && { odd "$ignore" || ! limit grep -qxF '.DS_Store' "$ignore" 2>/dev/null; }; then
  append "$ignore" .DS_Store
fi

# 全域 .gitattributes：~/.gitattributes_global (已設其他 core.attributesFile 時加到那個檔案)。
# lock 檔與產生的檔案 (minify、source map) 不列 diff (省 agent 的用量)；要看時 `git diff --text -- <檔案>`
global_file core.attributesFile "$HOME/.gitattributes_global"
attrs="$REPLY"
if [[ "$attrs" == "$HOME"/* && ! -L "$attrs" ]] && { odd "$attrs" || ! limit grep -qF '# uran: no diff for lock files' "$attrs" 2>/dev/null; }; then
  append "$attrs" '# uran: no diff for lock files' \
    'package-lock.json -diff' 'npm-shrinkwrap.json -diff' 'yarn.lock -diff' 'pnpm-lock.yaml -diff' 'bun.lock -diff' \
    'Cargo.lock -diff' 'poetry.lock -diff' 'uv.lock -diff' 'Pipfile.lock -diff' 'composer.lock -diff' 'Gemfile.lock -diff' \
    'go.sum -diff' 'packages.lock.json -diff' '*.min.js -diff' '*.min.css -diff' '*.js.map -diff' '*.css.map -diff'
fi

# NuGet 沒有指定來源的環境變數：以使用者層級設定檔指向 Portia (檔案不存在時才寫入)
nuget_dir="$HOME/.nuget/NuGet"
# 舊版的設定 (http://portia:8080) 換成新的 (HTTPS)；使用者自己改過的其他設定不動
if [[ -f "$nuget_dir/NuGet.Config" ]] && limit grep -q 'http://portia:8080' "$nuget_dir/NuGet.Config"; then
  rm -f "$nuget_dir/NuGet.Config" 2>/dev/null || true
fi
if [[ ! -f "$nuget_dir/NuGet.Config" ]]; then
  { mkdir -p "$nuget_dir" 2>/dev/null && usable "$nuget_dir/NuGet.Config" && limit cp /opt/uran/nuget.config "$nuget_dir/NuGet.Config" 2>/dev/null; } ||
    echo "[entrypoint] warn: cannot write ~/.nuget/NuGet/NuGet.Config; NuGet restores will not use portia" >&2
fi

# 套件快取在 /cache (agent.vm_cache) 時，Cargo 下載的 crate 也放過去：CARGO_HOME 不變 (config.toml、credentials、bin 仍在原處)。
# 已有 ~/.cargo/registry 時不動 (裡面的 crate 可能要連得到 crates.io 才能再下載)；關閉後拿掉 symlink
registry="$HOME/.cargo/registry"
if [[ -z "${URAN_VM_CACHE:-}" ]]; then
  [[ "$(readlink -- "$registry" 2>/dev/null)" != /cache/cargo/registry ]] || rm -f -- "$registry" 2>/dev/null || true
elif mountpoint -q /cache; then
  { mkdir -p /cache/cargo/registry "$HOME/.cargo" &&
    { [[ -e "$registry" || -L "$registry" ]] || ln -s /cache/cargo/registry "$registry"; }; } 2>/dev/null ||
    echo "[entrypoint] warn: cannot keep the Cargo downloads in /cache" >&2
fi

# 放開鎖 (不讓 CMD 繼承)
exec 9>&-
exec "$@"
