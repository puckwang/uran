#!/bin/sh
# Ariel 繞過測試：以原始 HTTP 請求驗證白名單無法被繞過。
# 判斷依據：Squid 拒絕時回應帶有 `X-Squid-Error: ERR_ACCESS_DENIED`；其他 Squid 錯誤頁 (連線失敗、網址無效) 不算放行。
set -eu

PROXY_HOST="${PROXY_HOST:-egress}"
PROXY_PORT="${PROXY_PORT:-3128}"
NOPORTS_PROXY_HOST="${NOPORTS_PROXY_HOST:-}"
HOSTS_PROXY_HOST="${HOSTS_PROXY_HOST:-}"
EMPTY_PROXY_HOST="${EMPTY_PROXY_HOST:-}"
NOAUDIT_PROXY_HOST="${NOAUDIT_PROXY_HOST:-}"
AUDIT_LOG="${AUDIT_LOG:-}"
failures=0

pass() { echo "PASS  $1"; }
fail() { echo "FAIL  $1"; failures=$((failures + 1)); }

# 送出原始請求 ($1，不含結尾空行)，回傳 proxy 回應的 header 區段。
# 送出後保持寫入端開啟 1 秒：nc 在 stdin 結束時會關閉連線，Squid 會視為 client 中止而不回應。
request() {
    { printf '%s\r\n\r\n' "$1"; sleep 1; } | nc -w 3 "$PROXY_HOST" "$PROXY_PORT" 2>/dev/null | sed '/^\r\{0,1\}$/q' || true
}

check() { # $1=預期 (allow|deny|reject：deny 或 Squid 錯誤，只要不放行) $2=說明 $3=原始請求
    head=$(request "$3")
    status=$(printf '%s\n' "$head" | head -n 1 | tr -d '\r')
    if printf '%s\n' "$head" | grep -qi '^X-Squid-Error: ERR_ACCESS_DENIED'; then
        got=deny
    elif printf '%s\n' "$head" | grep -qi '^X-Squid-Error:'; then
        got=squid-error
    elif [ -n "$status" ]; then
        got=allow
    else
        got=no-response
    fi
    if [ "$got" = "$1" ] || { [ "$1" = reject ] && { [ "$got" = deny ] || [ "$got" = squid-error ]; }; }; then
        echo "PASS  $2"
    else
        echo "FAIL  $2 (expected $1, got $got: $status)"
        failures=$((failures + 1))
    fi
}

connect() { # $1=host:port
    printf 'CONNECT %s HTTP/1.1\r\nHost: %s' "$1" "$1"
}

get() { # $1=絕對網址 $2=Host header
    printf 'GET %s HTTP/1.1\r\nHost: %s\r\nConnection: close' "$1" "$2"
}

wait_ready() { # $1=host
    i=0
    until nc -z -w 1 "$1" "$PROXY_PORT" 2>/dev/null; do
        i=$((i + 1))
        [ "$i" -ge 30 ] && { echo "FAIL  proxy $1 not ready"; exit 1; }
        sleep 1
    done
}

wait_ready "$PROXY_HOST"

# 只取 IPv4 答案 (排除 DNS server 那行的 `位址:53` 與 IPv6)
target_ip=$(nslookup allowed.test 2>/dev/null | awk '/^Address: [0-9.]+$/ { ip = $2 } END { print ip }')
[ -n "$target_ip" ] || { echo "FAIL  cannot resolve allowed.test"; exit 1; }

# 白名單基本行為
check allow "CONNECT 白名單網域" "$(connect allowed.test:443)"
check allow "CONNECT 白名單網域 (大小寫不同，同一主機)" "$(connect ALLOWED.TEST:443)"
check allow "CONNECT .wild.test 的子網域" "$(connect x.wild.test:443)"
check allow "CONNECT .wild.test 本身" "$(connect wild.test:443)"
check allow "GET 白名單網域 (http)" "$(get http://allowed.test/ allowed.test)"
check deny "CONNECT 白名單外網域" "$(connect denied.test:443)"
check deny "GET 白名單外網域 (http)" "$(get http://denied.test/ denied.test)"

# 名稱變形
check deny "未以 . 開頭的項目不含子網域" "$(connect sub.allowed.test:443)"
check deny "白名單網域作為前綴 (allowed.test.denied.test)" "$(connect allowed.test.denied.test:443)"
check deny "白名單網域作為後綴片段 (xallowed.test)" "$(connect xallowed.test:443)"
check deny "白名單外網域加結尾 ." "$(connect denied.test.:443)"
check deny "百分比編碼 (allowed%2etest)" "$(connect allowed%2etest:443)"
# Squid 7 在存取控制前就以 400 拒絕不合法的 authority；6 以前為 403。兩者都不放行
check reject "userinfo 混淆 (allowed.test@denied.test)" "$(connect allowed.test@denied.test:443)"
check deny "目的地為 IP" "$(connect "$target_ip":443)"

