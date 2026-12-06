#!/bin/sh
# 建置時安裝程式分析工具 (Containerfile 呼叫，以 root 執行)：
#   install-code-tools.sh ast-grep             ast-grep → /opt/uran/bin/ast-grep (一律安裝)
#   install-code-tools.sh lsp "<languages>"     agent.lsp 的 language server → /opt/uran/lsp/<語言>/server
# 版本與 SHA-256 由 build arg 傳入 (runtime/compose.yml 固定)；下載的檔案比對 SHA-256，不符就失敗。
# 不在建置時讀上游附的 checksum：與檔案同源，上游被入侵時會一起被換掉。
# 只解壓需要的路徑，拒絕絕對路徑、`..` 與 link；不執行套件內的任何 script
set -euf

fail() {
  echo "install-code-tools: $*" >&2
  exit 1
}

case "$(uname -m)" in
  x86_64) arch=x64 sha_ast="${AST_GREP_SHA256_X86_64:-}" sha_ts="${TS_LSP_SHA256_X86_64:-}" sha_cs="${ROSLYN_LS_SHA256_X86_64:-}" ;;
  aarch64) arch=arm64 sha_ast="${AST_GREP_SHA256_AARCH64:-}" sha_ts="${TS_LSP_SHA256_AARCH64:-}" sha_cs="${ROSLYN_LS_SHA256_AARCH64:-}" ;;
  *) fail "unsupported arch: $(uname -m)" ;;
esac

# 固定版本：x.y.z 或 x.y.z-<prerelease> (只有英數、`.`、`-`)；latest 與空值拒絕
check_version() {
  case "$2" in
    "" | latest | *[!0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ.-]* | [!0123456789]*) fail "$1 must be a fixed version (x.y.z), got '$2'" ;;
  esac
}
check_sha() {
  case "$2" in
    *[!0123456789abcdef]*) fail "$1 malformed (64 lowercase hex; pinned in runtime/compose.yml)" ;;
  esac
  [ "${#2}" -eq 64 ] || fail "$1 missing or malformed (64 lowercase hex; pinned in runtime/compose.yml)"
}

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

# fetch <url> <sha256> <檔名>：下載到 $tmp 並比對 SHA-256
fetch() {
  curl -fsSL --proto '=https' --proto-redir '=https' --retry 3 -o "$tmp/$3" "$1"
  echo "$2  $tmp/$3" | sha256sum -c - >/dev/null || fail "SHA-256 mismatch: $1"
}

# npm 的 tarball：只接受 package/ 底下的一般檔案與資料夾 (不接受 symlink、hard link、裝置檔)，
# 解到 <目的地> (去掉 package/)
untar_npm() {
  if tar -tzf "$1" | grep -qvE '^package/' || tar -tzf "$1" | grep -qE '(^|/)\.\.(/|$)'; then
    fail "unsafe paths in $1"
  fi
  if tar -tvzf "$1" | grep -qvE '^[-d]'; then
    fail "links or special files in $1"
  fi
  mkdir -p "$2"
  tar -xzf "$1" -C "$2" --strip-components=1 --no-same-owner --no-same-permissions
}

# nupkg (zip)：只解 <前綴> 底下的檔案到 <目的地>；路徑含 `..`、絕對路徑或 symlink 時失敗
unzip_prefix() {
  python3 -I - "$1" "$2" "$3" <<'PY'
import os, stat, sys, zipfile
src, prefix, dest = sys.argv[1:]
with zipfile.ZipFile(src) as z:
    n = 0
    for i in z.infolist():
        if not i.filename.startswith(prefix) or i.filename.endswith("/"):
            continue
        rel = i.filename[len(prefix):]
        parts = rel.split("/")
        if rel.startswith("/") or "\\" in rel or any(p in ("", ".", "..") for p in parts):
            sys.exit(f"unsafe path in nupkg: {i.filename!r}")
        if stat.S_ISLNK(i.external_attr >> 16):
            sys.exit(f"symlink in nupkg: {i.filename!r}")
        out = os.path.join(dest, *parts)
        os.makedirs(os.path.dirname(out), exist_ok=True)
        with z.open(i) as r, open(out, "wb") as w:
            w.write(r.read())
        n += 1
    if n == 0:
        sys.exit(f"nothing under {prefix} in nupkg")
PY
}

