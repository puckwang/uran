#!/usr/bin/env bash
# uran-map：產生 repo 的專案地圖骨架 (語言、manifest、目錄、測試目錄、最大的檔案)，給 agent 寫專案地圖用。
# 只讀 git 的 HEAD tree (git ls-tree)，不讀工作目錄、不跟隨 symlink、不執行 repo 的程式；輸出最多 MAX_OUT 字元。
# 規格見 docs/code-analysis.md。
set -euo pipefail
export LC_ALL=C

MAX_OUT=4000
MAX_PATH=120

die() {
	echo "uran-map: $*" >&2
	exit 2
}

case ${1-} in
-h | --help)
	echo "usage: uran-map [path]"
	exit 0
	;;
-*) die "unknown option: $1" ;;
esac
(($# <= 1)) || die "usage: uran-map [path]"
dir=${1:-.}
[ -d "$dir" ] || die "not a directory: $dir"
# repo 的設定 (core.fsmonitor 等) 可能讓 git 執行程式：ls-tree 不需要，一律關掉
git=(git -c core.fsmonitor= -c core.hooksPath=/dev/null -c core.quotePath=true -C "$dir")
top=$("${git[@]}" rev-parse --show-toplevel 2>/dev/null) || die "not a git repository: $dir"
head=$("${git[@]}" rev-parse --short HEAD 2>/dev/null) || die "no commits yet: $dir"

# 地圖檔位置：在 agent 自己的資料夾內時沿用相對路徑，否則用 repo 目錄名稱
base=/workspace/${URAN_AGENT:-}
if [ -n "${URAN_AGENT:-}" ] && [[ $top == "$base"/* ]]; then
	rel=${top#"$base"/}
else
	rel=${top##*/}
fi

tmpd=$(mktemp -d)
trap 'rm -rf "$tmpd"' EXIT
tmp=$tmpd/tree

# 檔名來自 repo：控制字元換成 ?，過長的截斷 (core.quotePath 已把特殊字元轉成 \ooo)
clean() {
	tr -c '[:print:]\n' '?' | cut -c "1-$MAX_PATH"
}

"${git[@]}" ls-tree -r -l --full-tree HEAD 2>/dev/null | awk -F '\t' -v top="$rel" -v sha="$head" '
	{
		split($1, m, " ")
		if (m[2] != "blob" || m[1] == "120000") next
		# core.quotePath 把特殊字元的檔名包成 "…" (內含 \ooo)：統計用去掉引號的，顯示用原樣
		path = $2; size = m[4] + 0
		if (path ~ /^".*"$/) path = substr(path, 2, length(path) - 2)
		n++; total += size
		nparts = split(path, p, "/"); name = p[nparts]
		ext = "(none)"
		if (match(name, /\.[^.]+$/) && RSTART > 1) ext = tolower(substr(name, RSTART + 1))
		exts[ext]++
		d1 = nparts > 1 ? p[1] "/" : "./"
		dirs[d1]++
		if (nparts > 2) dirs[p[1] "/" p[2] "/"]++
		if (name ~ /^(Cargo\.toml|package\.json|pyproject\.toml|setup\.py|requirements\.txt|go\.mod|pom\.xml|build\.gradle(\.kts)?|.*\.(csproj|fsproj|vbproj|slnx?)|Makefile|CMakeLists\.txt|Gemfile|composer\.json|Containerfile|Dockerfile|compose\.ya?ml|docker-compose\.ya?ml)$/ && nman < 30)
			man[++nman] = $2
		for (i = 1; i < nparts; i++) if (tolower(p[i]) ~ /^(test|tests|spec|specs|__tests__|e2e)$/) {
			t = ""; for (j = 1; j <= i; j++) t = t p[j] "/"
			if (!(t in tests)) { tests[t] = 1; tlist[++ntest] = t }
			break
		}
		print "S\t" size "\t" $2
	}
	END {
		print "H\trepo: " top "  commit: " sha "  files: " n "  bytes: " total
		print "H\tmap: maps/" top ".md"
		for (e in exts) print "E\t" exts[e] "\t" e
		for (i = 1; i <= nman; i++) print "M\t" man[i]
		for (d in dirs) print "D\t" dirs[d] "\t" d
		for (i = 1; i <= ntest && i <= 15; i++) print "T\t" tlist[i]
	}' >"$tmp"

section() {
	grep "^$1	" "$tmp" | cut -f2- || true
}
{
	section H
	echo "languages (files by extension):"
	section E | sort -t "$(printf '\t')" -k1,1nr -k2,2 | awk 'NR <= 12' | awk -F '\t' '{printf "  %s %s\n", $2, $1}'
	echo "manifests:"
	section M | sort | awk '{print "  " $0}'
	echo "dirs (files):"
	section D | sort -t "$(printf '\t')" -k2,2 | awk 'NR <= 60' | awk -F '\t' '{printf "  %s %s\n", $2, $1}'
	echo "test dirs:"
	section T | sort | awk '{print "  " $0}'
	echo "largest files (bytes):"
	section S | sort -t "$(printf '\t')" -k1,1nr -k2,2 | awk 'NR <= 10' | awk -F '\t' '{printf "  %s %s\n", $2, $1}'
} | clean >"$tmpd/out"
# 先寫完再截斷：pipe 中途關閉會讓前面的指令收到 SIGPIPE (pipefail 下 exit 141)
head -c "$MAX_OUT" "$tmpd/out"