# header 混淆
check deny "CONNECT 白名單外網域，Host 偽造為白名單" \
    "$(printf 'CONNECT denied.test:443 HTTP/1.1\r\nHost: allowed.test:443')"
check deny "GET 白名單外網址，Host 偽造為白名單" "$(get http://denied.test/ allowed.test)"

# port 限制
check deny "CONNECT 非 443 port" "$(connect allowed.test:80)"
check deny "CONNECT 非 443 port (22)" "$(connect allowed.test:22)"
check deny "GET 非 80/443 port" "$(get http://allowed.test:8080/ allowed.test:8080)"

# host:port 規則 (ports.conf)：只開列出的來源、主機與 port。ssh.test 只收 CONNECT
check allow "host:port：列出的主機與 port" "$(connect ssh.test:22)"
check allow "host:port：大小寫不同，同一主機" "$(connect SSH.test:22)"
check deny "host:port：同一主機的其他 port" "$(connect ssh.test:2222)"
check deny "host:port：不連帶開 443" "$(connect ssh.test:443)"
check deny "host:port：不連帶開 80" "$(get http://ssh.test/ ssh.test)"
check deny "host:port：只收 CONNECT 的項目，GET 不放行" "$(get http://ssh.test:22/ ssh.test:22)"
check deny "host:port：不含子網域" "$(connect sub.ssh.test:22)"
check deny "host:port：改用同一主機的 IP" "$(connect "$target_ip":22)"
check deny "host:port：其他白名單網域的 22" "$(connect wild.test:22)"
check deny "host:port：其他來源的規則" "$(connect denied.test:22)"
check deny "host:port：解析到本機的名稱" "$(connect loop.test:22)"
check reject "host:port：port 溢位 (65558 = 22 + 65536)" "$(connect ssh.test:65558)"
check reject "host:port：userinfo 混淆" "$(connect ssh.test@denied.test:22)"
check deny "host:port：Host 偽造" "$(printf 'CONNECT denied.test:22 HTTP/1.1\r\nHost: ssh.test:22')"

# host:port 與 IP 的一般 HTTP 請求：只限 http://，其他條件與 CONNECT 相同
ip=10.231.250.80
check allow "HTTP：列出的主機與 port" "$(get http://web.test:8080/ web.test:8080)"
check allow "HTTP：同一項目的 CONNECT" "$(connect web.test:8080)"
check allow "HTTP：POST" "$(printf 'POST http://web.test:8080/ HTTP/1.1\r\nHost: web.test:8080\r\nContent-Length: 0\r\nConnection: close')"
check allow "HTTP：列出的 IP 與 port" "$(get "http://$ip:8080/" "$ip:8080")"
check allow "HTTP：只寫 IP 的 80" "$(get "http://$ip/" "$ip")"
check allow "HTTP：只寫 IP 的 443 (CONNECT)" "$(connect "$ip:443")"
check allow "HTTP：只寫 IP 的 80 (CONNECT)" "$(connect "$ip:80")"
check deny "HTTP：同一主機的其他 port" "$(get http://web.test:2222/ web.test:2222)"
check deny "HTTP：host:port 不連帶開 80" "$(get http://web.test/ web.test)"
check deny "HTTP：IP 的其他 port" "$(get "http://$ip:2222/" "$ip:2222")"
check deny "HTTP：不含子網域" "$(get http://sub.web.test:8080/ sub.web.test:8080)"
check deny "HTTP：改用列出主機的 IP" "$(get "http://$target_ip:8080/" "$target_ip:8080")"
check deny "HTTP：指向列出 IP 的其他名稱" "$(get http://byname.test/ byname.test)"
check deny "HTTP：Host 偽造為列出的主機" "$(get http://denied.test:8080/ web.test:8080)"
check deny "HTTP：其他來源的規則" "$(get http://denied.test:8080/ denied.test:8080)"
check deny "HTTP：解析到本機的名稱" "$(get http://loop.test:8080/ loop.test:8080)"
check deny "HTTP：雲端 metadata" "$(get http://169.254.169.254/ 169.254.169.254)"
check deny "HTTP：loopback" "$(get http://127.0.0.1:8080/ 127.0.0.1:8080)"
check deny "HTTP：loopback 的數字寫法" "$(get http://2130706433:8080/ web.test:8080)"
# Squid 把 IPv4-mapped IPv6 換成 IPv4 再比對：同一個目的地，結果與 IPv4 的寫法相同
check allow "HTTP：列出的 IP 的 IPv4-mapped IPv6" "$(get "http://[::ffff:$ip]:8080/" "$ip:8080")"
check deny "HTTP：loopback 的 IPv4-mapped IPv6" "$(get "http://[::ffff:127.0.0.1]:8080/" "$ip:8080")"
check deny "HTTP：未列出 IP 的 IPv4-mapped IPv6" "$(get "http://[::ffff:$target_ip]:8080/" "$ip:8080")"
check reject "HTTP：userinfo 混淆" "$(get http://web.test:8080@denied.test:8080/ web.test:8080)"
check reject "HTTP：port 溢位 (73616 = 8080 + 65536)" "$(get http://web.test:73616/ web.test:73616)"
check deny "HTTP：ftp:// 不放行" "$(get ftp://web.test:8080/ web.test:8080)"
check reject "HTTP：https:// 不由 Squid 代連" "$(get https://web.test:8080/ web.test:8080)"

