#!/usr/bin/env bash
set -euo pipefail

# Reproducible Fedora RPM builder for CloneDrive (unprivileged, uses rpmbuild).
# Usage: ./packaging/rpm/build-rpm.sh [VERSION] [OUT_DIR]

ROOT_DIR="$(cd "$(dirname "$0")/../.." && pwd)"
VERSION="${1:-1.0.0}"
OUT_DIR="${2:-${ROOT_DIR}/dist}"
WORK_DIR="$(mktemp -d)"
trap 'rm -rf "$WORK_DIR"' EXIT

mkdir -p "$OUT_DIR" "$WORK_DIR"/{BUILD,RPMS,SOURCES,SPECS,SRPMS}

if [ ! -x "${ROOT_DIR}/target/release/clonedrived" ] \
  || [ ! -x "${ROOT_DIR}/target/release/clonedrive-gui" ] \
  || [ ! -x "${ROOT_DIR}/target/release/clonedrive-cli" ]; then
  echo "Building release binaries..."
  (cd "$ROOT_DIR" && cargo build --release --locked --bins)
fi

STAGE_DIR="${WORK_DIR}/clonedrive-${VERSION}"
mkdir -p "${STAGE_DIR}/target/release" \
         "${STAGE_DIR}/packaging/systemd" \
         "${STAGE_DIR}/packaging/dbus" \
         "${STAGE_DIR}/assets/desktop" \
         "${STAGE_DIR}/assets/icons" \
         "${STAGE_DIR}/assets/mime"

cp -a "${ROOT_DIR}/target/release/clonedrived"    "${STAGE_DIR}/target/release/"
cp -a "${ROOT_DIR}/target/release/clonedrive-gui" "${STAGE_DIR}/target/release/"
cp -a "${ROOT_DIR}/target/release/clonedrive-cli" "${STAGE_DIR}/target/release/"
cp -a "${ROOT_DIR}/packaging/systemd/clonedrived.service" "${STAGE_DIR}/packaging/systemd/"
cp -a "${ROOT_DIR}/packaging/dbus/org.clonedrive.Daemon1.service" "${STAGE_DIR}/packaging/dbus/"
cp -a "${ROOT_DIR}/assets/desktop/org.clonedrive.CloneDrive.desktop" "${STAGE_DIR}/assets/desktop/"
cp -a "${ROOT_DIR}/assets/desktop/org.clonedrive.WorkspaceOpener.desktop" "${STAGE_DIR}/assets/desktop/"
cp -a "${ROOT_DIR}/assets/icons/clonedrive.svg" "${STAGE_DIR}/assets/icons/"
cp -a "${ROOT_DIR}/assets/mime/clonedrive-workspace.xml" "${STAGE_DIR}/assets/mime/"
cp -a "${ROOT_DIR}/LICENSE-MIT" "${ROOT_DIR}/LICENSE-APACHE" "${ROOT_DIR}/README.md" "${ROOT_DIR}/CHANGELOG.md" "${STAGE_DIR}/"

tar -C "$WORK_DIR" -czf "${WORK_DIR}/SOURCES/clonedrive-${VERSION}.tar.gz" "clonedrive-${VERSION}"
cp "${ROOT_DIR}/packaging/rpm/clonedrive.spec" "${WORK_DIR}/SPECS/"

rpmbuild -bb \
  --define "_topdir ${WORK_DIR}" \
  --define "_pkgver ${VERSION}" \
  "${WORK_DIR}/SPECS/clonedrive.spec"

RPM_FILE="$(find "${WORK_DIR}/RPMS" -name '*.rpm' | head -n 1)"
cp -a "$RPM_FILE" "${OUT_DIR}/"
FINAL_RPM="${OUT_DIR}/$(basename "$RPM_FILE")"
(cd "$OUT_DIR" && sha256sum "$(basename "$FINAL_RPM")" > "$(basename "$FINAL_RPM").sha256")
echo "Built RPM: ${FINAL_RPM}"
cat "${FINAL_RPM}.sha256"
