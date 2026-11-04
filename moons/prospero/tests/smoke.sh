#!/bin/sh
# 冒煙測試：啟動兩個 collector，送入事件後以報表驗證。ENGINE 預設 podman，可設為 docker。
# 用法：sh tests/smoke.sh
set -eu
cd "$(dirname "$0")/.."
compose="${ENGINE:-podman} compose"
failures=0
trap '$compose --profile smoke --profile report down -v >/dev/null 2>&1 || true' EXIT

check() { # $1=說明 $2=0 表示通過
    if [ "$2" -eq 0 ]; then echo "PASS  $1"; else echo "FAIL  $1"; failures=$((failures + 1)); fi
}

$compose up -d --wait ${NO_BUILD:+--no-build} egress telemetry
$compose --profile smoke run --rm ariel-sim
agent_out="$($compose --profile smoke run --rm agent-sim)"
printf '%s\n' "$agent_out"
sleep 3 # file exporter flush_interval 1s

# agent 網路連不到 Squid log 接收端，無法偽造網站紀錄
has() { printf '%s\n' "$1" | grep -qF -- "$2" && echo 0 || echo 1; }
check "agent 無法連到 audit.invalid:5140" "$(has "$agent_out" forge-blocked)"
check "超過 512 KiB 的 OTLP 請求被拒絕" "$(has "$agent_out" big-request-rejected)"
check "agent 連不到 health_check port" "$(has "$agent_out" health-blocked)"

out="$($compose --profile report run --rm report --section summary,bash,hosts,denied)"
printf '%s\n' "$out"
for expected in '| tool 呼叫 | 1 (失敗 0) |' '`echo smoke-test`' '| github.com:443 | 1 | 1234 |' '| smoke-denied.test:443 | 1 |' '| 無法解析的紀錄 | 0 |'; do
    check "報表含 $expected" "$(has "$out" "$expected")"
done
check "偽造的網站紀錄不在報表" "$([ "$(has "$out" forged.test)" = 1 ] && echo 0 || echo 1)"

# report 容器沒有網路：連不到 collector
if $compose --profile report run --rm --entrypoint /prospero report health telemetry:13133 >/dev/null 2>&1; then r=1; else r=0; fi
check "report 容器沒有網路" $r

# collector 健康檢查 (compose healthcheck 使用同一指令)
if $compose exec -T telemetry /prospero health 127.0.0.1:13133 >/dev/null 2>&1; then r=0; else r=1; fi
check "collector health_check 正常" $r

[ "$failures" -eq 0 ] || { echo "$failures case(s) failed"; exit 1; }
echo "all cases passed"
