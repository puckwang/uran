#!/bin/bash
# 官方 image 的版本清單：由主機的 uran 以一次性容器執行，只經 egress-components (白名單固定)。輸出由 uran 再驗證一次。
#   tags <種類>            可用的版本，一行一個
#   digest <種類>@<版本>…  每個版本目前的 digest：`<種類>@<版本> sha256:…` (查不到的略過)
set -euo pipefail

fetch() { curl -fsS --proto '=https' --max-time 60 --max-filesize 33554432 "$@"; }

# 設定 url (repository 的 API)、prefix 與 suffix (tag 在版本前後的部分)、auth (Docker Hub 的匿名 token)
image() {
  auth=() prefix=
  case "$1" in
    node | python | rust)
      url="https://registry-1.docker.io/v2/library/$1"
      suffix=-slim-bookworm
      [[ "$1" != node ]] || suffix=-bookworm-slim
      local token
      token="$(fetch "https://auth.docker.io/token?service=registry.docker.io&scope=repository:library/$1:pull" | jq -r '.token')"
      auth=(-H "Authorization: Bearer $token")
      ;;
    dotnet) url=https://mcr.microsoft.com/v2/dotnet/sdk suffix= ;;
    playwright) url=https://mcr.microsoft.com/v2/playwright prefix=v suffix=-noble ;;
    *) echo "env-tags: unknown kind" >&2; exit 2 ;;
  esac
}

# 目前種類 (image 設定的) 的版本，由新到舊
tags() {
  fetch "${auth[@]}" "$url/tags/list" |
    jq -r --arg p "$prefix" --arg s "$suffix" \
      '.tags[] | select(startswith($p) and endswith($s)) | .[($p | length):length - ($s | length)]' |
    { grep -xE '[0-9]{1,5}(\.[0-9]{1,5}){0,2}' || true; } | sort -uVr
}

case "${1:-}" in
  tags)
    image "${2:-}"
    if [[ "$2" == playwright ]]; then
      # 官方只有完整版本的 tag：另列出涵蓋它們的 `1`、`1.66` (uran 選其中最新的)
      tags | awk -F. '{ print $1; print $1 "." $2; print }' | sort -uVr
    else
      tags
    fi
    ;;
  digest)
    shift
    for spec in "$@"; do
      [[ "$spec" =~ ^(node|python|rust|dotnet|playwright)@([0-9]+(\.[0-9]+){0,2})$ ]] || { echo "env-tags: invalid component" >&2; exit 2; }
      image "${BASH_REMATCH[1]}"
      v="${spec#*@}"
      if [[ "$spec" == playwright@* ]]; then
        v="$(tags | awk -v want="$v." 'index($0 ".", want) == 1 && !seen++')" || continue
        [[ -n "$v" ]] || continue
      fi
      d="$(fetch -I "${auth[@]}" \
        -H 'Accept: application/vnd.oci.image.index.v1+json, application/vnd.docker.distribution.manifest.list.v2+json' \
        "$url/manifests/$prefix$v$suffix" | tr -d '\r' | sed -n 's/^docker-content-digest: *\(sha256:[0-9a-f]\{64\}\)$/\1/Ip')" || continue
      [[ -z "$d" ]] || echo "$spec $d"
    done
    ;;
  *) echo "usage: env-tags tags <kind> | digest <kind>@<version>…" >&2; exit 2 ;;
esac
