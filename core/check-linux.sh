#!/bin/sh
# 確認 Linux 的 binary 在 glibc <版本> 以上的發行版都能執行：sh check-linux.sh <binary> <glibc 版本>
# 需要 readelf (binutils)；release.yml 使用
set -eu
bin="${1:?usage: sh check-linux.sh <binary> <glibc version>}"
max="${2:?usage: sh check-linux.sh <binary> <glibc version>}"

# glibc 與 libgcc 以外的函式庫不是每個發行版都有
needed="$(readelf -dW "$bin" | sed -n 's/.*(NEEDED).*\[\(.*\)\]$/\1/p')"
test -n "$needed" || { echo "$bin: cannot read its libraries" >&2; exit 1; }
for lib in $needed; do
  case "$lib" in
    libc.so.6 | libm.so.6 | libgcc_s.so.1 | libdl.so.2 | libpthread.so.0 | librt.so.1 | ld-linux-x86-64.so.2 | ld-linux-aarch64.so.1) ;;
    *) echo "$bin needs $lib" >&2; exit 1 ;;
  esac
done

newest="$(readelf -VW "$bin" | grep -o 'GLIBC_[0-9][0-9.]*' | sed 's/GLIBC_//' | sort -Vu | tail -n1)"
test -n "$newest" || { echo "$bin: cannot read its glibc version" >&2; exit 1; }
test "$(printf '%s\n%s\n' "$newest" "$max" | sort -V | tail -n1)" = "$max" \
  || { echo "$bin needs glibc $newest, newer than $max" >&2; exit 1; }
"$bin" --version
echo "needs glibc $newest; libraries: $(echo $needed)"
