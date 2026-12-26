#!/bin/sh
# 實際啟動 image：唯讀、無 capability、沒有網路。用法：image.sh <docker|podman> <image>
set -eu
engine=$1
image=$2
name=cressida-image-test
trap '"$engine" rm -f "$name" >/dev/null 2>&1 || true' EXIT
"$engine" run -d --name "$name" --read-only --network none --tmpfs /tmp:size=1g --tmpfs /data:uid=65532,gid=65532 \
  --cap-drop ALL --security-opt no-new-privileges:true "$image" >/dev/null
i=0
until "$engine" exec "$name" /cressida health; do
  i=$((i + 1))
  [ "$i" -lt 20 ] || { "$engine" logs "$name"; exit 1; }
  sleep 1
done
"$engine" exec "$name" osv-scanner --version
# 沒有漏洞資料、沒有網路：列得出套件，但不能當成檢查過
out=$(printf '%s' '{"files":[{"path":"requirements.txt","new":"requests==2.0.0\n"}]}' | "$engine" exec -i "$name" /cressida scan)
echo "$out"
case $out in *'"vulns_unchecked"'*) ;; *) echo "a scan without data must say so"; exit 1 ;; esac
case $out in *'"unchecked":"failed"'* | *'"unchecked":"timeout"'*) ;; *) echo "a failed lookup must say so"; exit 1 ;; esac
