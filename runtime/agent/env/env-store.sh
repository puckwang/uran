#!/bin/bash
# 環境元件的 volume (/opt/env；agent 唯讀) 的寫入：由主機的 uran 以一次性容器執行 (沒有網路、沒有 capability)。
# 只搬移檔案，不執行官方 image 裡的任何程式。用法：
#   begin <key> | extract <key> (stdin 為 tar) | commit <key> | render <slot> (stdin 為元件清單) | gc (stdin 為保留的 key)
# 配置：
#   t/<key>/       一個版本的檔案；key 為 <種類>/<完整版本>-<digest 前 12 碼>，寫好後不再改變
#   g/<slot>.<n>/  一個 Environment 的內容：bin/ (指向版本選擇腳本的 symlink)、components (清單)、dotnet/ (各版合併，hard link)、
#                  browsers/ (Playwright 各版的瀏覽器，symlink)
#   e/<slot>       指向目前的 g/<slot>.<n>；以 rename 切換，執行中的容器立即看到
set -euo pipefail
umask 022
readonly ROOT="${URAN_ENV_ROOT:-/opt/env}" SHIM=/opt/uran/env/shim
readonly KEY_RE='^(node|python|rust|dotnet|playwright)/[0-9]{1,5}(\.[0-9]{1,5}){1,2}-[0-9a-f]{12}$'
readonly LINE_RE='^(node|python|rust|dotnet|playwright) [0-9.]{1,17} [0-9.]{1,17} [a-z]+/[0-9.]+-[0-9a-f]{12}$'

die() { echo "env-store: $*" >&2; exit 1; }
# volume 的擁有者不是自己時寫不進去：以 4 結束，uran 據此先執行 env-owner 再重試一次
owned() { [[ -O "$ROOT" ]] || { echo "env-store: the volume is not owned by root" >&2; exit 4; }; }
key() { [[ "$1" =~ $KEY_RE ]] || die "invalid key"; }

# 加進 PATH 的指令：只收這些名稱，官方 image 的 /usr/local/bin 其他檔案不加
commands() {
  case "$1" in
    node) echo "node npm npx corepack" ;;
    python) echo "python python3 python3.* pip pip3 pip3.* pydoc3 idle3" ;;
    rust) echo "cargo cargo-* clippy-driver rustc rustdoc rustfmt rust-gdb rust-lldb" ;;
    dotnet) echo "dotnet dnx" ;;
    playwright) echo playwright ;;
  esac
}

begin() {
  key "$1"
  mkdir -p "$ROOT/t/${1%%/*}" "$ROOT/g" "$ROOT/e"
  rm -rf "$ROOT/t/$1.partial"
  mkdir "$ROOT/t/$1.partial"
}

