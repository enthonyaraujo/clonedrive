#!/usr/bin/env bash
# Run on an isolated signing runner. Only the signing subkey is available here.
set -euo pipefail
set +x
umask 077
root=$(cd "$(dirname "$0")/.." && pwd)
cd "${1:?release directory required}"
: "${VERSION:?}" "${SIGNING_SUBKEY:?}" "${SIGNING_PASSPHRASE:?}"
[[ $VERSION =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]
primary=3A52D2A88D64C21D418D478244DB74F53461310F
signer=3EE13E7DB03221BD4233C5F8064C46495726EEC1
export GNUPGHOME
GNUPGHOME=$(mktemp -d)
cleanup() {
  gpgconf --kill gpg-agent || true
  rm -rf -- "$GNUPGHOME"
}
trap cleanup EXIT
printf '%s\n' "$SIGNING_PASSPHRASE" > "$GNUPGHOME/pass"
unset SIGNING_PASSPHRASE
key=$SIGNING_SUBKEY
unset SIGNING_SUBKEY
printf '%s\n' "$key" | gpg --quiet --batch --import
unset key
# Reject a complete private key, a different signer, or any additional secret keys.
gpg --batch --with-colons --list-secret-keys | awk -F: -v p="$primary" -v s="$signer" '
  $1=="sec" { if ($15!="#") exit 1; primary++ }
  $1=="ssb" { if ($15!="+") exit 1; subs++ }
  $1=="fpr" { if ($10!=(++n==1 ? p : s)) exit 1 }
  END { if (primary!=1 || subs!=1 || n!=2) exit 1 }'
cp "$root/packaging/clonedrive-release.asc" .
shopt -s nullglob
rpms=(clonedrive-"$VERSION"-*.x86_64.rpm)
debs=(clonedrive_"$VERSION"-*_amd64.deb)
arch=(clonedrive-"$VERSION"-*-x86_64.pkg.tar.zst)
sbom="clonedrive-$VERSION.cdx.json"
[[ ${#rpms[@]} == 1 && ${#debs[@]} == 1 && ${#arch[@]} == 1 && -s $sbom ]]
packages=("${rpms[0]}" "${debs[0]}" "${arch[0]}")
for f in "${packages[@]}" "$sbom"; do
  [[ -f $f && ! -L $f && $f =~ ^[A-Za-z0-9._+-]+$ ]]
done
rpmsign --addsign --define "__gpg /usr/bin/gpg" --define "_gpg_name $signer!" \
  --define "_gpg_sign_cmd_extra_args --batch --pinentry-mode loopback --passphrase-file $GNUPGHOME/pass --digest-algo SHA256" "${rpms[0]}"
sign() {
  gpg --batch --yes --pinentry-mode loopback --passphrase-file "$GNUPGHOME/pass" \
    --local-user "$signer!" --digest-algo SHA256 --detach-sign --output "$1.sig" "$1"
}
for f in "${packages[@]}"; do
  sign "$f"
  sha256sum "$f" > "$f.sha256"
done
sha256sum "${packages[@]}" "$sbom" clonedrive-release.asc > SHA256SUMS
sign SHA256SUMS
