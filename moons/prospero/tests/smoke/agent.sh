#!/bin/sh
# 模擬 agent：在 agent-net 送一筆 OTLP tool_result；並嘗試偽造網站紀錄 (audit.invalid:5140 應連不到)
set -eu
now=$(date +%s)
otlp=$(printf '{"resourceLogs":[{"resource":{"attributes":[{"key":"uran.project","value":{"stringValue":"smoke"}}]},"scopeLogs":[{"logRecords":[{"timeUnixNano":"%s000000000","attributes":[{"key":"event.name","value":{"stringValue":"tool_result"}},{"key":"tool_name","value":{"stringValue":"Bash"}},{"key":"success","value":{"stringValue":"true"}},{"key":"tool_input","value":{"stringValue":"{\\"command\\":\\"echo smoke-test\\"}"}}]}]}]}]}' "$now")
wget -q -O /dev/null --header 'Content-Type: application/json' --post-data "$otlp" http://telemetry:4318/v1/logs
echo sent-otlp
if printf '%s.000 5 10.0.0.9 TCP_TUNNEL/200 1 CONNECT forged.test:443 - HIER_DIRECT/x -\n' "$now" | nc -w 2 audit.invalid 5140 2>/dev/null; then
    echo "FORGED"
else
    echo "forge-blocked"
fi
# health_check 只綁 127.0.0.1，agent 連不到
if nc -z -w 2 telemetry 13133 2>/dev/null; then echo "health-reachable"; else echo "health-blocked"; fi
# 超過 512 KiB 的請求應被拒絕
head -c 600000 /dev/zero | tr '\0' 'a' > /tmp/big
if wget -q -O /dev/null --header 'Content-Type: application/json' --post-file /tmp/big http://telemetry:4318/v1/logs 2>/dev/null; then code=accepted; else code=rejected; fi
echo "big-request-$code"
