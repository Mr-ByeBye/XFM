#!/bin/bash
# 在本次构建的独立快照内执行, 只复制显式列出的文件
set -euo pipefail
toolchain=$1
target=${2:-aarch64-apple-darwin}
case "$target" in
    aarch64-apple-darwin) arch=arm64 ;;
    x86_64-apple-darwin) arch=x86_64 ;;
    *) exit 2 ;;
esac
version=$(awk -F'"' '/^version = "/ {print $2; exit}' Cargo.toml)
[[ "$version" =~ ^[0-9]{4}\.[0-9]{3,4}\.[0-9]{1,2}$ ]]
tag=$(awk -F. '{printf "v%d%04d%02d", $1, $2, $3}' <<< "$version")
stage="$PWD/preview-$arch"
app="$stage/XFM.app"
contents="$app/Contents"
icons="$PWD/XFM-$arch.iconset"
# 只为过渡版保留旧更新器能识别的附件名
legacy=$(tr -d '\r' < packaging/legacy-asset-prefix.txt)
prefix="XFM-$tag"
if [[ "$legacy" =~ ^XFM-Preview-[1-9][0-9]*-$tag$ ]]; then prefix=$legacy; fi
dmg="$PWD/$prefix-macOS-$arch.dmg"
mkdir "$stage" "$icons"
mkdir -p "$contents/MacOS" "$contents/Resources"
cp "$CARGO_TARGET_DIR/$target/release/XFM" "$contents/MacOS/XFM"
chmod 755 "$contents/MacOS/XFM"
[[ "$(lipo -archs "$contents/MacOS/XFM")" == "$arch" ]]
minimum=$(otool -l "$contents/MacOS/XFM" | awk '$1=="cmd" {cmd=$2} $1=="minos" || ($1=="version" && cmd=="LC_VERSION_MIN_MACOSX") {print $2}')
[[ "$minimum" =~ ^[0-9]+\.[0-9]+(\.[0-9]+)?$ ]]
printf 'XFM architecture: %s, deployment target: %s\n' "$arch" "$minimum"
for points in 16 32 128 256 512; do
    sips -z "$points" "$points" assets/icons/xfm.png --out "$icons/icon_${points}x${points}.png" >/dev/null
    sips -z "$((points*2))" "$((points*2))" assets/icons/xfm.png --out "$icons/icon_${points}x${points}@2x.png" >/dev/null
done
iconutil -c icns "$icons" -o "$contents/Resources/XFM.icns"
types="$(dirname "$0")/../packaging/macos/document-types.xml"
test -s "$types"
cat > "$contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleExecutable</key><string>XFM</string>
<key>CFBundleIdentifier</key><string>com.mobius.xfm</string>
<key>CFBundleName</key><string>XFM</string>
<key>CFBundleIconFile</key><string>XFM.icns</string>
<key>CFBundlePackageType</key><string>APPL</string>
$(cat "$types")
<key>CFBundleShortVersionString</key><string>$version</string>
<key>CFBundleVersion</key><string>$version</string>
<key>LSMinimumSystemVersion</key><string>$minimum</string>
<key>NSHighResolutionCapable</key><true/>
</dict></plist>
EOF
plutil -lint "$contents/Info.plist"
# 只声明查看能力, 不把一般文件的默认打开方式指向 XFM
for field in '0:LSItemContentTypes:0 public.folder' '0:CFBundleTypeRole Viewer' '0:LSHandlerRank Alternate' \
             '1:CFBundleTypeName All Files' '1:CFBundleTypeExtensions:0 *' '1:CFBundleTypeRole Viewer' '1:LSHandlerRank Alternate'; do
    [[ "$(/usr/libexec/PlistBuddy -c "Print :CFBundleDocumentTypes:${field%% *}" "$contents/Info.plist")" == "${field#* }" ]]
