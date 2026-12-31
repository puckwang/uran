#!/usr/bin/env bash
# 產生 runtime/agent/sinks/known-libraries.txt：官方瀏覽器函式庫的 SHA-256，uran-sinks 只有內容完全相同時才略過。
# 由 registry.npmjs.org 下載每個正式版本，比對 npm 公布的 sha512 後才計算。需要 curl、jq、openssl、GNU tar。
# 新增函式庫前，先確認它的歷史版本沒有被植入過惡意程式：列在這裡的檔案不會再列出任何位置。
#   用法：bash known-libraries.sh > ../runtime/agent/sinks/known-libraries.txt
set -euo pipefail

# 套件與它給瀏覽器直接使用的檔案 (package/ 之後的路徑，ERE)
LIBRARIES='
lodash (lodash|core)(\.min)?\.js
underscore underscore(-min|-umd|-umd-min)?\.js
jquery (dist/)?jquery(\.slim)?(\.min)?\.js
jquery-ui-dist jquery-ui(\.min)?\.js
jquery-validation dist/(jquery\.validate|additional-methods)(\.min)?\.js
jquery-validation-unobtrusive (dist/)?jquery\.validate\.unobtrusive(\.min)?\.js
bootstrap dist/js/bootstrap(\.bundle)?(\.min)?\.js
@popperjs/core dist/umd/popper(\.min)?\.js
popper.js dist/umd/popper(\.min)?\.js
moment (min/)?moment(-with-locales)?(\.min)?\.js
knockout build/output/knockout-latest(\.debug)?\.js
handlebars dist/handlebars(\.runtime)?(\.min)?\.js
backbone backbone(-min)?\.js
angular angular(\.min)?\.js
vue dist/vue(\.global|\.runtime\.global)?(\.min|\.prod)?\.js
react umd/react\.(development|production\.min)\.js
react-dom umd/react-dom\.(development|production\.min)\.js
select2 dist/js/select2(\.full)?(\.min)?\.js
toastr (build/)?toastr(\.min)?\.js
requirejs require\.js
@microsoft/signalr dist/browser/signalr(\.min)?\.js
'

tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT

# one <套件> <路徑的 ERE> <版本> <網址> <sha512>：印出一個版本中每個檔案的 `<SHA-256> <套件>@<版本>`
one() {
	set -euo pipefail
	local dir hash f
	dir=$(mktemp -d -p "$tmp")
	curl -fsSL --retry 3 "$4" >"$dir/pkg.tgz"
	[[ sha512-$(openssl dgst -sha512 -binary "$dir/pkg.tgz" | base64 -w0) == "$5" ]] || {
		echo "$1@$3: integrity mismatch" >&2
		return 1
	}
	tar --warning=no-unknown-keyword -tzf "$dir/pkg.tgz" >"$dir/list"
	while IFS= read -r f; do
		# 有些舊套件的最上層不是 package/
		[[ ${f#*/} =~ ^($2)$ ]] || continue
		hash=$(tar --warning=no-unknown-keyword -xzOf "$dir/pkg.tgz" -- "$f" | LC_ALL=C sed 's/\r$//' | sha256sum)
		printf '%s %s@%s\n' "${hash%% *}" "$1" "$3"
	done <"$dir/list"
	rm -rf -- "$dir"
}
export -f one
export tmp

while read -r name files; do
	[[ -n $name ]] || continue
	curl -fsSL --retry 3 "https://registry.npmjs.org/${name/\//%2f}" |
		jq -j --arg name "$name" --arg files "$files" '.versions[] | select(.version | contains("-") | not) | .version as $v | .dist
			| select((.integrity // "" | test("^sha512-\\S+$")) and (.tarball | startswith("https://registry.npmjs.org/")))
			| [$name, $files, $v, .tarball, .integrity][] | . + "\u0000"'
done <<<"$LIBRARIES" >"$tmp/versions"
xargs -0 -n 5 -P 8 bash -c 'one "$@"' _ <"$tmp/versions" >"$tmp/hashes"

echo "# 由 core/known-libraries.sh 產生，不要手動修改。SHA-256 以換行為 LF 的內容計算"
# 內容相同的只留最早的版本
LC_ALL=C sort -k 2,2V -k 1,1 "$tmp/hashes" | awk '!seen[$1]++'
