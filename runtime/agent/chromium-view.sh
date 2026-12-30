#!/bin/sh
# Playwright 的 Chromium 啟動程式 (env-store.sh 安裝環境元件時把原本的執行檔改名為 `<名稱>.real`，原處換成指到這支的 symlink)：
# 多開一個只聽容器內 127.0.0.1、隨機 port 的 DevTools 連線，使用者在 WebUI 打開「瀏覽器畫面」時
# browser-view.cjs 才接上去看。Playwright 自己的連線 (--remote-debugging-pipe) 不變。
# 只有 Playwright 啟動的 (帶 --remote-debugging-pipe) 才加：直接執行的 (例如 --screenshot，不能與 DevTools 並用)、
# 子程序與已自己指定 port 的原樣執行。使用者關掉瀏覽器畫面 (agent.browser_view) 時 session 帶 URAN_BROWSER_VIEW=0：也不加。
# 函式庫與字型 (agent image 沒有) 在同一個元件的 lib/、fonts/，只給瀏覽器用。
real="$0.real"
if dir="$(cd -P "${0%/*}" 2>/dev/null && pwd -P)" && [ "$dir" != "${dir%/browsers/*}" ]; then
	top="${dir%/browsers/*}"
	export LD_LIBRARY_PATH="$top/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}" FONTCONFIG_PATH="$top/fonts" FONTCONFIG_FILE="$top/fonts/fonts.conf"
fi
pipe=
for a; do
	case "$a" in
	--type=* | --remote-debugging-port*) exec "$real" "$@" ;;
	--remote-debugging-pipe*) pipe=1 ;;
	esac
done
[ -z "$pipe" ] || [ "${URAN_BROWSER_VIEW-}" = 0 ] || set -- --remote-debugging-port=0 "$@"
exec "$real" "$@"
