# ADR: Linux Packaging Strategy — Native Packages vs. AppImage (`LNX-10`) & Flatpak (`LNX-11`)

[Português (Brasil)](../pt-BR/architecture/ADR_PACKAGING_FLATPAK.md)

**Status:** Accepted (Stage 10 — `T10.1`)  
**Date:** 2026-12-15  
**Scope:** Distribution architecture for `clonedrived`, `clonedrive-gui`, `clonedrive-cli`, `systemd --user`, D-Bus activation, MIME handlers, and unprivileged FUSE3 virtual drive mounting.

---

## 1. Context

CloneDrive is a multi-component native Linux desktop system combining:
1. A long-running headless background daemon (`clonedrived`) managed by `systemd --user` and session D-Bus activation (`org.clonedrive.Daemon1`).
2. An unprivileged FUSE3 virtual filesystem (`fuser` -> `/dev/fuse` + `/usr/bin/fusermount3`) mounting user drives under `~/Google Drive/<account>` accessible to host file managers (Nautilus, Dolphin, Thunar) and host applications (LibreOffice, VS Code, mpv).
3. Direct session D-Bus communication with Freedesktop Secret Service (`org.freedesktop.secrets`), `org.freedesktop.Notifications`, `org.freedesktop.login1` (`PrepareForSleep`), `org.freedesktop.NetworkManager`, and optional `StatusNotifierWatcher`.
4. System-registered desktop MIME handlers (`assets/mime/clonedrive-workspace.xml`, `org.clonedrive.WorkspaceOpener.desktop`) for `.gdoc`/`.gsheet`/`.gslides` stubs.

---

## 2. Decision

1. **Primary Distribution (`LNX-09`, P1 — Supported for v1.0.0):** Native distro packages — **Fedora RPM** (`packaging/rpm/clonedrive.spec`, COPR-ready), **Debian/Ubuntu DEB** (`packaging/deb/`), and **Arch Linux AUR** (`packaging/aur/PKGBUILD`).
2. **AppImage (`LNX-10`, P2 — Evaluated, Not Recommended as Primary):** Documented honestly below; deferred as an optional experimental single-binary GUI/CLI bundle only if a user accepts no `systemd --user` autostart and no nested FUSE3 guarantees.
3. **Flatpak (`LNX-11`, P3 — Out of Scope for v1.0.0):** Explicitly rejected for v1.0.0 due to fundamental `bubblewrap` sandbox incompatibilities with FUSE3 mounting and host `systemd --user` daemon orchestration.

---

## 3. Technical Evaluation of AppImage (`LNX-10`)

AppImage bundles binaries and shared libraries into a squashfs image mounted at a transient path (`/tmp/.mount_CloneDXXXXXX`) via FUSE at runtime. Evaluating CloneDrive under AppImage exposes four concrete operational limitations:

| Area | Observed Technical Constraint | Impact on CloneDrive |
|---|---|---|
| **`systemd --user` & D-Bus Activation** | Unit files require a stable absolute `ExecStart=/usr/bin/clonedrived` path. Users routinely move or rename `.AppImage` files across `~/Downloads` or `~/Applications`, silently breaking login autostart and D-Bus activation unless an external daemon (`appimaged` / Gear Lever) rewrites unit paths. | Breaks `LNX-02` seamless headless background sync across reboots. |
| **Nested FUSE Lifecycle** | AppImage Type 2 itself relies on `libfuse2` (or `libfuse3` in static runtimes) to mount `/tmp/.mount_*`. Invoking host `/usr/bin/fusermount3` from inside a FUSE-mounted AppImage creates nested mount teardown hazards on logout/crash and fails on minimal Fedora/Ubuntu systems missing `libfuse2`. | Risks stale mounts (`VFS-09`) and mount failures on clean Fedora 45 / Ubuntu 24.04 installs. |
| **MIME & `.gdoc` Stub Integration** | Registering `shared-mime-info` XML (`clonedrive-workspace.xml`) and `WorkspaceOpener.desktop` requires extracting files out of the AppImage into `~/.local/share/mime/` and rewriting `Exec=` to the current `.AppImage` path. | Fragile `.gdoc` double-click handling (`VFS-07`). |
| **Multi-Binary Ergonomics** | CloneDrive ships 3 coordinated binaries (`clonedrived`, `clonedrive-gui`, `clonedrive-cli`) plus shell completions; AppImage is optimized for single-entrypoint GUI apps. | Awkward CLI invocation (`CloneDrive.AppImage --cli ...`). |

**Verdict (`LNX-10`):** AppImage is technically possible only with degraded UX (manual extraction of desktop/MIME/systemd units and no nested-FUSE guarantee). Native RPM, DEB, and AUR packages deliver cleaner security, native `glibc`/Mesa compatibility, and zero FUSE-in-FUSE overhead.

---

## 4. Formal Architectural Decision on Flatpak (`LNX-11`)

Flatpak executes applications inside an unprivileged Linux namespace sandbox (`bubblewrap`) with `PR_SET_NO_NEW_PRIVS` enabled unconditionally. This creates hard kernel-level barriers for CloneDrive's core architecture:

1. **Blocked `/dev/fuse` & Setuid `fusermount3`:** Inside `bubblewrap`, `/dev/fuse` is not exposed to applications and `PR_SET_NO_NEW_PRIVS` prevents executing the host's setuid `/usr/bin/fusermount3` helper. Consequently, a Flatpak app **cannot mount a user-visible FUSE3 virtual drive** (`VFS-01`..`VFS-09`) into `~/Google Drive` for host Nautilus, Dolphin, LibreOffice, or VS Code.
2. **No XDG Portal for FUSE Mounts:** Neither `xdg-desktop-portal` nor `xdg-document-portal` provides an API for third-party cloud clients to register a live FUSE3 filesystem visible to arbitrary host processes.
3. **Host `systemd --user` & D-Bus Activation Isolation:** Flatpak's `Background` portal (`org.freedesktop.portal.Background`) only supports launching the sandboxed app itself; it does not support registering a decoupled headless daemon (`clonedrived.service`) with native host D-Bus activation (`org.clonedrive.Daemon1.service`) or host CLI access (`clonedrive-cli`).
4. **Full Host Filesystem Mirroring Conflict:** Arbitrary mirror sync roots (`~/Documents`, `~/Projects`, external drives) plus `inotify` watching would require `--filesystem=host` and `--talk-name=org.freedesktop.secrets`, negating Flatpak's sandbox security model while still failing FUSE3.

**Verdict (`LNX-11`):** Flatpak is **Out of Scope for v1.0.0**. CloneDrive will NEVER ship a degraded or fake Flatpak build that silently drops FUSE3 virtual drive support (`AGENTS.md` §1 — No Simulated Features). Re-evaluation is conditioned on upstream Freedesktop Portal support for user-scoped FUSE3 mounts.

---

## 5. Consequences

- All v1.0.0 release pipelines build and verify native **RPM** (Fedora / COPR), **DEB** (Ubuntu / Debian), and **AUR** (`PKGBUILD`) packages.
- Uninstallation of every native package strictly removes only package-owned binaries/units/assets and **never deletes user synced folders, `~/.config/clonedrive`, `~/.local/state/clonedrive`, or `~/.cache/clonedrive`**.
