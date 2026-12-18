# Verify a CloneDrive download

[Português (Brasil)](../pt-BR/security/VERIFY_RELEASE.md) · [Installation](../INSTALLATION.md)

Download the package, its matching `.sig` and [the public certificate](../../packaging/clonedrive-release.asc) from the [release](https://github.com/enthonyaraujo/clonedrive/releases/latest). Keep the package and signature together. Stop if any check fails.

## Check the signing identity

The project certificate fingerprint is **`3A52 D2A8 8D64 C21D 418D 4782 44DB 74F5 3461 310F`**. The release signing subkey is `3EE1 3E7D B032 21BD 4233 C5F8 064C 4649 5726 EEC1`. Compare the full primary fingerprint with a trusted copy before accepting this certificate. A key downloaded alongside the package cannot independently establish the publisher's identity.

Choose the filename for your distribution in the [installation guide](../INSTALLATION.md). Run this example in Bash from the downloads directory.

```bash
(
  set -eu
  package=clonedrive_1.0.0-1_amd64.deb
  export GNUPGHOME
  GNUPGHOME=$(mktemp -d)
  trap 'gpgconf --kill gpg-agent; rm -rf -- "$GNUPGHOME"' EXIT
  gpg --batch --import clonedrive-release.asc
  test "$(gpg --with-colons --list-keys | awk -F: '$1=="fpr"{print $10}')" = \
    $'3A52D2A88D64C21D418D478244DB74F53461310F\n3EE13E7DB03221BD4233C5F8064C46495726EEC1'
  gpg --verify "$package.sig" "$package"
)
```

The temporary keyring has no personal trust assignments. An unknown trust level is expected. A bad signature, a missing key or a fingerprint mismatch must stop installation. To check the signed manifest in the same keyring, run `gpg --verify SHA256SUMS.sig SHA256SUMS` before leaving the subshell, then run `sha256sum --check --ignore-missing SHA256SUMS` with your package present.

## Distribution-specific checks

- **Fedora** ships an embedded RPM signature as well as a detached signature. After checking the fingerprint, use `sudo rpmkeys --import clonedrive-release.asc` to trust this key for RPM packages system-wide. Run `rpmkeys --checksig --verbose ./clonedrive-1.0.0-4.fc45.x86_64.rpm` and look for a successful signature check.
- **Debian and Ubuntu** use the detached signature above before `apt install ./…deb`. APT does not verify this detached file when installing a local DEB.
- **Arch Linux** uses the adjacent `.pkg.tar.zst.sig` file. After checking the fingerprint, use `sudo pacman-key --add clonedrive-release.asc` and `sudo pacman-key --lsign-key 3A52D2A88D64C21D418D478244DB74F53461310F` if you want pacman to trust this key system-wide. Leave signature checks enabled.

## Verify the GitHub build

With a recent GitHub CLI and the package filename in `package`, run the following. This checks the repository, workflow and branch. You can add `--bundle provenance.sigstore.json` to use the downloadable evidence.

```bash
package=clonedrive_1.0.0-1_amd64.deb
gh attestation verify "$package" --repo enthonyaraujo/clonedrive \
  --signer-workflow enthonyaraujo/clonedrive/.github/workflows/release.yml \
  --source-ref refs/heads/main
```

The signed 1.0.0 rebuild uses the original tag at `f70a95d3e197`. The attestation identifies the later workflow revision on `main` that rebuilt it. Previously downloaded unsigned packages have different digests. Download the matching signed set together.

## Publishing and key maintenance

From **Actions → Signed Linux release → Run workflow**, choose `main` and enter the version from `Cargo.toml` without the leading `v`. The default publishes a new release after quality checks, signing and verification. Clear **Publish** to generate the verified bundle without changing any releases. Both modes create public GitHub attestations. Existing tags are protected against replacement by the normal publishing flow.

Only the signing job receives the protected subkey and its distinct passphrase from the `release-signing` environment. Keep the certification key, its passphrase and the revocation certificate backed up separately and securely. Review changes to `main` and the release scripts carefully. Renew or rotate the signing subkey before its December 2029 expiry. Update the pinned fingerprints, public certificate, both environment secrets and both guides together. In case of compromise, disable signing, revoke the affected key and publish the revocation before issuing replacement packages.
