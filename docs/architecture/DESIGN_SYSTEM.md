# Design System & Native Linux GUI Architecture (`clonedrive-gui`)

[Português (Brasil)](../pt-BR/architecture/DESIGN_SYSTEM.md)

**Stage:** 01 — Project Foundation & Design System (`T1.4`)  
**Date:** 2026-12-09  
**Framework:** `egui` `0.38` + `eframe` `0.38` (`glow` OpenGL/EGL renderer, native Wayland & X11)  
**Target Platform:** Linux only (empirically validated on Fedora Linux 45, GNOME Shell 51.1 Wayland & XWayland)

---

## 1. Visual Identity & Core Principles

1. **Original Utilitarian Linux Identity:** Clean, restrained, high-contrast desktop precision designed for everyday file management and storage observability. Never copies Google proprietary logos, 4-color triangle motifs, or Material Web chrome.
2. **Pure D-Bus Client Boundary:** `crates/desktop` (`clonedrive-gui`) depends strictly on `clonedrive-core` and `clonedrive-ipc`. Zero compile-time dependency on `drive-api`, `sync-engine`, `transfer-engine`, `filesystem`, or `rusqlite`.
3. **Reactive Zero-Idle Rendering:** No continuous repaint loops, no polling timers, and `style.animation_time = 0.0`. The UI sleeps at `0` frames/sec and `~0%` CPU/GPU when idle, waking only on user input or session D-Bus `StatusChanged` signals from `clonedrived`.
4. **Honest Surface States:** Capabilities scheduled for Stages 02–07 display explicit roadmap notices rather than fabricated data or non-functional stubs.
5. **Accessibility Baseline:** All text and semantic status badges meet or exceed WCAG 2.2 AA (`>= 4.5:1` normal text, `>= 7.0:1` primary text, enforced by automated unit test `theme::tests::palettes_meet_wcag_aa_text_contrast`). Minimum interactive hit height is `34 px`.

---

## 2. Color Tokens (Light & Dark)

Themes support `Auto` (reads XDG Desktop Portal `org.freedesktop.portal.Settings::ReadOne("org.freedesktop.appearance", "color-scheme")` over session D-Bus), `Light` (*Nordic Slate*), and `Dark` (*Carbon Graphite*).

### 2.1. Surfaces, Borders & Typography

| Token | Light (`Nordic Slate`) | Dark (`Carbon Graphite`) | Usage |
|---|---|---|---|
| `bg_canvas` | `#F7F8FA` | `#12151B` | Primary window canvas |
| `bg_sidebar` | `#EFF2F6` | `#171B23` | Navigation rail background |
| `bg_surface` | `#FFFFFF` | `#1D222C` | Cards, panels, tables |
| `bg_surface_elevated` | `#F2F5F9` | `#252C39` | Secondary controls, swatches |
| `border_subtle` | `#D8DEE9` | `#2C3443` | Card and rail hairlines |
| `border_strong` | `#BCC6D6` | `#3B4559` | Dividers, active frames |
| `text_primary` | `#161B22` | `#EDF1F7` | Headings and primary copy (`>= 14:1`) |
| `text_secondary` | `#4B5563` | `#B4BECA` | Supporting descriptions (`>= 7.4:1`) |
| `text_muted` | `#5B677A` | `#8B97A8` | Captions, shortcuts, metadata (`>= 4.6:1`) |
| `accent` | `#1D5FD1` | `#5B9BFF` | Primary actions, active nav indicator (`>= 5.7:1`) |
| `accent_hover` | `#174EB0` | `#7DB1FF` | Hover / active stroke |
| `accent_tint` | `#E7F0FD` | `#1E304F` | Selected navigation fill, hover surface |

### 2.2. Semantic Status Badges