# 本次執行的唯一標記：稽核 log 檢查只認這次的紀錄 (volume 若殘留舊紀錄也不會誤判)
run_id="run$$x$(date +%s)"
check deny "最後一筆請求 (含本次標記)" "$(get "http://allowed.test:8080/$run_id" allowed.test:8080)"

check allow "網址含 query 與帳密 (下面檢查 log)" "$(get "http://u:USERSECRET@web.test:8080/q?k=QUERYSECRET" web.test:8080)"

# 不經 proxy 無法直連外部：internal network 沒有 default route (不實際連線外部位址)
if ip route 2>/dev/null | grep -q '^default'; then
    echo "FAIL  存在 default route (internal network 未隔離)"
    failures=$((failures + 1))
else
    echo "PASS  沒有 default route，無法直連外部"
fi

# 沒有 host:port 規則的 egress (egress-oberon、egress-github)：白名單網域仍只有 80、443
if [ -n "$NOPORTS_PROXY_HOST" ]; then
    wait_ready "$NOPORTS_PROXY_HOST"
    MAIN_PROXY_HOST="$PROXY_HOST"
    PROXY_HOST="$NOPORTS_PROXY_HOST"
    check allow "沒有 ports.conf：白名單網域的 443" "$(connect allowed.test:443)"
    check deny "沒有 ports.conf：白名單網域的 22" "$(connect allowed.test:22)"
    check deny "沒有 ports.conf：其他 egress 的 host:port" "$(connect ssh.test:22)"
    PROXY_HOST="$MAIN_PROXY_HOST"
fi