done
printf 'Document roles verified: public.folder and All Files (*) as alternate viewers\n'
[[ "$(/usr/libexec/PlistBuddy -c 'Print :CFBundleVersion' "$contents/Info.plist")" == "$version" ]]
printf 'Bundle version: [%s]\n' "$version"
cp LICENSE "$contents/Resources/LICENSE.txt"
cp packaging/Preview.txt "$stage/Readme.txt"
cp "packaging/macos/安装说明.txt" "$stage/"
test -s "$stage/安装说明.txt"
cp vendor/gpui/LICENSE-APACHE "$contents/Resources/GPUI-LICENSE.txt"
rustup run "$toolchain" cargo tree --locked --offline -p xfm --target "$target" -e normal --prefix none --format '{p} | {l}' |
    sed -E 's/ \([^)]*\)//g' | grep -v '^xfm' | LC_ALL=C sort -u > "$contents/Resources/ThirdParty.txt"
for notice in LICENSE-MIT NOTICE; do
    test -s "vendor/vuio-media-info/$notice"
    printf '\nvuio-media-info / %s\n' "$notice" >> "$contents/Resources/ThirdParty.txt"
    cat "vendor/vuio-media-info/$notice" >> "$contents/Resources/ThirdParty.txt"
    printf '\n' >> "$contents/Resources/ThirdParty.txt"
done
if [[ "$arch" == arm64 ]]; then xcrun strip -x "$contents/MacOS/XFM"; fi
codesign --force --sign - --timestamp=none "$app"
codesign --verify --strict --verbose "$app"
lipo -verify_arch "$arch" "$contents/MacOS/XFM"
otool -L "$contents/MacOS/XFM"
if [[ "$arch" == arm64 ]]; then
    XFM_BROWSE_CASES=1000 /bin/bash scripts/measure-browse-macos.sh "$contents/MacOS/XFM"
elif [[ "${3:-}" == test-intel ]]; then
    pkgutil --pkg-info com.apple.pkg.RosettaUpdateAuto >/dev/null
    XFM_BROWSE_CASES=1000 /bin/bash scripts/measure-browse-macos.sh "$contents/MacOS/XFM"
else
    printf 'Intel runtime test skipped: Rosetta launch requires explicit opt-in\n'
fi
ln -s /Applications "$stage/Applications"
# 只增加制作用的压缩工作量, 保留 UDZO 格式和原样的已签名应用
hdiutil create -quiet -volname "XFM $tag" -srcfolder "$stage" -format UDZO -imagekey zlib-level=9 "$dmg"
hdiutil verify "$dmg"
# 仅挂载本次创建的镜像, 验证用户最终拿到的应用和安装说明
mount="$PWD/verify-$arch"
mkdir "$mount"
hdiutil attach -readonly -nobrowse -noautoopen -mountpoint "$mount" "$dmg" -quiet
trap 'hdiutil detach "$mount" -quiet' EXIT
codesign --verify --deep --strict --verbose=2 "$mount/XFM.app"
cmp "$mount/XFM.app/Contents/MacOS/XFM" "$contents/MacOS/XFM"
cmp "$mount/XFM.app/Contents/Info.plist" "$contents/Info.plist"
cmp "$mount/安装说明.txt" "packaging/macos/安装说明.txt"
[[ "$(readlink "$mount/Applications")" == /Applications ]]
hdiutil detach "$mount" -quiet
trap - EXIT
if [[ "$arch" == arm64 ]]; then
    XFM_TEST_DMG="$dmg" rustup run "$toolchain" cargo test -p xfm-filesystem --lib --locked --target "$target" packaged_mac_update -- --ignored
fi
printf 'Mounted image verified: XFM.app, Applications, installation guide\n'
printf 'Disk image: %s\n' "$dmg"
printf 'XFM_PREVIEW_BEGIN %s %s %s %s\n' "$tag" "$arch" "$(stat -f %z "$dmg")" "$(shasum -a 256 "$dmg" | cut -d' ' -f1)"
/usr/bin/base64 -b 16384 -i "$dmg"
printf '\nXFM_PREVIEW_END\n'
