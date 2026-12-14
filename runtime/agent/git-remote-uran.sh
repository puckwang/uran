#!/usr/bin/env bash
# git remote helper：容器內的 `git push` 改由 uran 的 MCP tool `push` 推送 (agent 容器不持有 GitLab token、不連外)。
# entrypoint 以 `url.uran::.pushInsteadOf /mirrors/` 把 origin (唯讀的 mirror) 的 push URL 換成 `uran::<mirror>`。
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

[[ "${URAN_AGENT:-}" =~ ^[a-z][a-z0-9-]{0,31}$ ]] || die "git push to GitLab works only inside a uran agent container"
top="$(git rev-parse --show-toplevel 2>/dev/null)" || die "not inside a git repository"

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
  # uran 推的是本機同名分支的 commit：來源必須就是它 (不能把別的 commit 推到這個分支)
  want="$(git rev-parse --verify --quiet "refs/heads/$branch^{commit}")" \
    || { echo "push a local branch to the branch of the same name (git push origin $branch)"; return; }
  have="$(git rev-parse --verify --quiet "$src^{commit}")" || { echo "unknown source $src"; return; }
  [[ "$want" == "$have" ]] || { echo "push a local branch to the branch of the same name (git push origin $branch)"; return; }

  local body headers=(-H "Content-Type: application/json" -H "X-Uran-Agent: $URAN_AGENT") resp
  if [[ "${URAN_SESSION:-}" =~ ^[0-9a-f]{16}$ ]]; then
    headers+=(-H "X-Uran-Session: $URAN_SESSION")
  fi
  body="$(jq -cn --arg repo "$top" --arg branch "$branch" \
    '{jsonrpc: "2.0", id: 1, method: "tools/call", params: {name: "push", arguments: {repo: $repo, branch: $branch}}}')" \
    || { echo "cannot build the request"; return; }
  resp="$(curl -sS --fail-with-body --max-time "$MAX_TIME" --noproxy '*' "${headers[@]}" --data-binary "$body" "$MCP_URL" 2>&1)" \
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
while IFS= read -r line; do
  case "$line" in
    capabilities)
      printf 'push\n\n'
      ;;
    list | "list for-push")
      # 不列出遠端的 ref：uran 自己判斷 fast-forward 與分支規則
      printf '\n'
      ;;
    "push "*)
      refs+=("${line#push }")
      ;;
    "")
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
