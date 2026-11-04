#!/usr/bin/env bash
# git credential helper：只對 https://github.com 回傳 GITHUB_TOKEN，token 不寫入磁碟
# 比對完整 host (含 port 時不符)，protocol 必須是 https；其他 host 一律不回應
# github.com 預設不在 egress 白名單：使用者以 uran network allow github.com 加入後才連得到
[[ "${1:-}" == get ]] || exit 0
proto="" host=""
while IFS='=' read -r k v; do
  [[ -z "$k" ]] && break
  case "$k" in protocol) proto="$v" ;; host) host="$v" ;; esac
done
[[ -n "${GITHUB_TOKEN:-}" ]] || exit 0
[[ "$proto" == https && "$host" == github.com ]] || exit 0
# fine-grained PAT 走 HTTPS 時 username 任意非空值即可
printf 'username=x-access-token\npassword=%s\n' "$GITHUB_TOKEN"
