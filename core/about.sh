#!/bin/sh
# 產生 THIRD-PARTY-LICENSES (CI 與 release.yml 共用)：sh about.sh <輸出檔>
# 需要 cargo-about (版本見 CI 的 CARGO_ABOUT_VERSION)；在 core/ 執行
set -eu
out="${1:?usage: sh about.sh <output>}"

# about.toml 的 accepted 必須與 deny.toml [licenses] 的 allow 完全相同 (不可放寬)
# list <檔案> <section (空字串為最上層)> <key>：取出該陣列的字串 (單行或多行皆可)
list() {
  awk -v sec="$2" -v k="$3" '
    /^\[/ { cur = $0; gsub(/[][ ]/, "", cur); next }
    !on && cur == sec && $0 ~ "^" k " *= *\\[" { on = 1; sub(/^[^[]*\[/, "") }
    on { if (sub(/\].*/, "")) { print; exit } print }
  ' "$1" | grep -o '"[^"]*"' | sort
}
a="$(list about.toml "" accepted)"
d="$(list ../deny.toml licenses allow)"
if [ -z "$a" ] || [ "$a" != "$d" ]; then
  echo "about.toml accepted differs from deny.toml allow" >&2
  exit 1
fi

# 先由 crates.io 取得原始碼，產生時完全離線 (--frozen：不連其他端點、不改 Cargo.lock)
# --fail：有 crate 的授權讀不到或不在 accepted 內就失敗，不產生缺漏的檔案
cargo fetch --locked
cargo about generate --frozen --fail --threshold 0.8 -c about.toml about.hbs -o "$out"
