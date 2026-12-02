#!/bin/sh
# 建置時安裝 Claude Code 的原生 binary，取代套件的 postinstall (install.cjs)：npm 以 --ignore-scripts 安裝，
# 任何套件的 lifecycle script 都不會以 root 執行；這裡只做 install.cjs 做的事 (把對應平台的原生 binary 複製到
# bin/claude.exe 佔位檔)。binary 來自 npm registry 的 optional dependency (有 integrity 檢查)。
# 用法：install-claude-native.sh <npm 全域 node_modules> <arch (x86_64|aarch64)>
# Containerfile 呼叫；core/tests/sandbox.rs 以同一支腳本測試繞過案例。
set -eu

if [ "$#" -ne 2 ]; then
  echo "usage: install-claude-native.sh <npm-root> <arch>" >&2
  exit 2
fi
root="$1"
case "$2" in
  x86_64) arch=x64 ;;
  aarch64) arch=arm64 ;;
  *) echo "unsupported arch for Claude Code: '$2'" >&2; exit 1 ;;
esac

main="$root/@anthropic-ai/claude-code"
pkg="@anthropic-ai/claude-code-linux-$arch"
# npm 可能把 optional dependency 放在套件自己的 node_modules 或上一層：恰好一個才接受
found=""
for dir in "$main/node_modules/$pkg" "$root/$pkg"; do
  if [ -e "$dir" ] || [ -L "$dir" ]; then
    if [ -n "$found" ]; then
      echo "two copies of $pkg are installed; refusing to choose" >&2
      exit 1
    fi
    found="$dir"
  fi
done
if [ -z "$found" ]; then
  echo "$pkg is not installed (npm install did not fetch the native package)" >&2
  exit 1
fi

# 目錄與檔案都不可是 symlink (不跟隨到套件以外)；只接受一般檔案
for p in "$main" "$main/bin" "$found" "$found/claude" "$found/package.json" "$main/package.json"; do
  if [ -L "$p" ]; then
    echo "refusing symlink: $p" >&2
    exit 1
  fi
done
if [ ! -f "$found/claude" ]; then
  echo "native binary missing: $found/claude" >&2
  exit 1
fi

# 原生套件的名稱與版本必須與主套件 optionalDependencies 宣告的一致
want="$(node -p 'const p=require(process.argv[1]); (p.optionalDependencies||{})[process.argv[2]]||""' "$main/package.json" "$pkg")"
got_name="$(node -p 'require(process.argv[1]).name' "$found/package.json")"
got="$(node -p 'require(process.argv[1]).version' "$found/package.json")"
if [ "$got_name" != "$pkg" ] || [ -z "$want" ] || [ "$got" != "$want" ]; then
  echo "native package mismatch: expected $pkg@$want, found $got_name@$got" >&2
  exit 1
fi

install -m 755 "$found/claude" "$main/bin/claude.exe"
