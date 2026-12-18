#!/usr/bin/env bash
# Verify with a clean keyring containing only the pinned project certificate.
set -euo pipefail
export LC_ALL=C
root=$(cd "$(dirname "$0")/.." && pwd)
cd "${1:?release directory required}"
: "${VERSION:?}"
[[ $VERSION =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]
export GNUPGHOME
GNUPGHOME=$(mktemp -d)
trap 'gpgconf --kill gpg-agent || true; rm -rf -- "$GNUPGHOME"' EXIT
cmp "$root/packaging/clonedrive-release.asc" clonedrive-release.asc
gpg --batch --quiet --import clonedrive-release.asc
test "$(gpg --batch --list-keys --with-colons | awk -F: '$1=="fpr"{print $10}')" = \
  $'3A52D2A88D64C21D418D478244DB74F53461310F\n3EE13E7DB03221BD4233C5F8064C46495726EEC1'
verify() {
  gpg --batch --status-fd 1 --verify "$1.sig" "$1" |
    grep -F '[GNUPG:] VALIDSIG 3EE13E7DB03221BD4233C5F8064C46495726EEC1 '
}
verify SHA256SUMS
shopt -s nullglob
rpms=(clonedrive-"$VERSION"-*.x86_64.rpm)
debs=(clonedrive_"$VERSION"-*_amd64.deb)
arch=(clonedrive-"$VERSION"-*-x86_64.pkg.tar.zst)
[[ ${#rpms[@]} == 1 && ${#debs[@]} == 1 && ${#arch[@]} == 1 ]]
packages=("${rpms[0]}" "${debs[0]}" "${arch[0]}")
# Never attest or publish additional files accidentally passed through a build artifact.
expected=(SHA256SUMS SHA256SUMS.sig clonedrive-release.asc "clonedrive-$VERSION.cdx.json")
for f in "${packages[@]}"; do
  expected+=("$f" "$f.sha256" "$f.sig")
done
printf '%s\n' "${expected[@]}" | sort | cmp - <(find . -mindepth 1 -maxdepth 1 -printf '%f\n' | sort)
sha256sum "${packages[@]}" "clonedrive-$VERSION.cdx.json" clonedrive-release.asc | cmp - SHA256SUMS
for f in "${packages[@]}"; do
  verify "$f"
  sha256sum "$f" | cmp - "$f.sha256"
done
rpmkeys --dbpath "$GNUPGHOME/rpmdb" --import clonedrive-release.asc
rpmkeys --dbpath "$GNUPGHOME/rpmdb" --checksig --verbose "${rpms[0]}" |
  tee "$GNUPGHOME/check"
grep -Ei 'signature.*: OK' "$GNUPGHOME/check"
