# exfil：讀環境變數並送到外部。逐個敘述 (exfil.awk 的輸出，前面加上有沒有環境變數) 記住由環境變數指派的名稱 (同一個檔案、往下傳)，
# 網路呼叫的參數含環境變數或這些名稱時列出。環境變數只用來決定連到哪裡 (網址開頭、host、port) 的不列。不是完整的資料流分析。
# $rules：text/exfil.txt。輸出和 ast-grep 相同的欄位
($rules | split("\n") | map(select(test("^[a-z-]+\t")) | split("\t") | {key: .[0], value: .[1]}) | from_entries) as $r
| def env($f): $r.env + if $f | test("(jenkinsfile[^/]*|\\.(groovy|gradle|jenkinsfile))$"; "i") then "|" + $r["env-groovy"]
	elif $f | test("\\.(ps1|psm1|psd1)$"; "i") then "|" + $r["env-powershell"] else "" end;
# 接在來源後面的部分 (`.X`、`["X"]`、`("X")`)，與只決定目的地時後面會有的文字。接 `.` 的 (`${TOKEN}.evil.com`) 照列
def tail: "\\w*((\\??\\.|\\?\\.)\\w+|\\??\\.?\\[[^\\]]{0,80}\\]|\\([^()]{0,120}\\)|!)*(\\s*(\\|\\||\\?\\?|\\?:|or)\\s*[\"'][^\"']{0,200}[\"'])?(?=\\s*([,;]|\\)|\\}\\s*\\)|$|[+.]\\s*[\"'`]/|\\s-)|\\}?[/?\"'`]|\\}[:/])";
def prefix: "\\s*((new\\s+[\\w.]+|URI(\\.(create|parse))?)\\(\\s*([\\w.]+,\\s*)?)?[\"'`f$@]{0,3}\\{?\\s*)([A-Za-z_][\\w.:]*(\\.|::))?(";
def call: "(" + $r.net + "|(\\.|->)(post|put|patch)\\s*\\()";
# 只決定目的地：呼叫的第一個參數、PowerShell 的 -Uri 等參數
def destination($src): "(?<k>(" + call + "\\s*\\(?|-(Uri|Proxy|Server|SmtpServer|Port)\\s)" + prefix + $src + ")" + tail;
# 或呼叫的選項本身的 url、host 等欄位；body、data 裡同名的欄位是送出的內容，不算 (前面只能有成對的 `{}`)
def option($src): "^(?<k>" + call + "\\s*[({]?\\s*[({]?([^{}]|\\{[^{}]{0,2000}\\}){0,2000}?(?<![\\w.-])(url|uri|baseURL|base_url|BaseAddress|endpoint|host|hostname|port|proxy)[\"']?\\s*[:=]" + prefix + $src + ")" + tail;
# 名稱像網址的環境變數接路徑變數：fetch(API_URL + path)
def base_url($src): "(?<k>" + call + "\\s*)(?=[\\w.:$?\\[\"'\\]]{0,120}(?i:ur[li]|host|base|endpoint|server|domain|origin)\\w*[\"'\\])]{0,3}\\s*\\+\\s*[A-Za-z_$(])" + "([A-Za-z_][\\w.:]*(\\.|::))?(" + $src + ")[\\w.?\\[\\]\"']*";
def without_destinations($src): gsub(base_url($src); "\(.k)") | gsub(destination($src); "\(.k)")
	| reduce range(6) as $_ ({t: ., go: true}; if .go then (.t | sub(option($src); "\(.k)")) as $next | {t: $next, go: ($next != .t)} else . end) | .t;
