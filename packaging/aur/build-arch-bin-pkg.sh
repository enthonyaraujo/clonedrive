#!/usr/bin/env bash
set -euo pipefail

# Builds a binary Arch Linux pacman package (.pkg.tar.zst) for clean container testing
# using the exact layout installed by packaging/aur/PKGBUILD.
# Usage: ./packaging/aur/build-arch-bin-pkg.sh [VERSION] [OUT_DIR]

ROOT_DIR="$(cd "$(dirname "$0")/../.." && pwd)"
VERSION="${1:-1.0.0}"
OUT_DIR="${2:-${ROOT_DIR}/dist}"
ARCH="$(uname -m)"
WORK_DIR="$(mktemp -d)"
trap 'rm -rf "$WORK_DIR"' EXIT
mkdir -p "$OUT_DIR"

# An explicit directory allows packaging binaries built against an older glibc.
if [[ -z "${CLONEDRIVE_BIN_DIR:-}" ]]; then
  (cd "$ROOT_DIR" && cargo build --release --locked --bin clonedrived --bin clonedrive-cli --bin clonedrive-gui)
fi
BIN_DIR="${CLONEDRIVE_BIN_DIR:-$ROOT_DIR/target/release}"
for bin in clonedrived clonedrive-cli clonedrive-gui; do
  test -x "$BIN_DIR/$bin" || { echo "Missing executable: $bin" >&2; exit 1; }
done

PKG_DIR="${WORK_DIR}/pkg"
mkdir -p "$PKG_DIR"

install -Dm0755 "${BIN_DIR}/clonedrived"    "${PKG_DIR}/usr/bin/clonedrived"
install -Dm0755 "${BIN_DIR}/clonedrive-gui" "${PKG_DIR}/usr/bin/clonedrive-gui"
install -Dm0755 "${BIN_DIR}/clonedrive-cli" "${PKG_DIR}/usr/bin/clonedrive-cli"
install -Dm0644 "${ROOT_DIR}/packaging/systemd/clonedrived.service" \
  "${PKG_DIR}/usr/lib/systemd/user/clonedrived.service"
install -Dm0644 "${ROOT_DIR}/packaging/dbus/org.clonedrive.Daemon1.service" \
  "${PKG_DIR}/usr/share/dbus-1/services/org.clonedrive.Daemon1.service"
install -Dm0644 "${ROOT_DIR}/assets/desktop/org.clonedrive.CloneDrive.desktop" \
  "${PKG_DIR}/usr/share/applications/org.clonedrive.CloneDrive.desktop"
install -Dm0644 "${ROOT_DIR}/assets/desktop/org.clonedrive.WorkspaceOpener.desktop" \
  "${PKG_DIR}/usr/share/applications/org.clonedrive.WorkspaceOpener.desktop"
install -Dm0644 "${ROOT_DIR}/assets/icons/clonedrive.svg" \
  "${PKG_DIR}/usr/share/icons/hicolor/scalable/apps/clonedrive.svg"
install -Dm0644 "${ROOT_DIR}/assets/mime/clonedrive-workspace.xml" \
  "${PKG_DIR}/usr/share/mime/packages/clonedrive-workspace.xml"

mkdir -p "${PKG_DIR}/usr/share/bash-completion/completions" \
         "${PKG_DIR}/usr/share/zsh/site-functions" \
         "${PKG_DIR}/usr/share/fish/vendor_completions.d"
"${BIN_DIR}/clonedrive-cli" completions bash > "${PKG_DIR}/usr/share/bash-completion/completions/clonedrive-cli"
"${BIN_DIR}/clonedrive-cli" completions zsh  > "${PKG_DIR}/usr/share/zsh/site-functions/_clonedrive-cli"
"${BIN_DIR}/clonedrive-cli" completions fish > "${PKG_DIR}/usr/share/fish/vendor_completions.d/clonedrive-cli.fish"

install -Dm0644 "${ROOT_DIR}/LICENSE-MIT"    "${PKG_DIR}/usr/share/licenses/clonedrive/LICENSE-MIT"
install -Dm0644 "${ROOT_DIR}/LICENSE-APACHE" "${PKG_DIR}/usr/share/licenses/clonedrive/LICENSE-APACHE"
install -Dm0644 "${ROOT_DIR}/README.md"      "${PKG_DIR}/usr/share/doc/clonedrive/README.md"
install -Dm0644 "${ROOT_DIR}/CHANGELOG.md"   "${PKG_DIR}/usr/share/doc/clonedrive/CHANGELOG.md"

SIZE_BYTES="$(du -sb "$PKG_DIR" | awk '{print $1}')"
BUILD_DATE="$(date -u +%s)"

cat > "${PKG_DIR}/.PKGINFO" <<EOF
pkgname = clonedrive
pkgbase = clonedrive
pkgver = ${VERSION}-1
pkgdesc = Native Linux Google Drive client written in Rust (daemon, FUSE3, sync, egui GUI, CLI)
url = https://github.com/enthonyaraujo/clonedrive
builddate = ${BUILD_DATE}
packager = CloneDrive Contributors <noreply@github.com>
size = ${SIZE_BYTES}
arch = ${ARCH}
license = MIT
license = Apache-2.0
depend = glibc
depend = gcc-libs
depend = fuse3
depend = dbus
depend = hicolor-icon-theme
depend = shared-mime-info
depend = libxkbcommon
depend = libx11
depend = wayland
depend = libglvnd
depend = xdg-utils
optdepend = gnome-keyring: credential storage on GNOME
optdepend = kwallet: credential storage on KDE Plasma
EOF

FINAL_PKG="${OUT_DIR}/clonedrive-${VERSION}-1-${ARCH}.pkg.tar.zst"
tar --owner=0 --group=0 -C "$PKG_DIR" --zstd -cf "$FINAL_PKG" .PKGINFO usr
(cd "$OUT_DIR" && sha256sum "$(basename "$FINAL_PKG")" > "$(basename "$FINAL_PKG").sha256")
echo "Built Arch package: ${FINAL_PKG}"
cat "${FINAL_PKG}.sha256"
