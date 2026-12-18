# Multi-DE Compatibility Audit & File-Manager Emblem Feasibility Study (`T8.4`)

[Português (Brasil)](../pt-BR/audits/DE_COMPATIBILITY.md)

**Date:** 2026-12-14  
**Stage:** 08 — Native Linux Desktop Integration & CLI Polish  
**Requirements Covered:** `LNX-01`, `LNX-06`, `LNX-07`  
**Honesty Policy (`AGENTS.md` §1 & `T8.4`):** Only environments actually executed and measured on live hardware are marked **Verified**. Uninstalled desktop environments are explicitly marked **Not Yet Tested on Host** — zero fabricated compatibility claims.

---

## 1. Live Host Verification Environment

- **Distribution:** Fedora release 45 (Forty Five)
- **Kernel:** `7.3.8-300.fc45.x86_64`
- **Desktop Environment:** GNOME Shell `51.2` (`XDG_CURRENT_DESKTOP=GNOME`, `XDG_SESSION_TYPE=wayland`)
- **File Manager Installed:** GNOME Files (`nautilus 51.2`)
- **Session Services Observed Live (`busctl --user list`):**
  - `org.freedesktop.portal.Desktop` (`xdg-desktop-portal-gnome` + `xdg-desktop-portal-gtk`) — `org.freedesktop.appearance/color-scheme` returned `u 1` (Prefer Dark).
  - `org.freedesktop.Notifications` — active (`gnome-shell` / `gjs`).
  - `org.kde.StatusNotifierWatcher` — active (`gnome-shell` AppIndicator extension).
  - `org.freedesktop.secrets` — active (`oo7-daemon`).
  - `/dev/fuse` (`crw-rw-rw-`) + `/usr/bin/fusermount3` (`3.18.3`, `-rwsr-xr-x`).

---

## 2. Empirical Desktop Compatibility Matrix

| Desktop Environment / Protocol | GUI Startup & Idle Repaints (`clonedrive-gui`) | Theme Auto (XDG Portal) / Light / Dark | Notifications (`org.freedesktop.Notifications`) | Optional Tray (`ksni` SNI) | Virtual Drive (`FUSE3`) & Mirror Browse | Status |
|---|---|---|---|---|---|---|
| **Fedora 45 — GNOME 51.2 (Wayland)** | Verified: `86 ms` cold startup; reactive zero-unconditional-repaint loop; `accesskit=false` workaround for GNOME 51 `H-03`; 83.1 FPS on 10k items (`T3.3`) | Verified: Portal `color-scheme=1` live; Light/Dark/Auto switch persisted atomically (`0600`) | Verified: `NotificationCenter` wired to live `org.freedesktop.Notifications` with EN/PT-BR & secret redaction (`desktop_notify_tray_t82`) | Verified: live `ksni 0.3.9` registration, refresh, and clean shutdown when `StatusNotifierWatcher` is present; explicit opt-out tested | Verified: unprivileged FUSE3 RO + RW (`TS-02` 10k items, `TS-03` 25 levels, `B-07` 500 MiB seek in 60ms, `VFS-08` safe-save & unlink-while-open, `TS-08` recovery) compatible with Nautilus 51.2 | **Verified (Live Host)** |
| **Fedora 45 — GNOME 51.2 (XWayland / X11)** | Verified (`WAYLAND_DISPLAY=""`): `101 ms` cold startup, `spurious_repaints=0` over 2 s idle window; 88.2 FPS on 10k items (`T3.3`) | Verified: Light/Dark/Auto themes render cleanly under X11/OpenGL (`glow`) | Verified: same session D-Bus `org.freedesktop.Notifications` | Verified: same session D-Bus SNI watcher + clean `DegradedNoWatcher` codepath verified for vanilla GNOME without AppIndicator | Verified: kernel FUSE3 mount is display-protocol agnostic | **Verified (Live Host)** |
| **KDE Plasma 6 (Wayland / X11 + Dolphin)** | *Not yet tested on host (`dolphin` / Plasma session not installed)* — uses standard `winit`/Wayland/X11 + `egui_glow` | Uses standard `org.freedesktop.portal.Settings` (`color-scheme`) | Uses standard `org.freedesktop.Notifications` | Uses native `org.kde.StatusNotifierWatcher` via `ksni` | Standard POSIX FUSE3 mount (`~/Google Drive/<account>`) | **Pending Manual KDE VM Validation (Stage 10)** |
| **Xfce 4 (X11 + Thunar)** | *Not yet tested on host (`thunar` / Xfce session not installed)* — X11 backend verified via XWayland | Manual Light/Dark selection supported if portal absent | Uses standard `org.freedesktop.Notifications` | Uses `org.kde.StatusNotifierWatcher` (xfce4-statusnotifier-plugin) or degrades cleanly | Standard POSIX FUSE3 mount (`~/Google Drive/<account>`) | **Pending Manual Xfce VM Validation (Stage 10)** |

