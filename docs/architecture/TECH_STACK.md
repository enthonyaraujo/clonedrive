# Technology Stack Validation & Dependency Governance

[Português (Brasil)](../pt-BR/architecture/TECH_STACK.md)

**Stage:** 00 — Research & Planning  
**Date:** 2026-12-08  
**Target MSRV:** Rust `1.95+` (Host verified: `rustc 1.99.1`, `cargo 1.99.1`; exact MSRV pinned in Stage 01 `Cargo.toml`)  
**Status:** Draft for Stage 00 Approval

---

## 1. Validation Criteria

Every proposed crate and system integration was evaluated against six mandatory criteria:
1. **Maturity & Maintenance (2025–2026 ecosystem health)**
2. **License Compatibility** (permissive licenses: MIT, Apache-2.0, BSD, CC0-1.0, ISC — no copyleft contamination)
3. **Linux / Fedora 45 Compatibility** (Wayland + X11, rootless execution, SELinux-friendly)
4. **Memory & CPU Footprint** (no Chromium/WebView, minimal transitive bloat)
5. **Security & Pure-Rust Preference** (avoid unnecessary C FFI surface where mature pure-Rust alternatives exist)
6. **Necessity** (no redundant crates serving overlapping roles)

---

## 2. Consolidated Definitive Stack Matrix

| Component | Selected Technology | Track (2025–2026) | License | Verdict & Rationale |
|---|---|---|---|---|
| **Language** | Rust (Edition 2024) | `rustc 1.99.1` (host) | MIT / Apache-2.0 | Memory safety, zero GC pauses, single static/slim ELF binaries, strong async + systems ecosystem. |
| **Native GUI** | `egui` + `eframe` (`wgpu` + `glow` fallback) | `0.30–0.34+` | MIT OR Apache-2.0 | Pure Rust, native Wayland & X11 via `winit`, zero WebView/Chromium, reactive zero-idle repaint, ~15–40 MB base RSS. **Caveat:** Benchmark `accesskit` on GNOME 51.1 Wayland in Stage 01/03 due to documented D-Bus CPU overhead on rapid scroll/pointer events. |
| **Async Runtime** | `tokio` | `1.54.x` | MIT | De facto Rust async standard (`async-std` deprecated). Use minimal feature set (`rt-multi-thread`, `macros`, `sync`, `time`, `net`, `fs`, `signal`) — avoid `full`. |
| **HTTP / TLS Client** | `reqwest` (`rustls-tls`, no OpenSSL) | `0.13.x` | MIT OR Apache-2.0 | Pure-Rust TLS (`rustls` + native root certs), eliminates system OpenSSL ABI drift across distros. Include configurable HTTP/1.1 fallback (`http1_only`) mirroring Rclone's Drive HTTP/2 workaround. |
| **Cloud API** | Direct Google Drive API v3 (custom typed client in `drive-api`) | REST v3 over HTTPS | N/A | Avoid bloated auto-generated Google API crates (`google-drive3` pulls heavy `hyper`/legacy deps). A lean, purpose-built `reqwest` + `serde` client gives full control over partial `fields`, adaptive pacing, and resumable `308` sessions. |
| **OAuth 2.0 + PKCE** | Custom minimal PKCE + loopback listener in `auth` (or `oauth2` crate v5) | RFC 7636 / RFC 8252 | MIT / Apache-2.0 | Very small surface area; explicit control over `127.0.0.1` loopback binding, `state` verification, PKCE S256, and strict zero-log redaction. |
| **Credential Storage** | **`oo7`** (Primary) behind `CredentialStore` trait | `0.6–0.7+` | MIT | **Refinement vs. initial proposal (`keyring`):** `oo7` is pure Rust, built directly on `zbus` (which we already use!), supports Freedesktop Secret Service (GNOME Keyring, KWallet, KeePassXC) AND XDG Portal encrypted file backend with zero C `libsecret` dependency. Keeping a `CredentialStore` trait preserves easy fallback/mocking for tests. |
| **Secret Memory Hygiene** | `secrecy` + `zeroize` | `0.10` / `1.8+` | MIT OR Apache-2.0 | Prevents accidental `Debug`/`Display` token logging and zeroes secret buffers on drop. |
| **Local Database** | `rusqlite` (`bundled`, `modern_sqlite`) | `0.38–0.41+` | MIT | Proven synchronous SQLite bindings, predictable WAL behavior, zero ORM bloat, low RAM footprint. Run on dedicated blocking actor/pool to keep Tokio non-blocking. |
| **Virtual Filesystem** | `fuser` (FUSE3 via `fusermount3`) | `0.15–0.18+` | MIT | Mature pure-Rust FUSE protocol implementation with unprivileged `fusermount3` mounting. Dedicated OS thread pool cleanly isolates kernel FUSE calls from Tokio async tasks. |
| **File Monitoring** | `notify` + `notify-debouncer-full` | `8.x / 9.x` | CC0-1.0 / MIT-Apache-2.0 | Native Linux `inotify` backend; debouncer coalesces rapid editor temp/rename bursts. |
| **IPC** | `zbus` | `6.x` | MIT | Pure-Rust async D-Bus implementation (`zbus_names` absorbed into `zbus` v6); shares runtime with `oo7`, notifications, NetworkManager, and logind (`PrepareForSleep`). |
| **Desktop Notifications** | `notify-rust` (or direct `zbus` call to `org.freedesktop.Notifications` / `ashpd`) | `4.x` / `ashpd 0.10+` | MIT / Apache-2.0 | Standard Freedesktop notifications without C `libnotify` dependency. |
| **System Tray (Optional)** | `ksni` | `0.3.x` | Apache-2.0 | Pure-Rust StatusNotifierItem (SNI) over D-Bus; works natively on KDE Plasma, COSMIC, Waybar, Xfce, and GNOME with AppIndicator extension. Gracefully no-ops if no SNI watcher exists. |
| **XDG Paths & Browser Launch** | `directories` + `open` (or `ashpd::open_uri`) | Stable | MIT / Apache-2.0 | Strict XDG Base Directory compliance + safe default-browser opening (`xdg-open`/Portal). |
| **Serialization** | `serde` + `serde_json` + `toml` | `1.0.x` / `0.8+` | MIT OR Apache-2.0 | Standard Rust zero-overhead serialization for Drive JSON, config TOML, and IPC. |
| **Cryptography / Hashing** | `sha2`, `md-5`, `rand`, `base64` | Stable RustCrypto | MIT OR Apache-2.0 | Streaming SHA-256 & MD5 integrity checks, PKCE verifier/challenge & CSPRNG `state`. |
| **Logging & Diagnostics** | `tracing` + `tracing-subscriber` + `tracing-journald` | `0.1.x` / `0.3.x` | MIT | Structured spans, native `systemd` journald integration, custom redaction formatter. |
| **Error Handling** | `thiserror` (libs) + `anyhow` (bins) | `2.x` / `1.x` | MIT OR Apache-2.0 | Typed domain errors across library crates; rich context chains in `daemon`, `desktop`, `cli`. |
| **CLI** | `clap` (`derive`) | `4.5.x` | MIT OR Apache-2.0 | Ergonomic CLI, shell completions (`clap_complete`), JSON output mode. |
| **Testing & Benchmarks** | `proptest`, `wiremock`, `tempfile`, `criterion` | Dev-deps only | MIT / Apache-2.0 | Property testing for sync state machine, HTTP contract mocking, microbenchmarks. |
| **Supply Chain Auditing** | `cargo-audit`, `cargo-deny` | CI tools | MIT / Apache-2.0 | Enforces zero vulnerable advisories, permissive license allowlist, duplicate dependency control. |

