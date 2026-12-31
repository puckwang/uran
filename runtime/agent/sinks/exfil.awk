# 把括號沒關的行接成一個敘述，給 exfil.jq。輸出：檔名、\001、起:迄:內容 (行之間為 \002)。只用 POSIX awk (mawk、BusyBox；`{` 要寫成 `[{]`)
# 太長的敘述切成幾段：切在 `;`，切不開的每段加上 \004 (環境變數和呼叫可能不在同一段，由 exfil.jq 列出要人看)
function emit(s, marked) { print file "\001" n ":" e ":" s (marked ? "\004" : "") }
function flush() {
	if (n) emit(t, cut)
	n = 0; depth = 0; more = 0; cut = 0
}
# 沒關的括號數。字串裡的不算；`{` 只算像物件的 (`= {`、`({`、`: {`)，其他是程式區塊的開頭
function opened(p) { return gsub(/[(\[]/, "&", p) + gsub(/[=(,:\[@][ \t]*[{]/, "&", p) - gsub(/[])}]/, "&", p) }
function unquoted(p) { gsub(/"(\\.|[^"\\])*"|'(\\.|[^'\\])*'|`(\\.|[^`\\])*`/, "Q", p); return p }
FNR == 1 { flush(); file = FILENAME }
{
	line = $0
	gsub(/[\001\002\004]/, " ", line)
	# 單獨的 CR 也是換行：後面還有程式的不是整行註解
	if (line ~ /^[ \t]*(\/\/|#[^>]|#$)/ && line !~ /\r./) next
	if (n && depth <= 0 && !more) flush()
	if (!n) {
		# 壓縮過的一長行：逐段切在 `;`
		while (length(line) > 4000 && match(substr(line, 1, 4000), /.*;/)) {
			part = substr(line, 1, RLENGTH)
			line = substr(line, RLENGTH + 1)
			p = unquoted(part)
			sub(/.*(\)|=>)[ \t]*[{]/, "", p)
			n = e = FNR
			open = opened(p) > 0
			emit(part, open || cut)
			cut = open
		}
		n = FNR; t = line
	} else t = t "\002" line
	e = FNR
	while (length(t) > 20000) { cut = 1; emit(substr(t, 1, 20000), 1); t = substr(t, 19701) }
	p = unquoted(line)
	if (p ~ /[{][ \t\r]*$/ && p !~ /[=(,:\[@][ \t]*[{][ \t\r]*$/) { depth = 0; more = 0; next }
	depth += opened(p)
	if (depth < 0) depth = 0
	more = p ~ /[`|\\][ \t\r]*$/
}
END { flush() }
