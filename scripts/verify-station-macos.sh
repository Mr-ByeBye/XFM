#!/bin/bash
# 只由 -FullRegression -VerifyStation 触发, 不访问系统剪贴板或现有卷的文件
set -euo pipefail
binary=$1
toolchain=$2
target=$3
root=$(mktemp -d "${TMPDIR:-/tmp}/xfm-probe-station-XXXXXXXX")
root=$(cd "$root" && pwd -P)
mount="$root/volume"
pid=
mounted=0
cleanup() {
    if [[ -n "$pid" ]]; then
        kill "$pid" 2>/dev/null || true
        wait "$pid" 2>/dev/null || true
    fi
    if [[ $mounted == 1 ]]; then
        hdiutil detach "$mount" -quiet || { echo "Cannot detach test volume"; exit 1; }
    fi
    # 挂载点仍有内容时保留整个目录, 不跨卷清理
    if [[ -d "$mount" ]]; then rmdir "$mount" || exit 1; fi
    if [[ ${root##*/} == xfm-probe-station-???????? && ! -L "$root" ]]; then
        /usr/bin/find -x "$root" -depth -delete
    fi
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

small_volume() {
    mkdir "$mount" || return 1
    hdiutil create -quiet -size 32m -fs HFS+ -volname XFMTest "$root/small.dmg" || return 1
    hdiutil attach -quiet -nobrowse -mountpoint "$mount" "$root/small.dmg" || return 1
    mounted=1
    XFM_TEST_SMALL_VOLUME="$mount" rustup run "$toolchain" cargo test --locked --release \
        --target "$target" -p xfm-filesystem --test moving small_volume_rejects_copy_and_cross_device_move \
        -- --ignored --exact --nocapture || return 1
    hdiutil detach "$mount" -quiet || return 1
    mounted=0
}

station() {
    mkdir "$root/source" "$root/target"
    for i in 0 2 3 4 5 6 7 8 9; do printf 'station %s' "$i" > "$root/source/$i.txt"; done
    # 自包含的单页 PDF, 交叉引用表按字节记录偏移
    cat > "$root/source/1.pdf" <<'PDF'
%PDF-1.4
1 0 obj
<< /Type /Catalog /Pages 2 0 R >>
endobj
2 0 obj
<< /Type /Pages /Kids [3 0 R] /Count 1 >>
endobj
3 0 obj
<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 200] /Resources <<>> /Contents 4 0 R >>
endobj
4 0 obj
<< /Length 22 >>
stream
0 0 100 100 re 0.5 g f
endstream
endobj
xref
0 5
PDF
    printf '%s\r\n' '0000000000 65535 f' '0000000009 00000 n' '0000000058 00000 n' '0000000115 00000 n' '0000000218 00000 n' >> "$root/source/1.pdf"
    printf '%s\n' 'trailer' '<< /Size 5 /Root 1 0 R >>' 'startxref' '290' '%%EOF' >> "$root/source/1.pdf"
    log="$root/station.log"
    XFM_BROWSE_PROBE=1 XFM_SESSION_DIR="$root/config" XFM_LIFECYCLE_PROBE="$root" XFM_STATION_PROBE=1 \
        "$binary" "$root/source" > "$log" 2>&1 &
    pid=$!
    deadline=$((SECONDS+50))
    until grep -q '^XFM_STATION passed' "$log"; do
        if ! kill -0 "$pid" 2>/dev/null || grep -q '^XFM_STATION failed' "$log" || ((SECONDS >= deadline)); then
            tail -n 25 "$log"
            return 1
        fi
        if [[ ! -f "$root/original.pdf" ]] && grep -q '^XFM_STATION subset' "$log"; then
            mv "$root/source/1.pdf" "$root/original.pdf"
            printf 'replacement' > "$root/source/1.pdf"
        fi
        sleep 0.05
    done
    grep '^XFM_STATION' "$log"
    [[ $(find "$root/target" -type f | wc -l) -eq 3 ]]
    for i in 3 4 5; do cmp "$root/source/$i.txt" "$root/target/$i.txt"; done
    [[ $(find "$root/source" -name '*-*.txt' | wc -l) -eq 2 ]]
    for part in A B; do grep -qx "fragment $part" "$root/source/"*-*.txt; done
    echo "XFM_STATION verified 3 copies and 2 clips"
}

# 两组测试相互独立, 小卷不可用时仍检查原生预览
result=0
small_volume || result=1
swift -e 'import AppKit; for screen in NSScreen.screens { print("XFM_DISPLAY scale", screen.backingScaleFactor) }' || echo "Display scale unavailable"
station
exit "$result"