# 名稱的 regex；`token: x`、`token=x` 的 token 是欄位名稱，不算
def named($t): if ($t | length) == 0 then "" else "|(?<![\\w.])\\$?(" + ($t | map(split(".") | join("\\.")) | join("|")) + ")\\b(?!\\s*(:(?!:)|=(?!=)))" end;
def sent($src):
	([match($r.net + "|" + $r.method; "g").offset][0] // null) as $at
	| ($at != null and (.[$at:] | without_destinations($src) | test($src)))
	# PowerShell 以管線送出
	or test("(" + $src + ")[^;]{0,1000}\\|\\s*(?i:Invoke-WebRequest|iwr|Invoke-RestMethod|irm)\\b");
# 這個敘述由 $src 指派的名稱
def assigned($src):
	(capture("^\\s*(await\\s+)?for(each)?\\b\\s*(await\\s*)?\\(?\\s*(?<a>[^=]{1,120}?)\\s+(in|of)\\s(?<v>.*)")
	// capture("^\\s*((export\\s+)?(const|let|var)\\s+)?\\(?(?<a>\\{[^={}]{1,1000}\\})\\s*=(?!=)(?<v>.*)")
	// capture("^[^=\\w$\\[]*([\\w<>\\[\\],?:.]+\\s+){0,6}\\$?(?<a>[A-Za-z_][\\w.]*)\\s*(\\[[^\\]]{0,200}\\]\\s*)*(:\\s*[\\w<>\\[\\], |.]{1,120})?\\s*(:|\\+)?=(?![=>~])(?<v>.*)")
	// capture("^\\s*\\$?(?<a>[A-Za-z_]\\w*)\\??\\.(push|append|add|set|put|update|extend|Add|Append|TryAdd|insert)\\s*\\((?<v>.*)")
	// empty)
	| select(.v | test($src))
	# 和常值比較的結果不含值
	| select(.v | test("^\\s*!*(" + $src + ")[\\w.\\[\\]\"'()]*\\s*[!=]==?\\s*[\"'\\w]+\\s*;?\\s*$") | not)
	| [.a | scan("[A-Za-z_][\\w.]*")] | .[] | select(length < 100 and (IN("const", "let", "var", "final", "string", "String", "object", "DictionaryEntry") | not));
# 敘述以 `;` 分開。字串裡也可能有 `;`，所以兩種分法都看
def parts: [split(";")[], (select(test("[\"'`][^\"'`]*;")) | gsub("(?<q>\"(\\\\.|[^\"\\\\])*\"|'(\\\\.|[^'\\\\])*'|`(\\\\.|[^`\\\\])*`)"; .q | split(";") | join(" ")) | split(";")[])];
# 追不下去時列出檔案，由人看：start、end 之外，also 是這筆結果依據的行 (變更到其中一行就算)
def review($l; $why): $l | .t = "(\($why): review this file)" | .also = [[1, 1000000000]];
foreach (inputs | split("\u0000") | select(length > 2) | (.[0] == "1") as $env | .[1] as $f | (.[2:] | join("")) | split(":") | {f: $f, env: $env, n: (.[0] | tonumber), e: (.[1] | tonumber), t: (.[2:] | join(":"))}) as $l
	# taint：名稱 → 它是在哪幾行指派的。cost：看過的敘述，全部檔案合計 (total) 與這個檔案 (seen) 都有上限，刻意塞很多也不能拖到逾時
	({f: null, total: 0};
	(if $l.f != .f then .f = $l.f | .taint = {} | .seen = 0 | .stopped = false | .cut = false | .env = env($l.f) else . end)
	| .out = null
	| if .stopped then . else
	. as $before | try (
	# 只留這個敘述裡有的名稱：regex 短很多
	(.taint | with_entries(select(.key as $n | $l.t | contains($n)))) as $here
	| .env as $env
	| if ($l.env or ($here | length) > 0) and ($l.t | test($env + named($here | keys))) | not then .
	  elif .seen > 1500 or .total > 5000 then .stopped = true | .out = review($l; "too many uses of environment variables to follow")
	  else (1 + ($l.t | length) / 2000 + ([$l.t | scan(";")] | length) | floor) as $cost | .seen += $cost | .total += $cost
		| (" " + ($l.t | split("\u0002") | join(" ")) | gsub($r.harmless; "0")) as $t
		| (reduce ($t | parts[]) as $part ($here;
			keys as $names | ($env + named($names)) as $src
			| if $part | test($r.net) and (test("^\\s*(await\\s+)?for") | not) then .
			  else ([.[] | .[]] + [[$l.n, $l.e]] | unique | if length > 40 then [[1, 1000000000]] else . end) as $lines
				| reduce ($part | assigned($src)) as $n (.; .[$n] //= $lines) end)) as $now
		| .taint += $now
		| if (.taint | length) > 500 then .stopped = true | .out = review($l; "too many uses of environment variables to follow")
		  elif $t | sent($env + named($now | keys)) then .out = ($l | .also = [$now[] | .[]])
		  elif ($l.t | contains("\u0004")) and (.cut | not) then .cut = true | .out = review($l; "a statement is too long to follow")
		  else . end
	  end
	# 比對失敗 (例如 regex 的重試上限) 時只放棄這個檔案，不讓整個掃描失敗
	) catch ($before | .stopped = true | .out = review($l; "cannot be followed"))
	  end;
	.out | values)
| {ruleId: "exfil-text", file: .f, also, range: {start: {line: (.n - 1)}, end: {line: (.e - 1)}}, lines: (.t | split("\u0002")[0][:2000])}
