#!/usr/bin/env bash
# git remote helper：容器內的 `git push` 改由 uran 的 MCP tool `push` 推送，`git fetch`、`git pull` 先以 `fetch_repo`
# 請 uran 從 GitLab 或 GitHub 更新 mirror 再讀 mirror (agent 容器不持有 token、不連外)。
# entrypoint 以 insteadOf 把 origin (唯讀的 mirror) 的 URL 換成 `uran::<mirror>`：`/mirrors/` 是 GitLab 的，
# `/mirrors-github/` 是 GitHub 的 (`uran::github/<mirror>`)。
# fetch 不搬資料：repo 以 alternates 借用 mirror 的物件，只列出 mirror 的 ref。
# 只支援推本機分支到同名的分支 (`git push origin <分支>`、`git push -u origin HEAD`)：刪除、tag、改名、
# 不是 refs/heads/ 的 ref 都拒絕；分支規則、核准、秘密掃描都由 uran (core 與 oberon) 判斷，這裡不放寬任何檢查。
set -uo pipefail

MCP_URL="${URAN_MCP_URL:-http://miranda:8080/mcp}"
# push 要核准時 MCP 最多等 10 分鐘，再加上 push 本身
MAX_TIME="${URAN_PUSH_MAX_TIME:-1200}"

die() {
  printf 'error: %s\n' "$*" >&2
  exit 1
}

