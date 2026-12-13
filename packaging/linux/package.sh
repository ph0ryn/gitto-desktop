#!/usr/bin/env bash
set -euo pipefail

version="$1"
target="$2"

case "${target}" in
  x86_64-unknown-linux-gnu)
    name="linux-x86_64"
    deb_arch="amd64"
    ;;
  aarch64-unknown-linux-gnu)
    name="linux-aarch64"
    deb_arch="arm64"
    ;;
  *) exit 1 ;;
esac

bin_dir="target/${target}/release"
stage_dir="dist/stage-${name}"
deb_path="dist/gitto-${version}-${name}.deb"

rm -rf "${stage_dir}"
mkdir -p \
  dist \
  "${stage_dir}/DEBIAN" \
  "${stage_dir}/usr/bin" \
  "${stage_dir}/usr/share/applications" \
  "${stage_dir}/usr/share/doc/gitto"

install -m 755 "${bin_dir}/gitto-desktop" "${stage_dir}/usr/bin/gitto-desktop"
install -m 755 "${bin_dir}/gitto" "${stage_dir}/usr/bin/gitto"
install -m 644 packaging/linux/dev.gitto.gitto.desktop \
  "${stage_dir}/usr/share/applications/dev.gitto.gitto.desktop"
install -m 644 README.md "${stage_dir}/usr/share/doc/gitto/README.md"

cat > "${stage_dir}/DEBIAN/control" <<EOF
Package: gitto
Version: ${version}
Section: devel
Priority: optional
Architecture: ${deb_arch}
Maintainer: ph0ryn <ph0ryn@users.noreply.github.com>
Depends: git, libfontconfig1, libxkbcommon0, libvulkan1
Recommends: libwayland-client0
Description: A read-only local git repository viewer
EOF
chmod 644 "${stage_dir}/DEBIAN/control"

rm -f "${deb_path}"
dpkg-deb --build --root-owner-group "${stage_dir}" "${deb_path}"
rm -rf "${stage_dir}"