extract() {
  key "$1"
  local skip=()
  # 只要 Chromium；函式庫都直接在 <arch>-linux-gnu 底下，子目錄 (gcc、LLVM、GStreamer 的外掛等) 不需要
  [[ "$1" != playwright/* ]] || skip=(--wildcards --exclude='ms-playwright/firefox-*' --exclude='ms-playwright/webkit-*'
    --exclude='ms-playwright/.*' --exclude='*-linux-gnu/*/*')
  tar -xf - "${skip[@]}" --no-same-owner --no-same-permissions -C "$ROOT/t/$1.partial"
}

# 複製 $1 (可以是 symlink) 到 $3；實際的檔案要在 $2 底下 (image 的 symlink 不能帶進 volume 以外的檔案)
inside() {
  local real
  real="$(realpath "$1")"
  [[ "$real" == "$2"/* && -f "$real" ]] || die "${1##*/} points outside the library directory"
  cp "$real" "$3"
}

# 官方的 Playwright image 是完整的 Ubuntu：整理成 browsers/、lib/ (Chromium 用到的函式庫)、fonts/ 與 bin/。
# agent image 沒有這些函式庫與字型，由 chromium-view.sh 在啟動瀏覽器時指定。只讀 ELF 的標頭，不執行 image 內的程式
playwright_layout() {
  local part="$1" libs f so real b n=0
  local -A seen=()
  libs=("$part"/*-linux-gnu)
  [[ ${#libs[@]} == 1 && -d "${libs[0]}" && ! -L "${libs[0]}" ]] || die "expected one library directory"
  libs="$(realpath "${libs[0]}")"
  mkdir "$part/out" "$part/out/lib" "$part/out/bin"
  mv "$part/ms-playwright" "$part/out/browsers"
  # 啟動程式換成 chromium-view.sh；headless shell 舊版名為 headless_shell
  for b in "$part"/out/browsers/chromium-*/*/chrome "$part"/out/browsers/chromium_headless_shell-*/*/{chrome-headless-shell,headless_shell}; do
    [[ -f "$b" && ! -L "$b" && -x "$b" ]] || continue
    mv -T "$b" "$b.real"
    ln -s /opt/uran/chromium-view.sh "$b"
    [[ "$b" != */chrome ]] || n=$((n + 1))
  done
  [[ "$n" == 1 ]] || die "expected one Chromium"
  # Playwright 啟動前檢查系統的函式庫，看不到 lib/：有未過期的標記時不檢查 (略過檢查的環境變數每次都印一行)
  for b in "$part"/out/browsers/chromium*/; do
    touch -d 2099-01-01 "${b}DEPENDENCIES_VALIDATED"
  done
  # NSS 在執行時才載入的
  local queue=("$libs"/libsoftokn3.so "$libs"/libfreebl3.so "$libs"/libfreeblpriv3.so "$libs"/libnssckbi.so)
  for so in "${queue[@]}"; do
    [[ ! -f "$so" ]] || inside "$so" "$libs" "$part/out/lib/${so##*/}"
  done
  while IFS= read -r -d '' f; do queue+=("$f"); done \
    < <(find "$part/out/browsers" -type f \( -name '*.real' -o -name '*.so' -o -name '*.so.*' -o -name chrome_crashpad_handler \) -print0)
  while [[ ${#queue[@]} -gt 0 ]]; do
    f="${queue[0]}" queue=("${queue[@]:1}")
    [[ -f "$f" ]] || continue
    while IFS= read -r so; do
      [[ "$so" =~ ^[A-Za-z0-9._+-]+$ && -z "${seen[$so]:-}" ]] || continue
      seen[$so]=1
      case "$so" in
        # glibc 要與 agent image 的 loader 同版：用 image 的
        ld-linux* | libc.so.* | libm.so.* | libdl.so.* | libpthread.so.* | librt.so.* | libresolv.so.* | libutil.so.*) continue ;;
      esac
      if [[ ! -e "$libs/$so" ]]; then
        # Chromium 自帶的 (libvulkan.so.1) 在它的目錄
        [[ -f "${f%/*}/$so" ]] || die "$so is missing in the image"
        continue
      fi
      inside "$libs/$so" "$libs" "$part/out/lib/$so"
      queue+=("$part/out/lib/$so")
    done < <(LC_ALL=C readelf -d "$f" 2>/dev/null | sed -n 's/.*(NEEDED).*\[\(.*\)\]$/\1/p')
  done
  # 字型：設定檔與字型目錄取出後都在 fonts/；啟用的設定 (conf.d) 是指到 conf.avail 的 symlink，換成檔案
  mkdir -p "$part/out/fonts/conf.d"
  for f in "$part"/fonts/conf.d/*.conf; do
    b="${f##*/}"
    for real in "$part/fontconfig/conf.avail/$b" "$part/fonts/conf.avail/$b"; do
      [[ ! -f "$real" || -L "$real" ]] || cp "$real" "$part/out/fonts/conf.d/$b"
    done
  done
  for b in truetype opentype; do
    [[ ! -d "$part/fonts/$b" ]] || mv -T "$part/fonts/$b" "$part/out/fonts/$b"
  done
  # 指到別處 (/etc/alternatives) 的字型 symlink 在這裡無效
  find "$part/out/fonts" -type l -delete
  cat >"$part/out/fonts/fonts.conf" <<'XML'
<?xml version="1.0"?>
<!DOCTYPE fontconfig SYSTEM "urn:fontconfig:fonts.dtd">
<fontconfig>
  <dir prefix="relative">truetype</dir>
  <dir prefix="relative">opentype</dir>
  <dir>/usr/share/fonts</dir>
  <dir prefix="xdg">fonts</dir>
  <dir>~/.fonts</dir>
  <include ignore_missing="yes">conf.d</include>
  <cachedir prefix="xdg">fontconfig</cachedir>
</fontconfig>
XML
  # `playwright` 指令由版本選擇腳本執行 npm 套件 (官方 image 沒有)：這裡只是標記
  printf '#!/bin/sh\nexit 127\n' >"$part/out/bin/playwright"
  chmod 755 "$part/out/bin/playwright"
}

commit() {
  key "$1"
  local dir="$ROOT/t/$1" part="$ROOT/t/$1.partial" top main
  case "${1%%/*}" in
    node) top="$part" main=bin/node ;;
    python) top="$part" main=bin/python3 ;;
    rust)
      # toolchains/<名稱>/：官方 image 只有一個
      local all=("$part"/toolchains/*/)
      [[ ${#all[@]} == 1 ]] || die "expected one Rust toolchain"
      top="${all[0]%/}" main=bin/cargo
      ;;
    dotnet) top="$part/dotnet" main=dotnet ;;
    playwright)
      playwright_layout "$part"
      top="$part/out" main=bin/playwright
      ;;
  esac
  [[ -f "$top/$main" && -x "$top/$main" ]] || die "$main is missing in the image"
  find "$top" -type f -perm /6000 -exec chmod ug-s {} +
  chmod -R go-w,a+rX "$top"
  # 已有的不動：寫好後不再改變，而且可能正在使用
  [[ -d "$dir" ]] || mv -T "$top" "$dir"
  rm -rf "$part"
}

render() {
  [[ "$1" =~ ^[0-9]{1,3}$ ]] || die "invalid slot"
  local slot="$1" gen lines=() line kind want full k c f gone=
  mkdir -p "$ROOT/g" "$ROOT/e"
  while IFS= read -r line || [[ -n "$line" ]]; do
    [[ "$line" =~ $LINE_RE ]] || die "invalid component line"
    read -r kind want full k <<<"$line"
    key "$k"
    [[ "$k" == "$kind/$full-"* ]] || die "invalid component line"
    # 上層據此知道要重新取得 (volume 被刪除時)
    [[ -d "$ROOT/t/$k" ]] || { echo "missing $k"; gone=1; }
    lines+=("$line")
  done
  [[ -z "$gone" ]] || exit 3
  gen="$(mktemp -d "$ROOT/g/$slot.XXXXXXXX")"
  chmod 755 "$gen"
  mkdir "$gen/bin"
  : >"$gen/components"
  for line in "${lines[@]}"; do
    read -r kind want full k <<<"$line"
    echo "$kind $full $k" >>"$gen/components"
    # 檔名的 glob 在目錄內展開
    if [[ "$kind" == dotnet ]]; then cd "$ROOT/t/$k"; else cd "$ROOT/t/$k/bin"; fi
    for c in $(commands "$kind"); do
      [[ -f "$c" && -x "$c" && "$c" =~ ^[A-Za-z0-9._-]+$ ]] && ln -sfn "$SHIM" "$gen/bin/$c"
    done
  done
  # .NET 的多個版本要在同一個目錄：由舊到新合併，host 用最新的
  while read -r k; do
    [[ -n "$k" ]] || continue
    mkdir -p "$gen/dotnet"
    cp -al --remove-destination "$ROOT/t/$k/." "$gen/dotnet/"
  done < <(printf '%s\n' "${lines[@]}" | sed -n 's/^dotnet .* //p' | sort -uV)
  # Playwright 以 build 編號找瀏覽器：多個版本放在同一個目錄
  for line in "${lines[@]}"; do
    [[ "$line" == playwright\ * ]] || continue
    k="${line##* }"
    mkdir -p "$gen/browsers"
    for f in "$ROOT/t/$k"/browsers/*/; do
      f="${f%/}"
      ln -sfn "../../../t/$k/browsers/${f##*/}" "$gen/browsers/${f##*/}"
    done
  done
  f="$ROOT/e/.$slot.$$"
  ln -sfn "../g/${gen##*/}" "$f"
  mv -Tf "$f" "$ROOT/e/$slot"
}

# 沒有 Environment 使用的版本、不是目前的 g/、中斷留下的 partial。stdin：保留的 key，與 `slot <n>`
gc() {
  local keep=" " slots=" " line d k
  while IFS= read -r line || [[ -n "$line" ]]; do
    if [[ "$line" =~ ^slot\ [0-9]{1,3}$ ]]; then slots+="${line#slot } "; else key "$line"; keep+="$line "; fi
  done
  shopt -s nullglob dotglob
  for d in "$ROOT"/e/*; do
    [[ "$slots" == *" ${d##*/} "* ]] || rm -rf "$d"
  done
  local used=" "
  for d in "$ROOT"/e/*; do used+="$(basename "$(readlink "$d")") "; done
  for d in "$ROOT"/g/*; do
    [[ "$used" == *" ${d##*/} "* ]] || rm -rf "$d"
  done
  for d in "$ROOT"/t/*/*; do
    k="${d#"$ROOT"/t/}"
    [[ "$keep" == *" $k "* ]] || rm -rf "$d"
  done
}

cmd="${1:-}"
case "$cmd" in
  begin | extract | commit | render) [[ $# == 2 ]] || die "usage: env-store $cmd <argument>"; owned; "$cmd" "$2" ;;
  gc) owned; gc ;;
  *) die "unknown command" ;;
esac
