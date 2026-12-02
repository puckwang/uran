#!/bin/sh
# 建置時檢查 Claude Code 與 Playwright 的版本 (Containerfile 呼叫；core/tests/sandbox.rs 以同一支腳本測試繞過案例)
# 用法：check-versions.sh <claude-code-version> <playwright-version>
#       check-versions.sh --installed <version>   (安裝後讀到的實際版本：只接受 x.y.z)
#       check-versions.sh --before <days>          (npm 冷卻期 0..365 天：輸出 `npm install --before` 的 UTC 時間，0 時輸出空字串)
# Claude Code 與 Playwright (決定 Chromium 版本)：latest 或 x.y.z。比對整個字串 (case)，不用以行為單位的 grep
set -eu

# x.y.z：只有數字與 `.`、恰好三段、每段非空
semver() {
  case "$1" in
    '' | *[!0-9.]* | .* | *. | *..* | *.*.*.*) return 1 ;;
    *.*.*) return 0 ;;
    *) return 1 ;;
  esac
}

if [ "$#" -eq 2 ] && [ "$1" = --installed ]; then
  if ! semver "$2"; then
    echo "installed version is not x.y.z: '$2'" >&2
    exit 1
  fi
  exit 0
fi
if [ "$#" -eq 2 ] && [ "$1" = --before ]; then
  case "$2" in
    '' | *[!0-9]* | 0?*) echo "URAN_NPM_MIN_AGE_DAYS must be 0..365 days (no sign or leading zero), got: '$2'" >&2; exit 1 ;;
  esac
  if [ "${#2}" -gt 3 ] || [ "$2" -gt 365 ]; then
    echo "URAN_NPM_MIN_AGE_DAYS must be 0..365 days, got: '$2'" >&2
    exit 1
  fi
  if [ "$2" -gt 0 ]; then
    date -u -d "@$(( $(date -u +%s) - $2 * 86400 ))" +%Y-%m-%dT%H:%M:%SZ
  fi
  exit 0
fi
if [ "$#" -ne 2 ]; then
  echo "usage: check-versions.sh <claude-code-version> <playwright-version>" >&2
  exit 2
fi
if [ "$1" != latest ] && ! semver "$1"; then
  echo "URAN_CLAUDE_CODE_VERSION must be latest or a fixed x.y.z version, got: '$1'" >&2
  exit 1
fi
if [ "$2" != latest ] && ! semver "$2"; then
  echo "URAN_PLAYWRIGHT_VERSION must be latest or a fixed x.y.z version, got: '$2'" >&2
  exit 1
fi
