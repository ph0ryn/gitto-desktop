#!/usr/bin/env bash
set -euo pipefail

version="$1"
bin_dir="target/aarch64-apple-darwin/release"
stage_dir="dist/stage-macos-aarch64"
app_dir="${stage_dir}/gitto.app"

rm -rf "${stage_dir}"
mkdir -p dist "${app_dir}/Contents/MacOS" "${app_dir}/Contents/Resources"

cp "${bin_dir}/gitto-desktop" "${app_dir}/Contents/MacOS/gitto-desktop"
cp "${bin_dir}/gitto" "${app_dir}/Contents/MacOS/gitto"
chmod 755 "${app_dir}/Contents/MacOS/gitto-desktop" "${app_dir}/Contents/MacOS/gitto"

sed "s/@VERSION@/${version}/g" packaging/macos/Info.plist.in > "${app_dir}/Contents/Info.plist"
plutil -lint "${app_dir}/Contents/Info.plist"

codesign --force --deep --sign - "${app_dir}"
codesign --verify --deep --strict "${app_dir}"

ln -s /Applications "${stage_dir}/Applications"
rm -f "dist/gitto-${version}-macos-aarch64.dmg"
hdiutil create \
  -volname "gitto ${version}" \
  -srcfolder "${stage_dir}" \
  -ov \
  -format UDZO \
  "dist/gitto-${version}-macos-aarch64.dmg"

rm -rf "${stage_dir}"