install_ast_grep() {
  check_version AST_GREP_VERSION "${AST_GREP_VERSION:-}"
  check_sha "AST_GREP_SHA256_<arch>" "$sha_ast"
  pkg="cli-linux-$arch-gnu"
  fetch "https://registry.npmjs.org/@ast-grep/$pkg/-/$pkg-$AST_GREP_VERSION.tgz" "$sha_ast" ast-grep.tgz
  untar_npm "$tmp/ast-grep.tgz" "$tmp/ast-grep"
  install -D -m 755 "$tmp/ast-grep/ast-grep" /opt/uran/bin/ast-grep
  /opt/uran/bin/ast-grep --version
}

install_typescript() {
  check_version TS_LSP_VERSION "${TS_LSP_VERSION:-}"
  check_sha "TS_LSP_SHA256_<arch>" "$sha_ts"
  pkg="typescript-linux-$arch"
  fetch "https://registry.npmjs.org/@typescript/$pkg/-/$pkg-$TS_LSP_VERSION.tgz" "$sha_ts" ts.tgz
  untar_npm "$tmp/ts.tgz" /opt/uran/lsp/typescript/server
  chmod 755 /opt/uran/lsp/typescript/server/lib/tsc
  /opt/uran/lsp/typescript/server/lib/tsc --version
}

install_python() {
  check_version PYRIGHT_VERSION "${PYRIGHT_VERSION:-}"
  check_sha PYRIGHT_SHA256 "${PYRIGHT_SHA256:-}"
  fetch "https://registry.npmjs.org/pyright/-/pyright-$PYRIGHT_VERSION.tgz" "$PYRIGHT_SHA256" pyright.tgz
  untar_npm "$tmp/pyright.tgz" /opt/uran/lsp/python/server
  [ -f /opt/uran/lsp/python/server/langserver.index.js ] || fail "pyright: langserver.index.js not found"
}

install_csharp() {
  check_version ROSLYN_LS_VERSION "${ROSLYN_LS_VERSION:-}"
  check_sha "ROSLYN_LS_SHA256_<arch>" "$sha_cs"
  id="roslyn-language-server.linux-$arch"
  fetch "https://api.nuget.org/v3-flatcontainer/$id/$ROSLYN_LS_VERSION/$id.$ROSLYN_LS_VERSION.nupkg" "$sha_cs" roslyn.nupkg
  dest=/opt/uran/lsp/csharp/server
  mkdir -p "$dest"
  unzip_prefix "$tmp/roslyn.nupkg" "tools/net10.0/linux-$arch/" "$dest"
  chmod 755 "$dest/roslyn-language-server" "$dest/Microsoft.CodeAnalysis.LanguageServer"
}

main() {
  case "${1:-}" in
    ast-grep)
      [ "$#" -eq 1 ] || fail "usage: install-code-tools.sh ast-grep"
      install_ast_grep
      ;;
    lsp)
      [ "$#" -eq 2 ] || fail "usage: install-code-tools.sh lsp <languages>"
      # 語言名稱檢查通過後才組成函式名稱
      "${0%/*}/check-lsp.sh" "$2"
      mkdir -p /opt/uran/lsp
      for l in $2; do
        "install_$l"
      done
      chmod -R a+rX,go-w /opt/uran/lsp
      ;;
    *) fail "usage: install-code-tools.sh ast-grep | lsp <languages>" ;;
  esac
}

# core/tests/sandbox.rs 只載入函式來測試檢查與解壓
[ "${URAN_CODE_TOOLS_NO_MAIN:-}" = 1 ] || main "$@"
