#!/usr/bin/env bash
set -euo pipefail

# Reproducible Debian/Ubuntu .deb builder for CloneDrive (works with dpkg-deb or pure ar/tar).
# Usage: ./packaging/deb/build-deb.sh [VERSION] [OUT_DIR]

ROOT_DIR="$(cd "$(dirname "$0")/../.." && pwd)"
VERSION="${1:-1.0.0}"
OUT_DIR="${2:-${ROOT_DIR}/dist}"
ARCH="$(uname -m)"
case "$ARCH" in
  x86_64)  DEB_ARCH="amd64" ;;
  aarch64) DEB_ARCH="arm64" ;;
  *) echo "Unsupported architecture: $ARCH" >&2; exit 1 ;;
esac

WORK_DIR="$(mktemp -d)"
trap 'rm -rf "$WORK_DIR"' EXIT
mkdir -p "$OUT_DIR"

if [ ! -x "${ROOT_DIR}/target/release/clonedrived" ] \
  || [ ! -x "${ROOT_DIR}/target/release/clonedrive-gui" ] \
  || [ ! -x "${ROOT_DIR}/target/release/clonedrive-cli" ]; then
  echo "Building release binaries..."
  (cd "$ROOT_DIR" && cargo build --release --locked --bins)
fi

PKG_ROOT="${WORK_DIR}/pkg"
CTRL_DIR="${WORK_DIR}/ctrl"
mkdir -p "$PKG_ROOT" "$CTRL_DIR"

install -Dm0755 "${ROOT_DIR}/target/release/clonedrived"    "${PKG_ROOT}/usr/bin/clonedrived"
install -Dm0755 "${ROOT_DIR}/target/release/clonedrive-gui" "${PKG_ROOT}/usr/bin/clonedrive-gui"
install -Dm0755 "${ROOT_DIR}/target/release/clonedrive-cli" "${PKG_ROOT}/usr/bin/clonedrive-cli"

install -Dm0644 "${ROOT_DIR}/packaging/systemd/clonedrived.service" \
  "${PKG_ROOT}/usr/lib/systemd/user/clonedrived.service"
install -Dm0644 "${ROOT_DIR}/packaging/dbus/org.clonedrive.Daemon1.service" \
  "${PKG_ROOT}/usr/share/dbus-1/services/org.clonedrive.Daemon1.service"

install -Dm0644 "${ROOT_DIR}/assets/desktop/org.clonedrive.CloneDrive.desktop" \
  "${PKG_ROOT}/usr/share/applications/org.clonedrive.CloneDrive.desktop"
install -Dm0644 "${ROOT_DIR}/assets/desktop/org.clonedrive.WorkspaceOpener.desktop" \
  "${PKG_ROOT}/usr/share/applications/org.clonedrive.WorkspaceOpener.desktop"
install -Dm0644 "${ROOT_DIR}/assets/icons/clonedrive.svg" \
  "${PKG_ROOT}/usr/share/icons/hicolor/scalable/apps/clonedrive.svg"
install -Dm0644 "${ROOT_DIR}/assets/mime/clonedrive-workspace.xml" \
  "${PKG_ROOT}/usr/share/mime/packages/clonedrive-workspace.xml"

mkdir -p "${PKG_ROOT}/usr/share/bash-completion/completions" \
         "${PKG_ROOT}/usr/share/zsh/vendor-completions" \
         "${PKG_ROOT}/usr/share/fish/vendor_completions.d"
"${ROOT_DIR}/target/release/clonedrive-cli" completions bash > "${PKG_ROOT}/usr/share/bash-completion/completions/clonedrive-cli"
"${ROOT_DIR}/target/release/clonedrive-cli" completions zsh  > "${PKG_ROOT}/usr/share/zsh/vendor-completions/_clonedrive-cli"
"${ROOT_DIR}/target/release/clonedrive-cli" completions fish > "${PKG_ROOT}/usr/share/fish/vendor_completions.d/clonedrive-cli.fish"