| Status | Light (`fg` / `bg`) | Dark (`fg` / `bg`) | Meaning |
|---|---|---|---|
| **Synced** | `#157347` / `#E6F4EC` | `#6EE7B7` / `#132E24` | Daemon connected / file synchronized |
| **Syncing** | `#1D5FD1` / `#E7F0FD` | `#7DB1FF` / `#1E304F` | Active transfer / scheduled stage tag |
| **Offline Pinned** | `#0F766E` / `#E6F6F4` | `#5EEAD4` / `#123236` | Locally pinned for offline reads |
| **Conflict** | `#9A4506` / `#FEF3C7` | `#FBBF24` / `#3A2B12` | Preserved local/remote conflict copy |
| **Error** | `#B91C1C` / `#FEE2E2` | `#F87171` / `#3B181B` | Daemon offline / integrity or API error |
| **Paused** | `#475569` / `#E2E8F0` | `#CBD5E1` / `#28303E` | Sync or daemon manually paused |

---

## 3. Typography, Spacing & Iconography

- **Type Scale (`egui::TextStyle`):**
  - View Title: `22.0 pt` bold proportional
  - Section / Card Title: `15.5 pt` bold proportional
  - Body: `13.5 pt` proportional
  - Navigation / Button: `13.0 pt` proportional
  - Caption / Metadata: `11.5–12.0 pt` proportional or `12.5 pt` monospace for PIDs, sizes, paths
- **4px Spatial Grid (`Spacing`):** `XS = 4`, `SM = 8`, `MD = 12`, `LG = 16`, `XL = 24`; sidebar width `224 px`; corner radii `SM = 6`, `MD = 10`, `PILL = 255`.
- **Original Iconography:**
  - Desktop/packaging SVG sources live in `assets/icons/` (`clonedrive.svg`, `overview.svg`, `folder.svg`, `sync.svg`, `transfers.svg`, `settings.svg`).
  - Runtime GUI icons are painted via `egui::Painter` geometric primitives in `crates/desktop/src/icons.rs`, guaranteeing razor-sharp HiDPI rendering without SVG rasterizer runtime dependencies.

---

## 4. Navigation Shell & Keyboard Shortcuts

The application provides all 10 top-level views defined in `docs/architecture/ARCHITECTURE.md` §4.7 with full `en` and `pt-BR` live localization (`crates/core/src/i18n.rs`):

| Shortcut | View (EN) | View (PT-BR) | Stage Availability |
|---|---|---|---|
| `Ctrl+1` | Overview | Visão geral | Live in Stage 01 (D-Bus status, metrics, pause/resume) |
| `Ctrl+2` | My Files | Meus arquivos | Stage 03 |
| `Ctrl+3` | Shared | Compartilhados | Stage 03 |
| `Ctrl+4` | Recents | Recentes | Stage 03 |
| `Ctrl+5` | Starred | Favoritos | Stage 03 |
| `Ctrl+6` | Trash | Lixeira | Stage 03 |
| `Ctrl+7` | Transfers | Transferências | Stage 04 |
| `Ctrl+8` | Sync & Mounts | Sincronização | Stages 05–07 |
| `Ctrl+9` | Accounts | Contas | Stage 02 |
| `Ctrl+0` / `Ctrl+,` | Settings | Configurações | Live in Stage 01 (Theme, Language, Design System Gallery) |
| `F5` | Refresh daemon status | Atualizar status do daemon | Live in Stage 01 |

---

## 5. Empirical Fedora 45 Audit — Wayland, X11 & AccessKit (`H-03`)

Measured on **2026-12-09** on the reference workstation: **Fedora Linux 45 (GNOME Shell 51.1, kernel `7.3.7-300.fc45.x86_64`, Intel Core i5-13420H, `rustc 1.99.1`, `eframe 0.38.0`, release binaries)** using built-in passive observers (`--audit-idle-secs 3` and `--audit-scroll-frames 240` over the 1,000-row virtualized table in Settings).

### 5.1. Measured Results (Idle 3 s & 240-Frame Scroll Stress)

