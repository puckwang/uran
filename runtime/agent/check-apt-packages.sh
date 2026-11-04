#!/bin/sh
# 建置時檢查 agent.apt_packages (Containerfile 呼叫；core/tests/sandbox.rs 以同一支腳本測試繞過案例)
# 用法：check-apt-packages.sh "<以單一空白分隔的套件名稱>"   (空字串：不安裝額外套件)
# 與 core 的檢查相同：名稱 2..=64 字元、`[a-z0-9][a-z0-9+.-]+`、不以 `-` 結尾、最多 32 個、不重複。
# 比對整個字串 (case)，不用以行為單位的 grep：換行、tab、選項 (`-o...`)、版本 (`=`)、架構 (`:`) 一律拒絕
set -euf

if [ "$#" -ne 1 ]; then
  echo "usage: check-apt-packages.sh <packages>" >&2
  exit 2
fi
list=$1
fail() {
  echo "URAN_APT_PACKAGES: $1: '$list'" >&2
  exit 1
}

[ -z "$list" ] && exit 0
# 只有小寫英數、`+.-` 與單一空白 (不用 a-z 範圍：與 locale 無關)
case "$list" in
  *[!abcdefghijklmnopqrstuvwxyz0123456789+.\ -]*) fail "invalid character" ;;
  ' '* | *' ' | *'  '*) fail "names must be separated by single spaces" ;;
esac

n=0
seen=' '
for p in $list; do
  n=$((n + 1))
  case "$p" in
    [abcdefghijklmnopqrstuvwxyz0123456789]?*) ;;
    *) fail "invalid package name '$p'" ;;
  esac
  # `pkg-` 在 apt-get install 中是移除
  case "$p" in
    *-) fail "package name must not end with '-': '$p'" ;;
  esac
  [ "${#p}" -le 64 ] || fail "package name longer than 64 characters"
  case "$seen" in
    *" $p "*) fail "duplicate package '$p'" ;;
  esac
  seen="$seen$p "
done
[ "$n" -le 32 ] || fail "more than 32 packages"