# agent 的 session (URAN_AGENT) 才能經 uran 推送與更新 mirror；其他程序 (例如 `exec` 進容器) 只讀目前的 mirror
agent_ok=0
[[ "${URAN_AGENT:-}" =~ ^[a-z][a-z0-9-]{0,31}$ ]] && agent_ok=1
top="$(git rev-parse --show-toplevel 2>/dev/null)" || die "not inside a git repository"
# origin 的 URL：insteadOf 把 `/mirrors/` 換成 `uran::`，git 交給 helper 的是 `<id>.git`；mirror 的根目錄只有測試會改
mirrors="${URAN_MIRRORS_DIR:-/mirrors}"
id="${2#uran::}"
id="${id#"$mirrors"/}"
forge=GitLab
if [[ "$id" == github/* || "$id" == "$mirrors-github"/* ]]; then
  forge=GitHub
  id="${id##*/}"
  mirrors="$mirrors-github"
fi
[[ "$id" =~ ^[0-9]+\.git$ ]] || die "origin must be the uran mirror ($mirrors/<id>.git)"
mirror="$mirrors/$id"

# 呼叫 uran 的 MCP tool：$1=tool $2=arguments (JSON)；印出回應 (JSON-RPC)，連不上時回非 0
mcp() {
  local body headers=(-H "Content-Type: application/json" -H "X-Uran-Format: json" -H "X-Uran-Agent: $URAN_AGENT")
  if [[ "${URAN_SESSION:-}" =~ ^[0-9a-f]{16}$ ]]; then
    headers+=(-H "X-Uran-Session: $URAN_SESSION")
  fi
  body="$(jq -cn --arg name "$1" --argjson args "$2" \
    '{jsonrpc: "2.0", id: 1, method: "tools/call", params: {name: $name, arguments: $args}}')" || return 1
  curl -sS --fail-with-body --max-time "$MAX_TIME" --noproxy '*' "${headers[@]}" --data-binary "$body" "$MCP_URL" 2>&1
}

# `list`：先請 uran 更新 mirror (失敗時警告，仍讀目前的 mirror)，再列出 mirror 的分支與 tag
list_refs() {
  local resp text
  if ((!agent_ok)); then
    printf 'uran: not in a uran agent session (showing the last fetched state)\n' >&2
  elif resp="$(mcp fetch_repo "$(jq -cn --arg repo "$top" '{repo: $repo}')")" \
    && jq -e '.error == null and .result.isError != true' <<<"$resp" >/dev/null 2>&1; then
    :
  else
    text="$(jq -r '.error.message // .result.content[0].text // empty' <<<"$resp" 2>/dev/null)" || text=""
    text="${text:-$resp}"
    printf 'uran: could not update from %s (showing the last fetched state): %s\n' "$forge" "${text%%$'\n'*}" >&2
  fi
  local head
  head="$(git --git-dir="$mirror" symbolic-ref -q HEAD 2>/dev/null)" && printf '@%s HEAD\n' "$head"
  git --git-dir="$mirror" for-each-ref --format='%(objectname) %(refname)' refs/heads refs/tags
  printf '\n'
}

# 一個 refspec 的結果：ok 或錯誤原因 (一行)
push_one() {
  local spec="$1" src dst branch want have
  spec="${spec#+}"
  [[ "$spec" == *:* ]] || { echo "invalid refspec"; return; }
  src="${spec%%:*}"
  dst="${spec#*:}"
  [[ -n "$src" ]] || { echo "deleting a branch is not allowed"; return; }
  [[ "$dst" == refs/heads/* ]] || { echo "only branches can be pushed (no tags or other refs)"; return; }
  branch="${dst#refs/heads/}"
  git check-ref-format --branch "$branch" >/dev/null 2>&1 && [[ "$branch" != -* ]] \
    || { echo "invalid branch name"; return; }
  # uran 推的是本機同名分支的 commit：來源必須就是它 (不能把別的 commit 推到這個分支)。
  # 分支名稱要完全相同：不分大小寫的檔案系統上 refs/heads/FEAT 也會讀到 refs/heads/feat
  git for-each-ref --format='%(refname)' "refs/heads/$branch" | grep -qxF "refs/heads/$branch" \
    || { echo "push a local branch to the branch of the same name (git push origin $branch)"; return; }
  want="$(git rev-parse --verify --quiet "refs/heads/$branch^{commit}")" \
    || { echo "push a local branch to the branch of the same name (git push origin $branch)"; return; }
  have="$(git rev-parse --verify --quiet "$src^{commit}")" || { echo "unknown source $src"; return; }
  [[ "$want" == "$have" ]] || { echo "push a local branch to the branch of the same name (git push origin $branch)"; return; }

  local resp
  resp="$(mcp push "$(jq -cn --arg repo "$top" --arg branch "$branch" '{repo: $repo, branch: $branch}')")" \
    || { echo "uran MCP is unreachable: ${resp//$'\n'/ }"; return; }
  # 結果印給使用者看 (stderr)；錯誤時回報第一行
  local is_error text
  is_error="$(jq -r '(.error != null) or (.result.isError == true)' <<<"$resp" 2>/dev/null)" || is_error=true
  text="$(jq -r '.error.message // .result.content[0].text // "invalid response"' <<<"$resp" 2>/dev/null)" || text="invalid response"
  printf 'uran: %s\n' "$text" >&2
  # 推送成功才回 ok：結果要有 head (或 up_to_date)；等核准 (pending_approval) 與核准後要重送 (approval_status) 都不是推送成功
  if [[ "$is_error" == false ]] \
    && jq -e 'type == "object" and (.head != null or .up_to_date == true) and .pending_approval == null and .approval_status == null' \
      <<<"$text" >/dev/null 2>&1; then
    echo ok
  else
    local first="${text%%$'\n'*}"
    echo "${first:0:300}"
  fi
}

refs=()
fetching=0
while IFS= read -r line; do
  case "$line" in
    capabilities)
      printf 'fetch\npush\n\n'
      ;;
    "list for-push")
      # 不列出遠端的 ref：uran 自己判斷 fast-forward 與分支規則
      printf '\n'
      ;;
    list)
      list_refs
      ;;
    "fetch "*)
      # 物件已在 mirror (uran 交付的 repo 以 alternates 借用)：確認存在即可。
      # 沒有借用的 repo (例如容器內 `git clone /mirrors/<id>.git`) 先加上 mirror 的 alternates (同 `git clone --shared`)
      read -r _ sha _ <<<"$line"
      [[ "$sha" =~ ^[0-9a-f]{40}$ ]] || die "invalid object name"
      if ! git cat-file -e "$sha" 2>/dev/null; then
        objects="$(git rev-parse --git-path objects 2>/dev/null)" || die "missing object $sha"
        alt="$objects/info/alternates"
        if ! grep -qxF -- "$mirror/objects" "$alt" 2>/dev/null; then
          mkdir -p -- "$objects/info" && printf '%s\n' "$mirror/objects" >>"$alt" || die "missing object $sha"
        fi
        git cat-file -e "$sha" 2>/dev/null || die "missing object $sha"
      fi
      fetching=1
      ;;
    "push "*)
      ((agent_ok)) || die "git push works only inside a uran agent session"
      refs+=("${line#push }")
      ;;
    "")
      if ((fetching)); then
        fetching=0
        printf '\n'
        continue
      fi
      ((${#refs[@]})) || exit 0
      for spec in "${refs[@]}"; do
        dst="${spec#*:}"
        r="$(push_one "$spec")"
        if [[ "$r" == ok ]]; then
          printf 'ok %s\n' "$dst"
        else
          printf 'error %s %s\n' "$dst" "${r//$'\n'/ }"
        fi
      done
      printf '\n'
      refs=()
      ;;
    *)
      die "unsupported command: ${line%% *}"
      ;;
  esac
done
