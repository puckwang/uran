#!/bin/bash
# uran-bg：在 agent 容器內以背景執行長時間的程式 (例如 dev server)，回合結束 (`claude -p` 結束) 後繼續執行。
# 經 Bash tool 呼叫。`--` 之後的指令由 hooks/bash-rules.py 拆開比對 deny、ask 規則；managed-settings 為
# `uran-bg start` 另列一條規則：預設執行並通知，使用者可改成詢問或拒絕。list、logs、stop 不受這條規則限制。
#
#   uran-bg start <名稱> [--cwd 目錄] -- <指令…>   以新的 session (setsid) 執行，輸出寫到 log
#   uran-bg list                                 名稱、PID、狀態、目錄、指令
#   uran-bg logs <名稱> [行數]                    log 的最後幾行 (預設 50，最多 500)
#   uran-bg stop <名稱>                           TERM 整個 process group，5 秒後仍有成員時 KILL
#
# 狀態在 ~/.cache/uran-bg/<Environment>/<名稱>.{pid,cmd,cwd,log} (agent home 由所有 Environment 共用，PID 各自獨立)；名稱 [a-z0-9][a-z0-9-]{0,31}。log 超過 10 MB 時只留最後 5 MB
# (start 與 logs 時整理)。要讓使用者在自己的電腦上看，另以 MCP 的 request_forward 申請轉送 port。
set -u
environment="${URAN_ENVIRONMENT:-default}"
[[ "$environment" =~ ^[a-z0-9][a-z0-9_-]*$ ]] || environment=default
dir="${HOME}/.cache/uran-bg/$environment"
max_log=$((10 * 1024 * 1024))

die() {
	echo "uran-bg: $*" >&2
	exit 2
}
usage() { die "usage: uran-bg start <name> [--cwd DIR] -- <command...> | list | logs <name> [lines] | stop <name>"; }
check_name() { [[ "${1:-}" =~ ^[a-z0-9][a-z0-9-]{0,31}$ ]] || die "invalid name (use [a-z0-9-], up to 32)"; }
# 程序的開始時間 (/proc/<pid>/stat 第 22 欄；指令名稱可能含空白與括號，從最後一個 `)` 之後數)
started() {
	local stat
	stat=$(cat "/proc/$1/stat" 2>/dev/null) || return 1
	read -ra stat <<<"${stat##*)}"
	echo "${stat[19]}"
}
# pid 檔 (`<pid> <開始時間> <容器的 pid 1 的開始時間>`) 的 pid
pid_of() { cut -d ' ' -f 1 "$dir/$1.pid"; }
# 執行中：我們啟動的 process group 還有成員 (zombie 不算)，包括 leader 先結束、子程序還在的。
# 容器重啟後 pid 會被重用：leader 還在時比對它的開始時間，不在時比對 pid 1 的
alive() {
	local pid start boot now
	read -r pid start boot 2>/dev/null <"$dir/$1.pid" || return 1
	[[ "$pid" =~ ^[0-9]+$ && "$start" =~ ^[0-9]+$ ]] || return 1
	if now=$(started "$pid"); then
		[ "$now" = "$start" ] || return 1
	else
		[ -n "$boot" ] && [ "$(started 1)" = "$boot" ] || return 1
	fi
	ps -eo pgid=,stat= | awk -v g="$pid" '$1 == g && $2 !~ /^Z/ { found = 1 } END { exit !found }'
}
trim_log() {
	local f="$dir/$1.log" size
	size=$(stat -c %s "$f" 2>/dev/null || echo 0)
	if [ "$size" -gt "$max_log" ]; then
		tail -c $((max_log / 2)) "$f" >"$f.tmp" && cat "$f.tmp" >"$f" && rm -f -- "$f.tmp"
	fi
}

mkdir -p "$dir" && chmod 700 "$dir" || die "cannot create $dir"
cmd="${1:-}"
shift || true
case "$cmd" in
start)
	name="${1:-}"
	check_name "$name"
	shift
	cwd="$PWD"
	if [ "${1:-}" = "--cwd" ]; then
		[ $# -ge 2 ] || usage
		cwd="$2"
		shift 2
	fi
	[ "${1:-}" = "--" ] || usage
	shift
	[ $# -ge 1 ] || usage
	[ -d "$cwd" ] || die "no such directory: $cwd"
	alive "$name" && die "$name is already running (uran-bg stop $name first)"
	trim_log "$name"
	printf '%q ' "$@" >"$dir/$name.cmd"
	printf '%s\n' "$cwd" >"$dir/$name.cwd"
	printf '\n=== %s start: %s\n' "$(date -u +%FT%TZ)" "$(cat "$dir/$name.cmd")" >>"$dir/$name.log"
	# setsid：新的 session 與 process group (回合結束時不會一起被結束)；stdin 關閉。
	# URAN_BG：uran 停止 Remote Control 的 server 時略過背景程式 (core/src/commands/agent.rs 的 STOP_SCRIPT)
	(cd "$cwd" && export URAN_BG="$name" && exec setsid "$@" </dev/null >>"$dir/$name.log" 2>&1) &
	pid=$!
	echo "$pid $(started "$pid") $(started 1)" >"$dir/$name.pid"
	sleep 1
	if alive "$name"; then
		echo "started $name (pid $pid); logs: uran-bg logs $name"
	else
		echo "uran-bg: $name exited right away; last log lines:" >&2
		tail -n 20 "$dir/$name.log" >&2
		exit 1
	fi
	;;
list)
	shopt -s nullglob
	for f in "$dir"/*.cmd; do
		name=$(basename "$f" .cmd)
		if alive "$name"; then state="running pid $(pid_of "$name")"; else state="exited"; fi
		printf '%s\t%s\t%s\t%s\n' "$name" "$state" "$(cat "$dir/$name.cwd" 2>/dev/null)" "$(cat "$f")"
	done
	;;
logs)
	name="${1:-}"
	check_name "$name"
	lines="${2:-50}"
	[[ "$lines" =~ ^[0-9]{1,3}$ ]] && [ "$lines" -ge 1 ] && [ "$lines" -le 500 ] || die "lines must be 1-500"
	[ -f "$dir/$name.log" ] || die "no such job: $name"
	trim_log "$name"
	tail -n "$lines" "$dir/$name.log"
	;;
stop)
	name="${1:-}"
	check_name "$name"
	[ -f "$dir/$name.cmd" ] || die "no such job: $name"
	if alive "$name"; then
		pid=$(pid_of "$name")
		kill -TERM -- "-$pid" 2>/dev/null
		for _ in 1 2 3 4 5 6 7 8 9 10; do
			alive "$name" || break
			sleep 0.5
		done
		alive "$name" && kill -KILL -- "-$pid" 2>/dev/null
		echo "stopped $name"
	else
		echo "$name is not running"
	fi
	rm -f -- "$dir/$name.pid"
	;;
*) usage ;;
esac