---

## 3. Key Architectural Trade-Offs & Evaluated Alternatives

### 3.1. GUI Framework: `egui`/`eframe` vs. Alternatives
- **`egui`/`eframe` (Selected):** Pure Rust, fast iteration, reactive zero-idle repaint, native Wayland & X11, tiny binary/RAM footprint, easy custom Design System, zero C GTK/Qt ABI coupling across distros.
  - *Risk to manage:* Complex file-table virtualization, native file-picker dialogs (use `rfd` / XDG FileChooser Portal via `ashpd`), and `accesskit` CPU profiling on GNOME Wayland.
- **`gtk4-rs` / `libadwaita` (Not Selected):** Great GNOME native look, but heavy C GObject/GTK4 runtime dependency, awkward look on KDE Plasma/Xfce, and steeper packaging/ABI coupling.
- **`iced` (Not Selected):** Pure Rust alternative, but historically higher API churn between minor releases and heavier retained widget state; `egui` matches the project's proposed stack and utilitarian data-dense file/transfer UIs well.
- **`Tauri` / `Electron` (Explicitly Rejected):** Violates Principle #4 (no Electron, Chromium, or WebView).

### 3.2. Secret Storage: `oo7` vs. `keyring`
- **`oo7` (Recommended Primary):** Linux-native, pure Rust, async over `zbus` (already in the daemon), handles Secret Service (`org.freedesktop.secrets`) without pulling in C `libsecret` or cross-platform Windows/macOS shims.
- **`keyring` v4 (Fallback Option):** Modularized in v4 (`keyring-core`), still viable if an alternate backend is needed, so wrapping `oo7` behind an internal `CredentialStore` trait gives us the cleanest architecture with zero lock-in.

### 3.3. FUSE Library: `fuser` vs. `fuse3`
- **`fuser` (Selected):** Battle-tested, matches project brief, clean synchronous trait callbacks executed on a bounded OS thread pool communicating with Tokio via channels — avoids deadlocks between kernel FUSE writeback locks and async runtime executors.
- **`fuse3` (Alternative):** Pure async Tokio integration, good project, but smaller community track record and higher sensitivity to async runtime starvation under heavy kernel writeback.

### 3.4. Database: `rusqlite` vs. `sqlx`
- **`rusqlite` (Selected):** Synchronous SQLite with zero async-pool overhead, full access to SQLite pragmas/backup/incremental blob APIs, smaller compile-time footprint (no compile-time DB macro setup required for contributors).
- **`sqlx` (Not Selected):** Adds unnecessary multi-database abstraction and macro build complexity for a local single-file SQLite state store.

---

## 4. Dependency Hygiene Rules

1. **Workspace-Centralized Versions:** All third-party dependencies are declared in `[workspace.dependencies]` in root `Cargo.toml` to prevent duplicate major versions.
2. **Minimal Feature Flags:** Never use `tokio = { features = ["full"] }` or unnecessary default features (`reqwest` with `default-features = false, features = ["rustls-tls", "json", "stream", "gzip"]`).
3. **CI Enforcement (`deny.toml`):** Reject GPL/AGPL/proprietary transitive crates, known RustSec advisories, and unverified git dependencies.
4. **System Package Compatibility (Fedora RPM):** Prefer pure-Rust crates (`rustls`, `oo7`, `zbus`, `rusqlite` bundled or system `sqlite-libs` feature-gated for distro maintainers) so RPM/DEB/AUR packaging stays clean and reproducible.
