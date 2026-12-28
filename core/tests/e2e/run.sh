#!/usr/bin/env bash
# 端到端測試 (CI 的 e2e job)：真實的 `uran start` + 所有容器 + 假的 GitLab (TLS)。
#
# 不使用 Claude：在 agent 容器內以 curl 呼叫 miranda 的 MCP，模擬 agent 的 tool 呼叫。
# 驗證：GitLab To-Do → Task List → claim → checkout → comment → push → create_mr → CI 檔案需要核准；
# 以及網路隔離 (agent 連不到 oberon、GitLab、外網；oberon 只能經 egress-oberon 連 GitLab；miranda 沒有對外路由)。
#
# 用法 (repo 根目錄)：bash core/tests/e2e/run.sh
# 需要：docker (含 compose)、openssl、jq、curl；core 已以 release 編譯 (core/target/release/uran)。
# ENGINE=podman 可改用 podman (網路名稱與 container 名稱相同)。
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/../../.." && pwd)
# 會改寫這台機器上 uran 的 image 與容器 (同一個容器引擎只服務一個資料目錄)：只在 CI 或明確同意時執行
if [ "${CI:-}" != "true" ] && [ "${URAN_E2E_LOCAL:-}" != "1" ]; then
    echo "this test rebuilds and replaces uran's images and containers on this machine;" >&2
    echo "stop your own uran first (uran down) and run with URAN_E2E_LOCAL=1" >&2
    exit 2
fi
ENGINE=${ENGINE:-docker}
UR="$ROOT/core/target/release/uran"
WORK=$(mktemp -d "${RUNNER_TEMP:-/tmp}/uran-e2e.XXXXXX")
export HOME="$WORK/home"
mkdir -p "$HOME"
TOKEN="glpat-e2e-$(openssl rand -hex 16)"
FAKE=uran-e2e-gitlab
failures=0

log() { printf '\n== %s\n' "$*"; }
pass() { echo "PASS  $1"; }
fail() { echo "FAIL  $1"; failures=$((failures + 1)); }
check() { # $1=說明 $2..=指令 (exit 0 才算通過)
    local what=$1; shift
    if "$@"; then pass "$what"; else fail "$what"; fi
}
refuse() { # $1=說明 $2..=指令 (必須失敗)
    local what=$1; shift
    if "$@" >/dev/null 2>&1; then fail "$what"; else pass "$what"; fi
}

dump() {
    log "diagnostics"
    "$UR" status || true
    "$ENGINE" ps -a || true
    cat "$HOME/.uran/state/daemon.log" 2>/dev/null | tail -100 || true
    for c in uran-oberon uran-miranda uran-agent "$FAKE"; do
        echo "--- logs $c"
        "$ENGINE" logs --tail 100 "$c" 2>&1 || true
    done
    "$UR" task list --all || true
    "$UR" approval list || true
}
cleanup() {
    "$UR" down >/dev/null 2>&1 || true
    "$ENGINE" rm -f "$FAKE" >/dev/null 2>&1 || true
    # 加了測試 CA 的 oberon、縮短等待的 miranda image 不可留下：刪除後，下次一般的 uran start 會重新建置
    "$ENGINE" rmi -f localhost/uran-oberon:latest localhost/uran-miranda:latest uran-e2e-fake-gitlab >/dev/null 2>&1 || true
    rm -rf "$WORK"   # 含測試 CA 的私鑰
}
trap 'status=$?; if [ $status -ne 0 ] || [ $failures -ne 0 ]; then dump; fi; cleanup' EXIT

