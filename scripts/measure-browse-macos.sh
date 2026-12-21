#!/bin/bash
set -euo pipefail

binary=${1:-"$HOME/Projects/XFM/target/aarch64-apple-darwin/release/XFM"}
scratch="$(mktemp -d "${TMPDIR:-/tmp}/xfm-browse.XXXXXXXX")"
scratch="$(cd "$scratch" && pwd -P)"
app_pid=
cleanup() {
    if [[ -n "$app_pid" ]]; then
        kill "$app_pid" 2>/dev/null || true
        wait "$app_pid" 2>/dev/null || true
    fi
    # 只清理本次 mktemp 创建的测试目录.
    case "${scratch##*/}" in
        xfm-browse.????????) /bin/rm -rf -- "$scratch" ;;
    esac
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

printf '\nMac desktop browse benchmark\n'
for count in ${XFM_BROWSE_CASES:-1000 10000 100000}; do
    [[ "$count" =~ ^(1000|10000|100000)$ ]] || exit 1
    path="$scratch/$count"
    mkdir "$path"
    for ((start=1; start<=count; start+=512)); do
        names=()
        for ((i=start; i<start+512 && i<=count; i++)); do names+=("$path/file$i.txt"); done
        /usr/bin/touch "${names[@]}"
    done

    log="$scratch/$count.log"
    required=1
    if [[ "$count" == 100000 && -n "${XFM_BROWSE_REFRESH:-}" ]]; then required=2; fi
    XFM_SESSION_DIR="$scratch/session" XFM_BROWSE_PROBE=1 "$binary" "$path" >"$log" 2>&1 &
    app_pid=$!
    deadline=$((SECONDS+45))
    until [[ $(grep -Ec "XFM_BROWSE ready_ms=[0-9]+ entries=$count " "$log" || true) -ge $required ]]; do
        if ! kill -0 "$app_pid" 2>/dev/null || ((SECONDS >= deadline)); then
            cat "$log"
            printf 'No matching desktop frame for %s entries.\n' "$count" >&2
            exit 1
        fi
        sleep 0.02
    done
    grep -E '^XFM_(BROWSE|START) ' "$log"
    printf 'entries=%s rss_kib=%s\n' "$count" "$(ps -o rss= -p "$app_pid" | tr -d '[:space:]')"
    if [[ "$count" == 1000 ]]; then
        sleep 2
        begin=$(ps -o time= -p "$app_pid")
        sleep 4
        printf 'idle_4s cpu_start=%s cpu_end=%s rss_kib=%s\n' "$begin" "$(ps -o time= -p "$app_pid")" "$(ps -o rss= -p "$app_pid")"
    fi
    kill "$app_pid"
    wait "$app_pid" 2>/dev/null || true
    app_pid=
done
