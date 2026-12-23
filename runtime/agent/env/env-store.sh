#!/bin/bash
# 環境元件的 volume (/opt/env；agent 唯讀) 的寫入：由主機的 uran 以一次性容器執行 (沒有網路、沒有 capability)。
# 只搬移檔案，不執行官方 image 裡的任何程式。用法：
#   begin <key> | extract <key> (stdin 為 tar) | commit <key> | render <slot> (stdin 為元件清單) | gc (stdin 為保留的 key)
# 配置：
#   t/<key>/       一個版本的檔案；key 為 <種類>/<完整版本>-<digest 前 12 碼>，寫好後不再改變
#   g/<slot>.<n>/  一個 Environment 的內容：bin/ (指向版本選擇腳本的 symlink)、components (清單)、dotnet/ (各版合併，hard link)
#   e/<slot>       指向目前的 g/<slot>.<n>；以 rename 切換，執行中的容器立即看到
set -euo pipefail
umask 022
readonly ROOT="${URAN_ENV_ROOT:-/opt/env}" SHIM=/opt/uran/env/shim
readonly KEY_RE='^(node|python|rust|dotnet)/[0-9]{1,5}(\.[0-9]{1,5}){1,2}-[0-9a-f]{12}$'
readonly LINE_RE='^(node|python|rust|dotnet) [0-9.]{1,17} [0-9.]{1,17} [a-z]+/[0-9.]+-[0-9a-f]{12}$'

die() { echo "env-store: $*" >&2; exit 1; }
key() { [[ "$1" =~ $KEY_RE ]] || die "invalid key"; }

# 加進 PATH 的指令：只收這些名稱，官方 image 的 /usr/local/bin 其他檔案不加
commands() {
  case "$1" in
    node) echo "node npm npx corepack" ;;
    python) echo "python python3 python3.* pip pip3 pip3.* pydoc3 idle3" ;;
    rust) echo "cargo cargo-* clippy-driver rustc rustdoc rustfmt rust-gdb rust-lldb" ;;
    dotnet) echo "dotnet dnx" ;;
  esac
}

begin() {
  key "$1"
  mkdir -p "$ROOT/t/${1%%/*}" "$ROOT/g" "$ROOT/e"
  rm -rf "$ROOT/t/$1.partial"
  mkdir "$ROOT/t/$1.partial"
}

extract() {
  key "$1"
  tar -xf - --no-same-owner --no-same-permissions -C "$ROOT/t/$1.partial"
}

commit() {
  key "$1"
  local dir="$ROOT/t/$1" part="$ROOT/t/$1.partial" top main
  case "${1%%/*}" in
    node) top="$part" main=bin/node ;;
    python) top="$part" main=bin/python3 ;;
    rust)
      # toolchains/<名稱>/：官方 image 只有一個
      local all=("$part"/toolchains/*/)
      [[ ${#all[@]} == 1 ]] || die "expected one Rust toolchain"
      top="${all[0]%/}" main=bin/cargo
      ;;
    dotnet) top="$part/dotnet" main=dotnet ;;
  esac
  [[ -f "$top/$main" && -x "$top/$main" ]] || die "$main is missing in the image"
  find "$top" -type f -perm /6000 -exec chmod ug-s {} +
  chmod -R go-w,a+rX "$top"
  # 已有的不動：寫好後不再改變，而且可能正在使用
  [[ -d "$dir" ]] || mv -T "$top" "$dir"
  rm -rf "$part"
}

render() {
  [[ "$1" =~ ^[0-9]{1,3}$ ]] || die "invalid slot"
  local slot="$1" gen lines=() line kind want full k c f gone=
  mkdir -p "$ROOT/g" "$ROOT/e"
  while IFS= read -r line || [[ -n "$line" ]]; do
    [[ "$line" =~ $LINE_RE ]] || die "invalid component line"
    read -r kind want full k <<<"$line"
    key "$k"
    [[ "$k" == "$kind/$full-"* ]] || die "invalid component line"
    # 上層據此知道要重新取得 (volume 被刪除時)
    [[ -d "$ROOT/t/$k" ]] || { echo "missing $k"; gone=1; }
    lines+=("$line")
  done
  [[ -z "$gone" ]] || exit 3
  gen="$(mktemp -d "$ROOT/g/$slot.XXXXXXXX")"
  chmod 755 "$gen"
  mkdir "$gen/bin"
  : >"$gen/components"
  for line in "${lines[@]}"; do
    read -r kind want full k <<<"$line"
    echo "$kind $full $k" >>"$gen/components"
    # 檔名的 glob 在目錄內展開
    if [[ "$kind" == dotnet ]]; then cd "$ROOT/t/$k"; else cd "$ROOT/t/$k/bin"; fi
    for c in $(commands "$kind"); do
      [[ -f "$c" && -x "$c" && "$c" =~ ^[A-Za-z0-9._-]+$ ]] && ln -sfn "$SHIM" "$gen/bin/$c"
    done
  done
  # .NET 的多個版本要在同一個目錄：由舊到新合併，host 用最新的
  while read -r k; do
    [[ -n "$k" ]] || continue
    mkdir -p "$gen/dotnet"
    cp -al --remove-destination "$ROOT/t/$k/." "$gen/dotnet/"
  done < <(printf '%s\n' "${lines[@]}" | sed -n 's/^dotnet .* //p' | sort -uV)
  f="$ROOT/e/.$slot.$$"
  ln -sfn "../g/${gen##*/}" "$f"
  mv -Tf "$f" "$ROOT/e/$slot"
}

# 沒有 Environment 使用的版本、不是目前的 g/、中斷留下的 partial。stdin：保留的 key，與 `slot <n>`
gc() {
  local keep=" " slots=" " line d k
  while IFS= read -r line || [[ -n "$line" ]]; do
    if [[ "$line" =~ ^slot\ [0-9]{1,3}$ ]]; then slots+="${line#slot } "; else key "$line"; keep+="$line "; fi
  done
  shopt -s nullglob dotglob
  for d in "$ROOT"/e/*; do
    [[ "$slots" == *" ${d##*/} "* ]] || rm -rf "$d"
  done
  local used=" "
  for d in "$ROOT"/e/*; do used+="$(basename "$(readlink "$d")") "; done
  for d in "$ROOT"/g/*; do
    [[ "$used" == *" ${d##*/} "* ]] || rm -rf "$d"
  done
  for d in "$ROOT"/t/*/*; do
    k="${d#"$ROOT"/t/}"
    [[ "$keep" == *" $k "* ]] || rm -rf "$d"
  done
}

cmd="${1:-}"
case "$cmd" in
  begin | extract | commit | render) [[ $# == 2 ]] || die "usage: env-store $cmd <argument>"; "$cmd" "$2" ;;
  gc) gc ;;
  *) die "unknown command" ;;
esac
