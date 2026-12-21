#!/bin/bash
# 向独立的临时应用发送重新打开事件, 不触碰已安装的 XFM 或用户配置
set -euo pipefail
root=$(mktemp -d "${TMPDIR:-/tmp}/xfm-probe-dock-XXXXXXXX")
root=$(cd "$root" && pwd -P)
app="$root/XFM-Dock-Probe.app"
log="$root/dock.log"
pid=
cleanup() {
    if [[ -n "$pid" ]]; then
        kill "$pid" 2>/dev/null || true
        wait "$pid" 2>/dev/null || true
    fi
    if [[ ${root##*/} == xfm-probe-dock-???????? && ! -L "$root" ]]; then
        /usr/bin/find -x "$root" -depth -delete
    fi
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
mkdir -p "$app/Contents/MacOS" "$root/source" "$root/config"
cp "$1" "$app/Contents/MacOS/XFM"
cat > "$app/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>com.mobius.xfm.docktest.${root##*-}</string>
<key>CFBundleExecutable</key><string>XFM</string>
<key>CFBundleName</key><string>XFM Dock Probe</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleDocumentTypes</key><array><dict>
<key>CFBundleTypeName</key><string>Folder</string>
<key>CFBundleTypeRole</key><string>Viewer</string>
<key>LSHandlerRank</key><string>Alternate</string>
<key>LSItemContentTypes</key><array><string>public.folder</string></array>
</dict></array>
</dict></plist>
EOF
codesign --force --sign - --timestamp=none "$app"
XFM_BROWSE_PROBE=1 XFM_SESSION_DIR="$root/config" XFM_LIFECYCLE_PROBE="$root" XFM_DOCK_PROBE=1 \
    "$app/Contents/MacOS/XFM" "$root/source" >"$log" 2>&1 &
pid=$!
deadline=$((SECONDS+32))
await_stage() {
    until grep -q "^XFM_DOCK $1$" "$log"; do
        if ! kill -0 "$pid" 2>/dev/null || grep -q '^XFM_DOCK failed' "$log" || ((SECONDS >= deadline)); then
            tail -n 20 "$log"
            return 1
        fi
        sleep 0.1
    done
}
for round in 1 2; do
    await_stage "hidden $round"
    /usr/bin/open -a "$app" --env "XFM_SESSION_DIR=$root/config"
    await_stage "restored $round"
done
mkdir "$root/external space #1"
/usr/bin/open -a "$app" "$root/external space #1"
await_stage "folder opened"
printf 'probe' > "$root/source/selected #1.txt"
/usr/bin/open -a "$app" "$root/source/selected #1.txt"
await_stage passed
grep '^XFM_DOCK' "$log"
[[ $(grep -c '^XFM_DOCK callback$' "$log") -ge 2 ]]
