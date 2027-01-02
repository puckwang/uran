#!/bin/bash
# uran-browser：agent 直接操作瀏覽器 (開網址、點選、輸入、讀內容)，不必寫腳本 (docs/web/chats.md「瀏覽器畫面」)。
# 執行環境元件的 Playwright 內建的 `playwright cli`，參數原樣交給它；瀏覽器在兩次指令之間開著，
# WebUI 看得到畫面、可以接手 (browser-view.cjs)。連線同其他程式：只經 egress。
#
#   uran-browser open <網址> | goto <網址> | click <ref> | fill <ref> <文字> | snapshot | find <文字> | close | --help
#
# - 在自己的暫存資料夾執行：不讀目前 repo 的 `.playwright/cli.config.json` 與 `node_modules` (repo 不可信)，
#   截圖與頁面內容也不會混進 repo。所以檔案參數要用絕對路徑
# - 每個 session (回合) 一個瀏覽器；它的 claude 結束時關閉 (`watch`)，不留在容器裡
set -u
umask 077
die() {
	echo "uran-browser: $*" >&2
	exit 2
}
[ "${URAN_BROWSE-}" != 0 ] || die "the user turned this off for you (browse); tell them in your reply instead of using another browser"
[[ "${URAN_SESSION-}" =~ ^[0-9a-f]{16}$ ]] || die "URAN_SESSION is not set"
[ $# -gt 0 ] || set -- --help

env="$(readlink -f "${PLAYWRIGHT_BROWSERS_PATH:-/opt/env/e/0/browsers}/..")"
version=
# 1.60 起才有可用的 `cli`；清單的第一個是預設版本
while read -r kind full _; do
	[ "$kind" = playwright ] || continue
	IFS=. read -r major minor _ <<<"$full"
	if [ "$major" -gt 1 ] || [ "$minor" -ge 60 ]; then
		version="$full"
		break
	fi
done 2>/dev/null <"$env/components"
[ -n "$version" ] || die 'needs the Playwright component 1.60 or later; ask for it with the MCP tool request_component {"component": "playwright", "version": "1", "reason": "…"}'

dir="/tmp/uran-browser-$URAN_SESSION"
mkdir -p "$dir" && [ -O "$dir" ] && [ ! -L "$dir" ] && cd "$dir" || die "cannot use $dir"
export PLAYWRIGHT_MCP_BROWSER=chromium
pw() { npx --yes "playwright@$version" cli "$@"; }

# 程序的開始時間 (/proc/<pid>/stat 第 22 欄)：pid 可能被重用
started() {
	local stat
	stat=$(cat "/proc/$1/stat" 2>/dev/null) || return 1
	read -ra stat <<<"${stat##*)}"
	echo "${stat[19]}"
}
# 這個 session 最上層的程序 (claude)
owner() {
	local pid=$$ up top=$$
	while up=$(sed -n 's/^PPid:\s*//p' "/proc/$pid/status" 2>/dev/null) && [ "${up:-0}" -gt 1 ]; do
		tr '\0' '\n' 2>/dev/null <"/proc/$up/environ" | grep -qx "URAN_SESSION=$URAN_SESSION" || break
		pid=$up top=$up
	done
	echo "$top"
}
# 等 claude 結束就關閉瀏覽器，刪除暫存的檔案
watch() {
	local pid="$1" start="$2"
	while [ "$(started "$pid")" = "$start" ]; do sleep 2; done
	timeout 20 npx --yes "playwright@$version" cli close
	cd / && rm -rf -- "$dir"
}
if [ "$1" = open ]; then
	top=$(owner)
	# 直接執行 (不在 claude 裡) 時沒有可以等的，由使用者自己關閉
	if [ "$top" != "$$" ] && mkdir "$dir/.watch" 2>/dev/null; then
		export -f watch started
		export dir version
		setsid bash -c 'watch "$1" "$2"' bash "$top" "$(started "$top")" </dev/null >/dev/null 2>&1 &
	fi
fi

pw "$@" | sed "s#(\.playwright-cli/#($dir/.playwright-cli/#g; s#: \.playwright-cli/#: $dir/.playwright-cli/#g"
exit "${PIPESTATUS[0]}"