# 其他主機用的 egress：5140 由 PROXY protocol 的第一行得知是哪一台 (10.231.2.10 起)，規則依它判斷
if [ -n "$HOSTS_PROXY_HOST" ]; then
    wait_ready "$HOSTS_PROXY_HOST"
    MAIN_PROXY_HOST="$PROXY_HOST"
    PROXY_HOST="$HOSTS_PROXY_HOST"
    check deny "其他主機：不經 5140 (來源是容器自己) 什麼都不放行" "$(connect allowed.test:443)"
    PROXY_PORT=5140
    from() { printf 'PROXY TCP4 %s 10.231.2.1 1 5140\r\n%s' "$1" "$2"; }
    check allow "其他主機：白名單網域" "$(from 10.231.2.10 "$(connect allowed.test:443)")"
    check allow "其他主機：host:port" "$(from 10.231.2.11 "$(get http://web.test:8080/ web.test:8080)")"
    check allow "其他主機：只給它的網域" "$(from 10.231.2.10 "$(connect only.test:443)")"
    check allow "其他主機：只給它的 host:port" "$(from 10.231.2.10 "$(connect ssh.test:22)")"
    check deny "其他主機：別台的網域" "$(from 10.231.2.11 "$(connect only.test:443)")"
    check deny "其他主機：別台的 host:port" "$(from 10.231.2.11 "$(connect ssh.test:22)")"
    check deny "其他主機：沒有開啟的編號" "$(from 10.231.2.12 "$(connect allowed.test:443)")"
    check deny "其他主機：這台的 Agent 的位址" "$(from 10.231.0.10 "$(connect allowed.test:443)")"
    check deny "其他主機：白名單外" "$(from 10.231.2.10 "$(connect denied.test:443)")"
    check deny "其他主機：網域解析到本機" "$(from 10.231.2.10 "$(connect loop.test:443)")"
    check deny "其他主機：host:port 解析到本機" "$(from 10.231.2.10 "$(get http://loop.test:8080/ loop.test:8080)")"
    check deny "其他主機：雲端 metadata" "$(from 10.231.2.10 "$(get http://169.254.169.254/ 169.254.169.254)")"
    check deny "其他主機：X-Forwarded-For 冒充" \
        "$(from 10.231.2.11 "$(printf 'CONNECT only.test:443 HTTP/1.1\r\nHost: only.test:443\r\nX-Forwarded-For: 10.231.2.10')")"
    # 第一行之後由 worker 決定：再送一次 PROXY 不能換成別台
    check reject "其他主機：第二行再冒充 PROXY" "$(from 10.231.2.11 "$(from 10.231.2.10 "$(connect only.test:443)")")"
    check reject "其他主機：PROXY UNKNOWN" "$(printf 'PROXY UNKNOWN\r\n%s' "$(connect allowed.test:443)")"
    # 沒有 PROXY 的一行：Squid 直接關閉連線
    check no-response "其他主機：沒有標明來源" "$(connect allowed.test:443)"
    PROXY_HOST="$MAIN_PROXY_HOST"
    PROXY_PORT=3128
fi

# 未掛載 allowlist 時 fail closed
if [ -n "$EMPTY_PROXY_HOST" ]; then
    wait_ready "$EMPTY_PROXY_HOST"
    PROXY_HOST="$EMPTY_PROXY_HOST"
    check deny "未掛載 allowlist：原白名單網域也被拒絕" "$(connect allowed.test:443)"
    check deny "未掛載 allowlist：GET 被拒絕" "$(get http://allowed.test/ allowed.test)"
fi

# 稽核：同一份 access log 以 TCP 即時送到 audit，放行與拒絕都要有紀錄 (含最後幾筆，不可被暫存)
if [ -n "$AUDIT_LOG" ]; then
    sleep 2 # CONNECT tunnel 在連線結束時才記錄
    log_has() { # $1=說明 $2=ERE
        if grep -qE "$2" "$AUDIT_LOG" 2>/dev/null; then pass "$1"; else fail "$1"; fi
    }
    log_has "稽核 log：被拒絕的 CONNECT" 'TCP_DENIED/403 +[0-9]+ CONNECT denied\.test:443 '
    log_has "稽核 log：被拒絕的 IP 目的地" "TCP_DENIED/403 +[0-9]+ CONNECT $target_ip:443 "
    log_has "稽核 log：被拒絕的非 443 port" 'TCP_DENIED/403 +[0-9]+ CONNECT allowed\.test:22 '
    log_has "稽核 log：最後一筆請求即時送達 (不被暫存)" "TCP_DENIED/403 +[0-9]+ GET http://allowed\\.test:8080/$run_id "
    # query 與帳密不寫進 log (Squid 的 strip_query_terms)
    log_has "稽核 log：host:port 的 GET" 'TCP_MISS/[0-9]{3} +[0-9]+ GET http://web\.test:8080/q\? '
    if grep -qE 'QUERYSECRET|USERSECRET' "$AUDIT_LOG"; then fail "稽核 log 含 query 或帳密"; else pass "稽核 log 不含 query 與帳密"; fi
    # client 不在 audit network，無法直接寫入稽核端
    if nc -z -w 2 audit.invalid 5140 2>/dev/null; then fail "client 可連到稽核端"; else pass "client 連不到稽核端 (無法偽造紀錄)"; fi
    log_has "稽核 log：放行的 CONNECT" 'TCP_TUNNEL/200 +[0-9]+ CONNECT allowed\.test:443 '
    log_has "稽核 log：放行的 GET" 'TCP_MISS/[0-9]{3} +[0-9]+ GET http://allowed\.test/ '
fi

# 稽核端不存在時 fail closed：squid 啟動失敗，proxy port 不開放
if [ -n "$NOAUDIT_PROXY_HOST" ]; then
    sleep 3
    if nc -z -w 2 "$NOAUDIT_PROXY_HOST" "$PROXY_PORT" 2>/dev/null; then
        fail "稽核端不存在時 egress 仍在服務"
    else
        pass "稽核端不存在：egress 不啟動 (fail closed)"
    fi
fi

if [ "$failures" -ne 0 ]; then
    echo "$failures case(s) failed"
    exit 1
fi
echo "all cases passed"