### Key Verified Desktop Integration Checks (Fedora 45)
- `systemd-analyze --user verify` on `packaging/systemd/clonedrived.service`: **PASS (0 warnings, 0 errors)**; `NoNewPrivileges` intentionally omitted to preserve unprivileged `/usr/bin/fusermount3` setuid compatibility.
- `desktop-file-validate` on `assets/desktop/org.clonedrive.CloneDrive.desktop` & `assets/desktop/org.clonedrive.WorkspaceOpener.desktop`: **PASS (0 errors, 0 hints)**.
- `update-mime-database` on `assets/mime/clonedrive-workspace.xml`: **PASS** (`*.gdoc`, `*.gsheet`, `*.gslides`, `*.gdraw`, `*.gform` registered cleanly -> `clonedrive-cli open-stub %f` with `T-E03` HTTPS allowlist).
- `clonedrive-cli doctor` offline diagnostics: **PASS** (clean stdout, zero stray stderr, zero secret leakage).

---

## 3. Technical Feasibility Study & Formal Decision: File-Manager Emblems & Context Menus (`LNX-07`, P2)

### 3.1. Target File Managers & Native Extension APIs

| File Manager | Extension Mechanism | Runtime Dependency Impact | Packaging & ABI Stability Risk |
|---|---|---|---|
| **GNOME Files (Nautilus 43+/51+)** | `libnautilus-extension-4` (C/Rust `.so` plugin) or `nautilus-python` (Python script calling session D-Bus) | `nautilus-python` is **not installed by default** on Fedora 45 Workstation (`rpm -q nautilus-python` -> not installed). Native C ABI `.so` must be rebuilt per GNOME SONAME bump. | Medium–High: GTK4/Nautilus ABI shifts across Fedora releases; Python script avoids ABI breaks but adds a Python + GI runtime dependency. |
| **KDE Dolphin (Plasma 6 / KF6)** | `KFileItemActionPlugin` (context menu) + `KOverlayIconPlugin` (emblems) compiled as C++/Qt6 `.so` plugins | Requires `kf6-kio-devel`, `qt6-qtbase-devel`, C++ toolchain — completely separate from CloneDrive's pure-Rust workspace. | High: tightly coupled to KDE Frameworks 6 SONAME; must be packaged as an isolated optional subpackage (`clonedrive-dolphin`). |
| **Xfce Thunar** | `thunarx-3` C shared library plugin (`ThunarxMenuProvider`) | Requires `Thunar-devel` / GTK3 C headers; Thunar does not expose a stable lightweight emblem overlay API comparable to Dolphin/Nautilus without GIO metadata attributes. | Medium: GTK3 plugin ABI separate from core Rust binaries. |

### 3.2. Decoupled Architecture Requirement (Non-Negotiable)

If/when implemented, **zero** file-manager plugin code may ever link into `clonedrived`, `clonedrive-gui`, or `clonedrive-cli`, nor directly open SQLite databases. Any optional extension MUST be an isolated, read-only D-Bus client calling a future lightweight method (e.g., `org.clonedrive.Sync1::GetPathStatus(path) -> ("synced" | "syncing" | "conflict" | "offline_pinned" | "untracked")`) with aggressive short timeouts (`<= 50 ms`) so file managers can never stall.

### 3.3. Formal Architectural Decision (`LNX-07` — ADR Summary)

- **Decision:** **Defer optional file-manager emblem/context-menu extensions (`LNX-07`, Priority P2) to post-v1.0 (`v1.1` optional distro sub-packages: `clonedrive-nautilus`, `clonedrive-dolphin`, `clonedrive-thunar`).**
- **Rationale:**
  1. **Zero Core Bloat & Dependency Hygiene:** Keeping C++/Qt6 (`KF6`), GTK3 (`thunarx-3`), and Python/GI (`nautilus-python`) out of v1.0 preserves a 100% pure-Rust, auditable, fast-building workspace (`REL-03`, `REL-06`).
  2. **Full Functional Coverage Already Delivered:** Users already have complete Sync, Offline Pinning, Sharing, and Conflict controls inside `clonedrive-gui`, `clonedrive-cli`, native desktop notifications, optional SNI tray, and seamless POSIX browsing inside Nautilus/Dolphin/Thunar via FUSE3 (`VFS-01`..`VFS-09`, `LNX-06`).
  3. **Clean Upgrade Path for v1.1:** Because `clonedrived` already exposes clean, token-free session D-Bus interfaces (`org.clonedrive.*`), optional v1.1 sub-packages can query status over D-Bus without altering core daemon or storage invariants.