| Run | Display Backend | `accesskit` Feature | Cold Startup (`PERF-06`) | Idle Repaints / 3 s (`PERF-04/05`) | CPU Ticks (10 ms/tick) | PSS (`PERF-02`) | RSS | Binary Size |
|---|---|---|---|---|---|---|---|---|
| Idle (3 s) | Native Wayland | `false` (default) | **37 ms** | **0** (`4 -> 4`) | **0** | **49.2 MiB** (`50,337 KiB`) | 110.3 MiB | **17 MiB** |
| Idle (3 s) | Native Wayland | `true` | **74 ms** | **0** (`4 -> 4`) | **0** | **52.1 MiB** (`53,334 KiB`) | 113.3 MiB | **22 MiB** |
| Idle (3 s) | X11 / XWayland | `false` (default) | **61 ms** | **0** (`8 -> 8`) | **0** | **41.3 MiB** (`42,292 KiB`) | 76.1 MiB | **17 MiB** |
| Idle (3 s) | X11 / XWayland | `true` | **114 ms** | **0** (`8 -> 8`) | **0** | **44.0 MiB** (`45,088 KiB`) | 79.0 MiB | **22 MiB** |
| Scroll Stress (240 f, 1k rows) | Native Wayland | `false` | 69 ms | N/A (`1,719 ms` wall, ~140 FPS) | 37 ticks | 49.9 MiB | 111.0 MiB | 17 MiB |
| Scroll Stress (240 f, 1k rows) | Native Wayland | `true` | 57 ms | N/A (`1,713 ms` wall, ~140 FPS) | 38 ticks | 52.4 MiB | 113.5 MiB | 22 MiB |
| Scroll Stress (240 f, 1k rows) | X11 / XWayland | `false` | 76 ms | N/A (`1,768 ms` wall, ~136 FPS) | 42 ticks | 41.6 MiB | 76.3 MiB | 17 MiB |
| Scroll Stress (240 f, 1k rows) | X11 / XWayland | `true` | 94 ms | N/A (`1,730 ms` wall, ~139 FPS) | 42 ticks | 44.3 MiB | 79.1 MiB | 22 MiB |

### 5.2. AccessKit Feature-Flag Decision (`AD-UI-01`, `H-03`)

**Empirical Findings:**
1. **Reactive Idle Behavior Verified:** Both Native Wayland and X11/XWayland achieved **exact `0` repaints and `0` CPU ticks** over a 3-second idle window (`PERF-04`, `PERF-05`), with cold startup between **37 ms and 114 ms** (`PERF-06` target `<= 1,000 ms`) and idle PSS between **41.3 MiB and 52.1 MiB** (`PERF-02` target `30–80 MiB`).
2. **AT-SPI Inactive Scroll Cost:** With `eframe 0.38` + `accesskit_unix 0.24.2` and no active screen reader consuming AT-SPI D-Bus events, scroll CPU overhead on 240 frames over 1,000 rows was negligible (`37` vs `38` ticks on Wayland; `42` vs `42` ticks on X11).
3. **Measured Overhead of Enabling `accesskit` Today:** Enabling `--features accesskit` adds **+5 MiB binary size** (`17 -> 22 MiB`), **+2.8–3.0 MiB PSS**, and pulls `atspi 0.29` -> **`zbus v5.19.0` + `async-io`/`async-executor`** (duplicating both `zbus` and the async runtime alongside our workspace's `zbus v6.6.0` + `tokio`).

**Decision (`AD-UI-01`):**
- Keep `accesskit` as an **explicit opt-in Cargo feature** (`crates/desktop/Cargo.toml`: `accesskit = ["eframe/accesskit"]`, disabled in `default`) during Stages 01–07.
- Re-benchmark with an active AT-SPI screen reader (GNOME Orca) against the 10,000-row virtualized file table in Stage 03 (`T3.3`) and Stage 08 (`T8.4`), and re-evaluate enabling by default once upstream `atspi` migrates to `zbus 6`.
