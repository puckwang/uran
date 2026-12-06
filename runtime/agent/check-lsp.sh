#!/bin/sh
# 建置時檢查 agent.lsp (Containerfile 呼叫；core/tests/sandbox.rs 以同一支腳本測試繞過案例)
# 用法：check-lsp.sh "<以單一空白分隔的語言>"   (空字串：不安裝 language server)
# 與 core 的檢查相同：只能是 typescript、python、csharp，不重複。比對整個字串 (case)，不用 grep
set -euf

if [ "$#" -ne 1 ]; then
  echo "usage: check-lsp.sh <languages>" >&2
  exit 2
fi
list=$1
fail() {
  echo "URAN_LSP: $1: '$list'" >&2
  exit 1
}

[ -z "$list" ] && exit 0
case "$list" in
  *[!abcdefghijklmnopqrstuvwxyz\ ]*) fail "invalid character" ;;
  ' '* | *' ' | *'  '*) fail "languages must be separated by single spaces" ;;
esac
seen=' '
for l in $list; do
  case "$l" in
    typescript | python | csharp) ;;
    *) fail "unknown language '$l'" ;;
  esac
  case "$seen" in
    *" $l "*) fail "duplicate language '$l'" ;;
  esac
  seen="$seen$l "
done
