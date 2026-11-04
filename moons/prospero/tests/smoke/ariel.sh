#!/bin/sh
# 模擬 Ariel：在 egress-net 以 TCP 送兩行 Squid access log，時間為現在
set -eu
now=$(date +%s)
printf '%s.000 5 10.0.0.9 TCP_TUNNEL/200 1234 CONNECT github.com:443 - HIER_DIRECT/x -\n%s.000 0 10.0.0.9 TCP_DENIED/403 3300 CONNECT smoke-denied.test:443 - HIER_NONE/- text/html\n' "$now" "$now" | nc -w 2 audit.invalid 5140
echo sent-egress
