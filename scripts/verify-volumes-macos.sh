#!/bin/bash
# 在同一隔离窗口观测侧边栏模型, 不读取或打印其他卷名
set -euo pipefail
root=$(mktemp -d "${TMPDIR:-/tmp}/xfm-volumes.XXXXXXXX")
name="XFM-$(basename "$root")"
mount="/Volumes/$name"
pid=""
mounted=0
cleanup() {
    if [[ -n "$pid" ]]; then kill "$pid" 2>/dev/null || true; wait "$pid" || true; fi
    if [[ $mounted == 1 ]]; then hdiutil detach "$mount" -quiet || exit 1; fi
    if [[ "$root" == */xfm-volumes.???????? && -d "$root" && ! -L "$root" ]]; then
        /usr/bin/find -x "$root" -depth -delete
    fi
}
trap cleanup EXIT
mkdir "$root/profile" "$root/view"
hdiutil create -quiet -size 32m -fs HFS+ -volname "$name" "$root/probe.dmg"
[[ ! -e "$mount" ]]
XFM_SESSION_DIR="$root/profile" XFM_TEST_VOLUME="$mount" "$1" "$root/view" >"$root/log" 2>&1 &
pid=$!
wait_for() {
    for _ in {1..60}; do
        kill -0 "$pid" || return 1
        if [[ "$(grep '^XFM_TEST_VOLUME ' "$root/log" | tail -1 || true)" == "XFM_TEST_VOLUME visible=$1" ]]; then
            printf 'Sidebar volume visible=%s\n' "$1"
            return 0
        fi
        sleep 0.2
    done
    echo "Sidebar volume transition timed out"
    return 1
}
wait_for false
hdiutil attach -quiet -readonly -noautoopen -mountpoint "$mount" "$root/probe.dmg"
mounted=1
wait_for true
hdiutil detach -quiet "$mount"
mounted=0
wait_for false