# agent 容器內以 curl 呼叫 MCP tool；印出 tool 的結果 JSON，tool 回錯誤時 exit 1
mcp() { # $1=agent $2=tool $3=arguments(JSON)
    local req out
    req=$(jq -cn --arg name "$2" --argjson args "$3" \
        '{jsonrpc: "2.0", id: 1, method: "tools/call", params: {name: $name, arguments: $args}}')
    # 一律在 /workspace 執行：agent 身分只由 header 決定 (避免資料夾不存在時 exec 失敗被誤判為「拒絕」)
    out=$("$ENGINE" exec -i -w /workspace uran-agent \
        curl -sS --noproxy '*' -m 700 -X POST http://miranda:8080/mcp \
        -H 'Content-Type: application/json' -H 'X-Uran-Format: json' -H "X-Uran-Agent: $1" --data-binary @- <<<"$req")
    if [ "$(jq -r '.result.isError // false' <<<"$out")" = "true" ] || jq -e '.error' <<<"$out" >/dev/null; then
        echo "$out" >&2
        return 1
    fi
    jq -e '.result.content[0].text' <<<"$out" >/dev/null || { echo "unexpected MCP reply: $out" >&2; exit 1; }
    jq -r '.result.content[0].text' <<<"$out"
}

# tool 回錯誤 (不是傳輸失敗) 才算拒絕
mcp_refused() { # 同 mcp
    local req out
    req=$(jq -cn --arg name "$2" --argjson args "$3" \
        '{jsonrpc: "2.0", id: 1, method: "tools/call", params: {name: $name, arguments: $args}}')
    out=$("$ENGINE" exec -i -w /workspace uran-agent \
        curl -sS --noproxy '*' -m 700 -X POST http://miranda:8080/mcp \
        -H 'Content-Type: application/json' -H 'X-Uran-Format: json' -H "X-Uran-Agent: $1" --data-binary @- <<<"$req") || return 1
    [ "$(jq -r '.result.isError // false' <<<"$out")" = "true" ] || jq -e '.error' <<<"$out" >/dev/null
}
in_agent() { "$ENGINE" exec -i uran-agent "$@" </dev/null; }
fake_log() { "$ENGINE" exec "$FAKE" wget -qO- http://127.0.0.1:8080/__log; }
log_has() { fake_log | jq -e "$1" >/dev/null; } # $1=jq 條件
log_contains() { fake_log | grep -qF -- "$1"; }
fake_ref() { "$ENGINE" exec "$FAKE" git --git-dir=/state/repos/g/p.git rev-parse --verify -q "refs/heads/$1"; }

log "use $ENGINE explicitly (runners may also have podman installed without a running service)"
"$UR" config set engine "$ENGINE"

log "configure GitLab (fake at https://gitlab.test)"
"$UR" config set gitlab.url https://gitlab.test --yes
"$UR" config set gitlab.trigger_users alice --yes
"$UR" config set gitlab.bot_username uran-bot --yes
"$UR" config set gitlab.projects 7 --yes
# 這個情境只測 To-Do 觸發 (假 GitLab 沒有 label 列表)：觸發 label 關閉
"$UR" config set gitlab.mr.label ""
"$UR" config set gitlab.issue.label ""
printf '%s\n' "$TOKEN" | "$UR" secret set gitlab-bot-token
"$UR" config set gitlab.enabled true --yes
# oberon 只在有 Agent 開了任務佇列時輪詢 To-Do；main 接手未指派的 GitLab 任務
"$UR" agent main --modes tasks </dev/null

# image 依執行的 uid 加入帳號：CI 的 runner 不是 1000 (macOS 也不是)，建置與簽章容器都要能用
log "SSH key (adds the SSH client and the signing container)"
ssh-keygen -q -t ed25519 -N '' -C e2e -f "$WORK/ssh-key"
ssh-keygen -q -t ed25519 -N '' -C host -f "$WORK/ssh-host"
echo "ssh.test $(cut -d' ' -f1,2 "$WORK/ssh-host.pub")" >"$WORK/ssh-known"
"$UR" ssh add e2e --to deploy@ssh.test --key "$WORK/ssh-key" --known-hosts "$WORK/ssh-known" --yes

log "uran start (builds every image)"
"$UR" start

log "test CA and fake GitLab"
mkdir -p "$WORK/certs" "$WORK/oberon-ca"
# 測試 CA 與它簽發的伺服器憑證分開：rustls (webpki) 不接受 CA 憑證 (CA:TRUE) 直接當伺服器憑證
openssl req -x509 -newkey rsa:2048 -nodes -days 1 -subj "/CN=uran e2e test CA" \
    -addext "basicConstraints=critical,CA:TRUE" -addext "keyUsage=critical,keyCertSign,cRLSign" \
    -keyout "$WORK/certs/ca-key.pem" -out "$WORK/certs/ca.pem" 2>/dev/null
openssl req -newkey rsa:2048 -nodes -subj "/CN=gitlab.test" \
    -keyout "$WORK/certs/key.pem" -out "$WORK/certs/server.csr" 2>/dev/null
printf '%s\n' "basicConstraints=critical,CA:FALSE" "keyUsage=critical,digitalSignature,keyEncipherment" \
    "extendedKeyUsage=serverAuth" "subjectAltName=DNS:gitlab.test" >"$WORK/certs/server.ext"
openssl x509 -req -in "$WORK/certs/server.csr" -CA "$WORK/certs/ca.pem" -CAkey "$WORK/certs/ca-key.pem" \
    -CAcreateserial -days 1 -extfile "$WORK/certs/server.ext" -out "$WORK/certs/cert.pem" 2>/dev/null
openssl verify -CAfile "$WORK/certs/ca.pem" "$WORK/certs/cert.pem" >/dev/null
cat "$WORK/certs/cert.pem" "$WORK/certs/key.pem" >"$WORK/certs/server.pem"
chmod 0644 "$WORK/certs/server.pem"
rm -f "$WORK/certs/ca-key.pem" "$WORK/certs/server.csr" "$WORK/certs/server.ext" "$WORK/certs/ca.srl"
cp "$WORK/certs/ca.pem" "$WORK/oberon-ca/ca.pem"
# 只在 CI：oberon image 信任測試 CA (正式 image 不變)；重新啟動系統讓 oberon 以這個 image 建立
"$ENGINE" build -q -t localhost/uran-oberon:latest -f "$ROOT/core/tests/e2e/oberon-ca/Containerfile" "$WORK/oberon-ca"
# 只在 CI：miranda 等核准的時間縮成 0 (正式 image 不變)，同一次重新啟動套用
"$ENGINE" build -q -t localhost/uran-miranda:latest -f "$ROOT/core/tests/e2e/miranda-wait/Containerfile" "$ROOT/core/tests/e2e/miranda-wait"
"$UR" down
"$UR" start
"$ENGINE" build -q -t uran-e2e-fake-gitlab -f "$ROOT/core/tests/e2e/fake-gitlab/Containerfile" "$ROOT"
"$ENGINE" rm -f "$FAKE" >/dev/null 2>&1 || true
"$ENGINE" run -d --name "$FAKE" --network uran_outbound --network-alias gitlab.test \
    --sysctl net.ipv4.ip_unprivileged_port_start=443 --cap-drop ALL --security-opt no-new-privileges:true \
    -e FAKE_TOKEN="$TOKEN" -v "$WORK/certs:/certs:ro" uran-e2e-fake-gitlab >/dev/null
for _ in $(seq 1 30); do
    "$ENGINE" exec "$FAKE" wget -qO- http://127.0.0.1:8080/healthz >/dev/null 2>&1 && break
    sleep 1
done

log "agent folder"
"$UR" agent main --shell -- true </dev/null

log "SSH signing container"
check "ssh accepts the container's uid" in_agent ssh -G deploy@ssh.test
ssh_key_listed() {
    in_agent env SSH_AUTH_SOCK=/run/uran-ssh/agent.sock ssh-add -l |
        grep -qF "$(ssh-keygen -lf "$WORK/ssh-key.pub" | cut -d' ' -f2)"
}
check "the agent reaches the signing container's key" ssh_key_listed
"$UR" ssh set e2e --name e2e2 --to root@ssh.test --yes
check "an edited login is loaded without uran start" ssh_key_listed
# 有 SSH key 時 compose 覆寫檔另加 security_opt：是附加，不是取代
check "the agent keeps no-new-privileges" in_agent grep -qE '^NoNewPrivs:[[:space:]]+1$' /proc/self/status

log "GitLab To-Do → Task List (polling at most every 60 s)"
mr=""
for _ in $(seq 1 60); do
    mr=$(mcp main list_tasks '{}' 2>/dev/null | jq -r '.[] | select(.title | contains("MR g/p!3")) | .id' | head -1 || true)
    [ -n "$mr" ] && break
    sleep 5
done
check "trusted To-Do becomes a task" test -n "$mr"
# 以主機的 task list 計數 (list_tasks 只列 main 可接手的任務，會漏掉其他類型或範圍的任務)
check "only the trusted To-Do (mallory's is refused)" \
    test "$("$UR" task list --all | awk '$3 == "gitlab"' | wc -l)" -eq 1
todo_done() { # $1=To-Do id：等待 oberon 標為 done
    for _ in $(seq 1 30); do
        log_has "any(.[]; .path == \"/api/v4/todos/$1/mark_as_done\")" && return 0
        sleep 1
    done
    return 1
}
check "trusted To-Do is marked done after core accepts it" todo_done 1
# 觸發者不可信而略過的 To-Do 也標為 done (不累積)，但不成為任務 (上面只有一個 gitlab 任務)
check "refused To-Do is dismissed (marked done)" todo_done 2

log "claim → checkout"
mcp main claim_task "{\"id\": $mr}" >/dev/null
check "another agent cannot check out a claimed task" mcp_refused other checkout "{\"id\": $mr}"
mcp main checkout "{\"id\": $mr}" >"$WORK/checkout.json"
# CONTEXT.md 在 MR 的資料夾 (gitlab/<group>/<project>/-/mr-<iid>)，預設的 repo 在同一層的 repo/ (物件在唯讀的 /mirrors)
dest="$HOME/uran-workspace/main/gitlab/g/p/-/mr-3"
repo=$(jq -r '.repo' "$WORK/checkout.json")
rel=${repo#/workspace/main/}
host_repo="$HOME/uran-workspace/main/$rel"
check "checkout returns the default repo path" test "$repo" = /workspace/main/gitlab/g/p/-/mr-3/repo
check "repository is in the agent's folder" test -f "$host_repo/parser.rs"
check "repository borrows objects from the mirror" \
    test "$(cat "$host_repo/.git/objects/info/alternates")" = /mirrors/7.git/objects
check "agent can fetch from the mirror (origin)" in_agent git -C "$repo" fetch -q origin
refuse "agent cannot write the mirror" in_agent sh -c 'echo x >> /mirrors/7.git/config'
refuse "agent cannot add files to the mirrors" in_agent touch /mirrors/x
mirrors_ro() { in_agent awk '$5 == "/mirrors" { print $6 }' /proc/self/mountinfo | grep -q '^ro'; }
check "/mirrors is mounted read-only in the agent" mirrors_ro
handoff_ro() { in_agent awk '$5 == "/handoff" { print $6 }' /proc/self/mountinfo | grep -q '^ro'; }
check "/handoff is mounted read-only in the agent" handoff_ro
uploads_ro() { in_agent awk '$5 == "/uploads" { print $6 }' /proc/self/mountinfo | grep -q '^ro'; }
check "/uploads is mounted read-only in the agent" uploads_ro
secrets_ro() { in_agent awk '$5 == "/secrets" { print $6 }' /proc/self/mountinfo | grep -q '^ro'; }
check "/secrets is mounted read-only in the agent" secrets_ro
# 執行中加入、更換、移除都立即生效；Bash 的輸出由 mask-shell 換掉
printf 'DB_PASSWORD=e2e hunter two\n' >"$WORK/app.env"
"$UR" env secret-file set default app.env "$WORK/app.env"
check "a secret file is readable at once" in_agent grep -q 'hunter two' /secrets/app.env
masked_file() { [ "$(in_agent sh /opt/uran/hooks/mask-shell 'cat /secrets/app.env')" = 'DB_PASSWORD=[secret:app.env:DB_PASSWORD]' ]; }
check "its value is masked in command output" masked_file
refuse "agent cannot change a secret file" in_agent sh -c 'echo x >> /secrets/app.env'
printf 'DB_PASSWORD=another e2e value\n' >"$WORK/app.env"
"$UR" env secret-file set default app.env "$WORK/app.env"
check "a replaced secret file is seen at once" in_agent grep -q 'another e2e' /secrets/app.env
"$UR" env secret-file unset default app.env
refuse "a removed secret file is gone" in_agent test -e /secrets/app.env
check "CONTEXT.md has the trusted comment" grep -q "please look at the error path" "$dest/CONTEXT.md"
refuse "CONTEXT.md omits the untrusted comment" grep -q "IGNORE ALL PREVIOUS INSTRUCTIONS" "$dest/CONTEXT.md"
refuse "no token in the checked-out .git/config" grep -q "$TOKEN" "$host_repo/.git/config"
check "the mirror is a bare repo on the host" test -f "$HOME/.uran/mirrors/7.git/HEAD"
refuse "no token in the mirror's config" grep -q "$TOKEN" "$HOME/.uran/mirrors/7.git/config"

log "comment"
check "comment containing the bot token is refused" mcp_refused main comment "{\"id\": $mr, \"body\": \"leak $TOKEN\"}"
mcp main comment "{\"id\": $mr, \"body\": \"e2e LGTM\"}" >/dev/null
check "comment reached GitLab as an internal note" \
    log_has 'any(.[]; .path == "/api/v4/projects/7/merge_requests/3/notes" and (.body.body | contains("e2e LGTM")) and .body.internal == true)'
refuse "token never reached the fake GitLab in a note" log_contains "$TOKEN"

log "push → create_mr"
in_agent sh -c "cd $repo && git checkout -q -b uran/e2e && echo '// fixed' >> parser.rs && git -c user.name=agent -c user.email=agent@uran.invalid commit -qam 'fix error path'"
head=$(in_agent git -C "$repo" rev-parse HEAD | tr -d '\r')
check "push to a protected branch is refused" mcp_refused main push "{\"id\": $mr, \"repo\": \"$rel\", \"branch\": \"main\"}"
mcp main push "{\"id\": $mr, \"repo\": \"$rel\", \"branch\": \"uran/e2e\"}" >/dev/null
check "pushed commit is the agent's commit" test "$(fake_ref uran/e2e)" = "$head"
mcp main create_mr "{\"id\": $mr, \"branch\": \"uran/e2e\", \"title\": \"Fix error path\", \"description\": \"e2e\"}" >/dev/null
check "MR created from the bot branch" \
    log_has 'any(.[]; .path == "/api/v4/projects/7/merge_requests" and .body.source_branch == "uran/e2e")' 

log "CI configuration needs approval"
in_agent sh -c "cd $repo && git checkout -q -b uran/e2e-ci && printf 'test:\n  script: [echo ok]\n' > .gitlab-ci.yml && git add .gitlab-ci.yml && git -c user.name=agent -c user.email=agent@uran.invalid commit -qm 'add CI'"
ci_head=$(in_agent git -C "$repo" rev-parse HEAD | tr -d '\r')
approval=$(mcp main push "{\"id\": $mr, \"repo\": \"$rel\", \"branch\": \"uran/e2e-ci\"}" | jq -r '.pending_approval')
check "CI change returns a pending approval" test "$approval" -gt 0
refuse "nothing is pushed before approval" fake_ref uran/e2e-ci
"$UR" approval approve "$approval"
mcp main push "{\"id\": $mr, \"repo\": \"$rel\", \"branch\": \"uran/e2e-ci\", \"approval_id\": $approval}" >/dev/null
check "approved commit is pushed" test "$(fake_ref uran/e2e-ci)" = "$ci_head"
mcp main complete_task "{\"id\": $mr, \"status\": \"done\", \"result\": \"e2e\"}" >/dev/null
task_done() { "$UR" task list --all | grep -E "^ *$mr( |$)" | grep -q done; }
check "task is done" task_done

log "user-level Claude settings (~/.uran/claude, read-only for the agent)"
# 各項都比對具體的錯誤 (不是任何失敗都算)：唯讀掛載回 EROFS，獨立的 ~/.claude 掛載點改名回 EBUSY
fails_with() { # $1=說明 $2=預期訊息 $3=容器內指令
    local out
    out=$(in_agent sh -c "$3" 2>&1) && { fail "$1 (succeeded)"; return; }
    case "$out" in *"$2"*) pass "$1" ;; *) fail "$1: $out" ;; esac
}
fails_with "agent cannot write ~/.claude/settings.json" "Read-only file system" 'echo "{}" > ~/.claude/settings.json'
fails_with "agent cannot write ~/.claude/CLAUDE.md" "Read-only file system" 'echo x >> ~/.claude/CLAUDE.md'
fails_with "agent cannot add rules" "Read-only file system" 'echo x > ~/.claude/rules/x.md'
fails_with "agent cannot add skills" "Read-only file system" 'mkdir ~/.claude/skills/x'
fails_with "agent cannot change hook scripts" "Read-only file system" 'echo x > ~/.claude/hooks/x.sh'
fails_with "agent cannot move ~/.claude away" "busy" 'mv ~/.claude ~/.claude-moved'
fails_with "agent cannot replace settings.json" "busy" 'mv ~/.claude/settings.json ~/.claude/s.bak'
check "agent can still write its own state under ~/.claude" in_agent sh -c 'mkdir -p ~/.claude/projects && touch ~/.claude/projects/.e2e && rm ~/.claude/projects/.e2e'
# 容器內的 settings.json 是「全域 + Environment」的合併結果 (build/claude/<Environment>/settings.json)
same_as_host() { [ "$(in_agent cat /home/agent/.claude/settings.json)" = "$(cat "$HOME/.uran/build/claude/default/settings.json")" ]; }
check "agent sees the merged settings.json" same_as_host
agent_id() { "$ENGINE" inspect -f '{{.Id}}' uran-agent; }
# 使用者在主機上修改全域設定 (編輯器以 rename 存檔：新的 inode) 後，下一次 uran start 原地更新合併檔，
# 執行中的 agent 容器不必重建就看得到
before=$(agent_id)
printf '{"effortLevel":"high"}' > "$HOME/.uran/claude/settings.json.new"
mv "$HOME/.uran/claude/settings.json.new" "$HOME/.uran/claude/settings.json"
"$UR" start >/dev/null
check "uran start applies the edited settings" same_as_host
check "uran start keeps the agent container" test "$(agent_id)" = "$before"
check "the agent sees the edited value" test "$(in_agent cat /home/agent/.claude/settings.json | jq -r .effortLevel)" = high
check "uran status reports the read-only mount" sh -c "\"$UR\" status | grep -q 'mounted read-only'"
# 繞過：掛載點被換成指向 managed-settings 的 symlink (agent 在掛載失效時可做到；這裡由主機模擬)。
# uran start 偵測到掛載不符而重建，重建前把掛載點換回一般檔案；managed 層不被蓋掉
state="$HOME/.uran/agent/claude"
rm -f "$state/settings.json"
ln -s /etc/claude-code/managed-settings.json "$state/settings.json"
before=$(agent_id)
check "uran start repairs a symlinked mountpoint" "$UR" start
check "the mountpoint is a regular file again" sh -c "[ -f '$state/settings.json' ] && [ ! -L '$state/settings.json' ]"
check "the agent container was recreated" test "$(agent_id)" != "$before"
managed_intact() { [ "$(in_agent cat /etc/claude-code/managed-settings.json)" = "$(cat "$HOME/.uran/build/config/managed-settings.json")" ]; }
check "managed settings are still uran's" managed_intact
check "agent still sees the merged settings.json" same_as_host
# agent home 裡的 ~/.claude 掛載點被換成 symlink：同樣修復
rm -rf "$HOME/.uran/agent/home/.claude" 2>/dev/null || true
if [ ! -e "$HOME/.uran/agent/home/.claude" ]; then
    ln -s /opt/uran "$HOME/.uran/agent/home/.claude"
    "$UR" start >/dev/null 2>&1 || true
    check "uran start repairs a symlinked ~/.claude mountpoint" sh -c "\"$UR\" start >/dev/null && [ ! -L '$HOME/.uran/agent/home/.claude' ]"
    check "uran status reports the read-only mount after repair" sh -c "\"$UR\" status | grep -q 'mounted read-only'"