install -Dm0644 "${ROOT_DIR}/LICENSE-MIT"    "${PKG_ROOT}/usr/share/doc/clonedrive/LICENSE-MIT"
install -Dm0644 "${ROOT_DIR}/LICENSE-APACHE" "${PKG_ROOT}/usr/share/doc/clonedrive/LICENSE-APACHE"
install -Dm0644 "${ROOT_DIR}/README.md"      "${PKG_ROOT}/usr/share/doc/clonedrive/README.md"
install -Dm0644 "${ROOT_DIR}/CHANGELOG.md"   "${PKG_ROOT}/usr/share/doc/clonedrive/CHANGELOG.md"

INSTALLED_SIZE_KB="$(du -sk "$PKG_ROOT" | awk '{print $1}')"

cat > "${CTRL_DIR}/control" <<EOF
Package: clonedrive
Version: ${VERSION}-1
Section: net
Priority: optional
Architecture: ${DEB_ARCH}
Installed-Size: ${INSTALLED_SIZE_KB}
Depends: libc6 (>= 2.34), libgcc-s1, fuse3, shared-mime-info
Recommends: gnome-keyring | kwalletmanager, hicolor-icon-theme
Maintainer: CloneDrive Contributors <noreply@github.com>
Homepage: https://github.com/enthonyaraujo/clonedrive
Description: Native Linux Google Drive client written in Rust
 CloneDrive is a native Linux Google Drive client featuring a headless
 systemd --user daemon (clonedrived), an unprivileged FUSE3 virtual drive,
 a 3-way bidirectional sync engine, a reactive zero-idle egui/eframe GUI
 (clonedrive-gui), and a full CLI (clonedrive-cli).
EOF

cat > "${CTRL_DIR}/postinst" <<'EOF'
#!/bin/sh
set -e
if command -v update-mime-database >/dev/null 2>&1; then
  update-mime-database /usr/share/mime >/dev/null 2>&1 || true
fi
if command -v update-desktop-database >/dev/null 2>&1; then
  update-desktop-database /usr/share/applications >/dev/null 2>&1 || true
fi
EOF
chmod 0755 "${CTRL_DIR}/postinst"

cat > "${CTRL_DIR}/postrm" <<'EOF'
#!/bin/sh
set -e
# Never remove user synced folders, ~/.config/clonedrive, ~/.local/state/clonedrive, or ~/.cache/clonedrive.
if command -v update-mime-database >/dev/null 2>&1; then
  update-mime-database /usr/share/mime >/dev/null 2>&1 || true
fi
if command -v update-desktop-database >/dev/null 2>&1; then
  update-desktop-database /usr/share/applications >/dev/null 2>&1 || true
fi
EOF
chmod 0755 "${CTRL_DIR}/postrm"

FINAL_DEB="${OUT_DIR}/clonedrive_${VERSION}-1_${DEB_ARCH}.deb"

if command -v dpkg-deb >/dev/null 2>&1; then
  mkdir -p "${PKG_ROOT}/DEBIAN"
  cp -a "${CTRL_DIR}/"* "${PKG_ROOT}/DEBIAN/"
  dpkg-deb --root-owner-group --build "$PKG_ROOT" "$FINAL_DEB"
else
  printf '2.0\n' > "${WORK_DIR}/debian-binary"
  tar --owner=0 --group=0 -C "$CTRL_DIR" -czf "${WORK_DIR}/control.tar.gz" .
  tar --owner=0 --group=0 -C "$PKG_ROOT" -czf "${WORK_DIR}/data.tar.gz" .
  rm -f "$FINAL_DEB"
  ar rcs "$FINAL_DEB" "${WORK_DIR}/debian-binary" "${WORK_DIR}/control.tar.gz" "${WORK_DIR}/data.tar.gz"
fi

(cd "$OUT_DIR" && sha256sum "$(basename "$FINAL_DEB")" > "$(basename "$FINAL_DEB").sha256")
echo "Built DEB: ${FINAL_DEB}"
cat "${FINAL_DEB}.sha256"
