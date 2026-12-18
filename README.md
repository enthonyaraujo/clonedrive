# CloneDrive

[Português (Brasil)](README.pt-BR.md) · [Download](https://github.com/enthonyaraujo/clonedrive/releases/latest) · [Documentation](docs/README.md)

CloneDrive is a native Google Drive client for Linux. Keep selected folders in sync, work offline or browse your entire Drive from your file manager. Sync and transfers continue when you close the window.

![CloneDrive showing files and folders in My Drive with sample data](docs/images/clonedrive-en.png)

## Choose how to access your files

- **Folder sync** keeps local copies up to date in both directions. Mirror My Drive or choose specific folders.
- **Virtual drive** opens files on demand through FUSE3. Mark files or folders for offline use before you disconnect.
- **Multiple accounts** keep personal and work files separate, each with its own folders and cache.

CloneDrive connects directly to Google and stores credentials in your Linux keyring. If a file changes on both sides, you can review both versions before deciding which to keep.

## Install on Linux

[Download the signed package](https://github.com/enthonyaraujo/clonedrive/releases/latest) for your x86-64 system and [verify its signature](docs/security/VERIFY_RELEASE.md).

| Distribution | Package | Install with |
|---|---|---|
| Fedora 45 | `.rpm` | DNF |
| Debian 12 / Ubuntu 24.04 | `.deb` | APT |
| Arch Linux | `.pkg.tar.zst` | pacman |

See the [installation guide](docs/INSTALLATION.md) for commands, upgrades and source builds.

## First connection

1. [Create a Google OAuth desktop client](docs/security/OAUTH_BYOC_GUIDE.md). You'll need its client ID and client secret.
2. Open CloneDrive, paste both values and sign in to Google in your browser.
3. Choose a local folder and start syncing. **Files already in that folder may be uploaded to Drive**, so review its contents first.

[User guide](docs/USER_GUIDE.md) · [CLI reference](docs/CLI_REFERENCE.md) · [Privacy](PRIVACY.md) · [Contributing](CONTRIBUTING.md)

Independent project, unaffiliated with Google. Licensed under [MIT](LICENSE-MIT) or [Apache 2.0](LICENSE-APACHE).