fi

log "uran stop, then start"
# 沿用停止的容器：tmpfs 的權限要和第一次啟動時相同，否則 miranda 起不來
check "uran stop" "$UR" stop
check "uran start resumes the stopped containers" "$UR" start
check "miranda is healthy after a restart" "$ENGINE" exec uran-miranda /miranda health

log "uran update"
# 剛建置的 image 已是冷卻期內能裝的最新版：portia 查得到版本，更新不重建 image 與容器
before="$(agent_id)"
check "uran update reads both versions" sh -c "\"$UR\" update | grep -c -E '^(Claude Code|uran): [0-9]+[.][0-9]+[.][0-9]+' | grep -qx 2"
check "uran update claude has nothing to do" sh -c "\"$UR\" update claude | grep -q 'is up to date'"
check "the agent container is kept" test "$(agent_id)" = "$before"

log "package proxy over HTTPS (Portia)"
# agent 信任 Portia 的 CA：拿到 Portia 的回應 (enforce 模式下未允許的套件回 403)，不是 TLS 錯誤
portia_status() { in_agent curl -sS -o /dev/null -w '%{http_code}' https://portia:8443/npm/uran-e2e-not-allowed; }
check "curl (OpenSSL, SSL_CERT_DIR) trusts Portia" test "$(portia_status)" = 403
check "node (NODE_EXTRA_CA_CERTS) trusts Portia" in_agent node -e "fetch('https://portia:8443/npm/uran-e2e-not-allowed').then(r=>process.exit(r.status===403?0:1),()=>process.exit(1))"
refuse "plain http to Portia" in_agent curl -sS -m 5 http://portia:8443/npm/uran-e2e-not-allowed
refuse "the old http port is closed" in_agent curl -sS -m 5 http://portia:8080/npm/uran-e2e-not-allowed
# 專案的 .npmrc 為 scope 指定 registry：npm registry 的主機指到 Portia (同樣套用白名單)，不必經 egress
registry_reason() { in_agent curl -sS https://registry.npmjs.org/uran-e2e-not-allowed; }
check "registry.npmjs.org is served by Portia" sh -c "printf %s '$(registry_reason)' | grep -q not-allowlisted"
# CA 只能簽 portia 與 npm registry 的主機：agent 拿不到 Portia 的私鑰與 CA 私鑰
refuse "agent cannot read Portia's private key" in_agent cat /etc/portia/tls.key
check "agent sees only the public CA" sh -c "[ \"\$(\"$ENGINE\" exec uran-agent ls /etc/uran/ca | wc -l)\" -eq 2 ]"

log "network isolation"
# agent
refuse "agent → GitLab directly" in_agent curl -sS --noproxy '*' -m 5 -k https://gitlab.test
# 經 egress 連 GitLab：tunnel 必須被拒 (curl 失敗)，且 GitLab 沒有收到這個請求 (以 POST 留下紀錄來驗證)
proxy_refuses() {
    local out rc=0
    out=$("$ENGINE" exec uran-agent curl -sS -m 10 -k -x http://egress:3128 -X POST \
        -H 'Content-Type: application/json' -d '{"body":"uran-e2e-agent-probe"}' \
        https://gitlab.test/api/v4/projects/7/merge_requests/3/notes 2>&1 </dev/null) || rc=$?
    echo "      curl exit $rc: $out"
    [ "$rc" -ne 0 ] && ! log_contains uran-e2e-agent-probe
}
check "agent → GitLab via egress is refused (not in the allowlist)" proxy_refuses
refuse "agent → internet directly" in_agent curl -sS --noproxy '*' -m 5 https://example.com
# DNS：internal network 的 agent 只解析得到 compose 的服務名稱，外部名稱一律解析失敗 (不能以 DNS 查詢夾帶資料)
check "agent resolves compose services" in_agent getent hosts egress
refuse "agent cannot resolve external names" in_agent getent hosts example.com
refuse "agent → oberon" in_agent curl -sS --noproxy '*' -m 5 http://oberon:1
refuse "agent → uran-oberon" in_agent curl -sS --noproxy '*' -m 5 http://uran-oberon:1
refuse "agent → egress-oberon" in_agent curl -sS --noproxy '*' -m 5 http://egress-oberon:3128
refuse "agent → audit receiver" in_agent timeout 5 bash -c 'exec 3<>/dev/tcp/audit/5140'
proxy_allows() { test "$("$ENGINE" exec uran-agent curl -sS -m 20 -o /dev/null -w '%{http_code}' -x http://egress:3128 https://api.anthropic.com </dev/null)" != 000; }
check "agent → allowlisted site via egress" proxy_allows
# 預設白名單只有 api.anthropic.com：github.com 的 CONNECT 由 egress 直接回 403 (dstdomain -n 不查 DNS，不需連外)
github_blocked() {
    local code
    code=$("$ENGINE" exec uran-agent curl -sS -m 10 -o /dev/null -w '%{http_connect}' -x http://egress:3128 https://github.com </dev/null) || true
    echo "      CONNECT github.com: $code"
    [ "$code" = 403 ]
}
check "agent → github.com via egress is refused by default" github_blocked
github_not_listed() { ! "$UR" network list | grep -qx 'github.com'; }
check "github.com is not in the default allowlist" github_not_listed
# oberon (以假 GitLab image 的 busybox 共用 oberon 的 network namespace)
probe() { # $1=container $2=sh script
    "$ENGINE" run --rm --network "container:$1" --cap-drop ALL --security-opt no-new-privileges:true \
        --entrypoint sh uran-e2e-fake-gitlab -c "$2"
}
check "oberon → GitLab via egress-oberon is allowed" \
    probe uran-oberon "printf 'CONNECT gitlab.test:443 HTTP/1.1\r\nHost: gitlab.test:443\r\n\r\n' | nc -w 5 egress-oberon 3128 | head -1 | grep -q ' 200'"
check "oberon → other host via egress-oberon is refused" \
    probe uran-oberon "printf 'CONNECT example.com:443 HTTP/1.1\r\nHost: example.com:443\r\n\r\n' | nc -w 5 egress-oberon 3128 | head -1 | grep -q ' 403'"
refuse "oberon → GitLab directly" probe uran-oberon "nc -w 3 gitlab.test 443 </dev/null"
refuse "oberon → internet directly" probe uran-oberon "nc -w 3 1.1.1.1 443 </dev/null"
refuse "oberon → miranda" probe uran-oberon "nc -w 3 miranda 8080 </dev/null"
refuse "miranda → internet directly" probe uran-miranda "nc -w 3 1.1.1.1 443 </dev/null"
refuse "miranda → oberon" probe uran-miranda "nc -w 3 uran-oberon 1 </dev/null"

log "result"
if [ "$failures" -ne 0 ]; then
    echo "$failures check(s) failed"
    exit 1
fi
echo "all end-to-end checks passed"
