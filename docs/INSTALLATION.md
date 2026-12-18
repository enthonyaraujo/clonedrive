# Installation, Upgrade & Uninstallation Guide

[Português (Brasil)](pt-BR/INSTALLATION.md)

**Project:** CloneDrive (Native Linux Google Drive Client in Rust)  
**Supported Platforms:** Fedora Linux (RPM), Ubuntu & Debian (DEB), Arch Linux (pacman), and source builds<br>
**Runtime Privileges:** **Zero root privileges required at runtime** (runs strictly as your unprivileged Linux user session).

---

## 1. Prerequisites (All Distributions)

Download your x86-64 package and its matching `.sha256` file from [CloneDrive 1.0.0](https://github.com/enthonyaraujo/clonedrive/releases/tag/v1.0.0). Run the commands in that directory. Stop if verification fails. [Verify the GPG signature and GitHub attestation](security/VERIFY_RELEASE.md) before installation. Download the matching `.sig` and `clonedrive-release.asc` as well.

On Debian, Ubuntu and Arch, after an upgrade run `systemctl --user daemon-reload` and `systemctl --user try-restart clonedrived.service` in your desktop session. Reopen the GUI to load an update.

- **Linux Kernel FUSE3:** `/dev/fuse` and `fusermount3` (`fuse3` package — installed automatically by native packages).
- **Session Secret Service:** `gnome-keyring` (GNOME) or `kwallet` (KDE Plasma) providing `org.freedesktop.secrets` for encrypted OAuth token storage (`oo7`). CloneDrive fails closed if Secret Service is unavailable and never stores plaintext tokens on disk.
- **Session D-Bus & Desktop:** Wayland or X11/XWayland desktop session.

---

## 2. Fedora Linux (RPM — Primary Target)

### Install / Upgrade from Release RPM

```bash
# Verify package integrity before installing
sha256sum -c clonedrive-1.0.0-4.fc45.x86_64.rpm.sha256

# Clean install or in-place upgrade
sudo dnf install ./clonedrive-1.0.0-4.fc45.x86_64.rpm
```

Fedora upgrades mark the active user service for restart at the end of the RPM transaction. A stopped service stays stopped. No root-level daemon or manual restart is needed. Reopen an already running desktop window to load the new GUI.

Starting with build 4, shutdown preserves the queue, resumable upload sessions and verified download progress. Paused or cancelled jobs stay that way. If Drive expires an upload session or a download has no verifiable checksum, that transfer can restart from byte zero. Changed local files are protected. Earlier builds may have recorded interrupted transfers as cancelled. They are not automatically reactivated. The account database upgrades to schema 6, which older daemons cannot open.

### Build RPM Locally from Source

```bash
./packaging/rpm/build-rpm.sh 1.0.0 dist
sudo dnf install ./dist/clonedrive-1.0.0-4.*.rpm
```

### Uninstall (Fedora)

```bash
systemctl --user disable --now clonedrived.service || true
sudo dnf remove clonedrive
```

---

## 3. Ubuntu & Debian (DEB)

### Install / Upgrade from Release DEB

```bash
# Verify package integrity before installing
sha256sum -c clonedrive_1.0.0-1_amd64.deb.sha256

# Clean install or upgrade (automatically pulls fuse3 & shared-mime-info)
sudo apt install ./clonedrive_1.0.0-1_amd64.deb
```

### Build DEB Locally from Source

```bash
./packaging/deb/build-deb.sh 1.0.0 dist
sudo apt install ./dist/clonedrive_1.0.0-1_amd64.deb
```

### Uninstall (Ubuntu / Debian)

```bash
systemctl --user disable --now clonedrived.service || true
sudo apt remove clonedrive
# Or remove package metadata completely:
sudo apt purge clonedrive
```

---

## 4. Arch Linux

### Install or upgrade the release package

```bash
sha256sum -c clonedrive-1.0.0-1-x86_64.pkg.tar.zst.sha256
sudo pacman -U ./clonedrive-1.0.0-1-x86_64.pkg.tar.zst
```

Build locally from the repository with `./packaging/aur/build-arch-bin-pkg.sh 1.0.0 dist`. The release package installs directly with pacman.

### Uninstall (Arch Linux)

```bash
systemctl --user disable --now clonedrived.service || true
sudo pacman -Rns clonedrive
```

---

## 5. Building from Source (Any Linux Distro)

```bash
cargo build --release --locked --bins
```

Produced binaries under `target/release/`:
- `clonedrived` — headless background daemon
- `clonedrive-gui` — native `egui`/`eframe` desktop GUI
- `clonedrive-cli` — CLI client and offline `doctor`

---

## 6. Post-Install Setup (Unprivileged User Session)

Enable and start the background user daemon without root:

```bash
systemctl --user daemon-reload
systemctl --user enable --now clonedrived.service
clonedrive-cli ping
clonedrive-cli doctor
```

Launch the desktop UI from your application menu (**CloneDrive**) or run:

```bash
clonedrive-gui
```

Configure your Google account in **Accounts -> Add Account** using **Personal / Testing Mode** or **BYOC** ([OAuth setup](security/OAUTH_BYOC_GUIDE.md)).

---

## 7. Data Preservation on Uninstall & Optional Cleanup

> **Safety Guarantee:** Uninstalling the `clonedrive` package (`dnf remove`, `apt remove`/`purge`, `pacman -Rns`) removes **ONLY** package-owned binaries, systemd/D-Bus units, desktop/MIME files, and shell completions. It **NEVER deletes** your synchronized personal files, FUSE mount directories, or `~/.config/clonedrive` / `~/.local/state/clonedrive` / `~/.cache/clonedrive`.

If you want to permanently remove CloneDrive's local configuration, SQLite metadata, and cache after uninstalling (this does **not** touch your files in Google Drive or local mirrored folders):

```bash
rm -rf ~/.config/clonedrive ~/.local/state/clonedrive ~/.cache/clonedrive
```

To also remove stored OAuth tokens from your Linux keyring, sign out first via `clonedrive-cli auth logout <ACCOUNT_ID>` before uninstalling, or delete entries labeled `app=clonedrive` in GNOME Passwords & Keys (`seahorse`) / KWalletManager.

---

## 8. Notes on AppImage & Flatpak

- **AppImage (`LNX-10`):** Not recommended as primary distribution due to `systemd --user` path relocation and nested FUSE lifecycle hazards.
- **Flatpak (`LNX-11`):** Explicitly out of scope for v1.0.0 due to `bubblewrap` blocking `/dev/fuse` and setuid `fusermount3`. See [`docs/architecture/ADR_PACKAGING_FLATPAK.md`](architecture/ADR_PACKAGING_FLATPAK.md) for the full technical record.
