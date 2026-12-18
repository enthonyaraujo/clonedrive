# AGENTS.md — Engineering Guidelines for Native Linux Google Drive Client

This document defines the non-negotiable engineering rules, architecture boundaries, security invariants, Trello/Git/HANDOFF governance workflow, and verification gates for all AI coding agents and human contributors working in this repository.

---

## 1. Mission & Non-Negotiable Principles

- **Target Platform:** Linux only. **Fedora Linux** (currently validated on Fedora 45, GNOME Wayland + X11) is the primary development and verification target. Do NOT add Windows or macOS portability layers.
- **Language & UI:** Application logic, daemon, sync engine, and native GUI are written in **Rust**. GUI uses **`egui` / `eframe`**. **Electron, Chromium, and WebViews are strictly forbidden.**
- **Direct Cloud Communication:** Communicate directly over HTTPS/TLS with official Google OAuth 2.0 and Google Drive API v3 endpoints. **No intermediary servers or proxies.**
- **Zero External Sync Wrappers:** Do NOT shell out to `rclone` or depend on any official Windows client binaries. REA (`reverse-engineer-anything`) was used strictly for Stage 00 research and must NEVER become a build or runtime dependency.
- **Integrity Over Performance:** Never sacrifice file integrity, checksum verification, atomic writes, `storage_journal` consistency, or SQLite durability for speed.
- **No Simulated Features:** Never stub out a capability and present it to the user as working. Unimplemented, partially viable, or API-limited features must be surfaced transparently.
- **Original Identity:** Build an original, minimalist, trustworthy visual design. Never copy Google proprietary UI assets, icons, code, or credentials.

---

## 2. Repository Architecture (11-Crate Cargo Workspace)

```text
crates/
├── core/              # Shared domain types (AccountId, FileId), config, XDG paths, errors, i18n
├── ipc/               # Pure-Rust D-Bus (zbus) interfaces, DTOs, signals
├── storage/           # SQLite WAL state DB, migrations, storage_journal, bounded content cache, staging
├── auth/              # OAuth 2.0 + PKCE loopback server, Personal/BYOC config, token refresh, oo7 Secret Service
├── drive-api/         # Typed Google Drive API v3 client, adaptive pacer, resumable HTTP transport
├── transfer-engine/   # Persistent transfer queue, bounded concurrency, bandwidth limits, checksums
├── sync-engine/       # ID-anchored 3-way reconciler, inotify watcher, per-drive Changes API, conflicts
├── filesystem/        # Unprivileged FUSE3 (fuser) virtual drive (Phase A RO -> Phase B RW)
├── daemon/            # Bin: clonedrived (headless systemd --user service)
├── desktop/           # Bin: clonedrive-gui (egui/eframe, pure D-Bus client — NO direct DB/API deps!)
└── cli/               # Bin: clonedrive-cli (clap CLI, D-Bus client + offline diagnostics)
```

### Hard Architectural Boundaries
1. `desktop` MUST depend ONLY on `core` and `ipc`. Never link `drive-api`, `sync-engine`, `filesystem`, or `rusqlite` into `desktop`.
2. `clonedrived` MUST continue syncing, transferring, and serving FUSE mounts when `clonedrive-gui` is closed.
3. All accounts MUST be strictly isolated (separate SQLite DB, cache directory `0700`, FUSE mountpoint, Secret Service namespace, and pacer).
4. `egui` rendering MUST remain strictly reactive (`0` repaints/sec when idle). Never add unconditional `request_repaint()` loops.

---

## 3. Security & Data-Integrity Coding Rules (Mandatory)

1. **Never log secrets:** Wrap tokens and BYOC client secrets in `secrecy::SecretString` (`zeroize`). Never log `Authorization`, `access_token`, `refresh_token`, `client_secret`, or OAuth redirect query params (`code=`, `state=`).
2. **Never store plaintext tokens on disk:** Persist credentials strictly via `oo7` (Freedesktop Secret Service). Fail closed if unavailable.
3. **Never expose tokens over D-Bus.**
4. **Never assume a specific CASA tier before Google classification:** Support Personal/Testing Mode and BYOC first; never embed unverified shared OAuth secrets in public code.
5. **Never discard unsynced local edits:** On any conflict, TOCTOU upload race, or remote deletion of a locally modified file, preserve both versions deterministically and notify the user.
6. **Never make destructive decisions from `mtime` alone:** Always reconcile via 3-way state (`base` × `local` × `remote`), `headRevisionId`, and SHA-256/MD5 checksums.
7. **Two-stage non-atomic conflict defense:** Because Google Drive API v3 lacks server-enforced `If-Match`, pre-flight `headRevisionId` verification is **non-atomic**. ALWAYS pair pre-flight verification with **post-upload `revisions.list` lineage verification** and conservative version preservation (`keepForever` where permitted + conflict copy on race or ambiguity).
8. **Formal SQLite <-> physical cache recovery:** Every disk write/eviction MUST follow the 4-phase `storage_journal` protocol (same-filesystem staging `.part` -> checksum -> `fsync(file)` -> atomic `rename` -> `fsync(parent_dir)` -> SQLite WAL commit) and run idempotent `recover_storage_state()` on boot.
9. **Honest Workspace export handling:** Never assume `exportLinks` universally bypasses all Google export caps; validate `Content-Type` against HTML error redirects, stream to disk, and fall back gracefully to opening `webViewLink` in the default browser.
10. **Default remote deletes to Trash:** Sync/FUSE deletions must call `files.update(trashed=true)`, NEVER permanent `files.delete` (reserved exclusively for explicit confirmed Trash emptying).
11. **Mass-deletion circuit breaker:** Halt propagation and require explicit user confirmation if a batch deletes `> 50` files or `> 20%` of a sync root.
12. **Untrusted remote filenames & symlinks:** Sanitize/validate every remote `name` against path traversal (`..`, `/`, `\0`), handle duplicate sibling names deterministically via `file_id`, and never follow local symlinks outside the sync root (`O_NOFOLLOW`).
13. **Zero `unsafe` by default:** Enforce `#![forbid(unsafe_code)]` across workspace crates unless an explicitly reviewed, isolated Linux syscall wrapper is documented.

---

## 4. Mandatory Trello + Git + HANDOFF.md Workflow (All AI Agents)

**Project Trello Board:** `https://trello.com/b/sF4gup9J/google-drive-linux`  
*(Reference methodology adapted from `gitRUST`; NEVER modify the `gitRUST` board.)*

Every AI coding agent (Antigravity, Codex, Claude Code, OpenCode) working on this repository MUST follow this exact 9-step cycle:

1. **Read context first:** Read `AGENTS.md`, `HANDOFF.md`, `docs/ROADMAP.md`, `docs/audits/TRACEABILITY_MATRIX.md`, and inspect the Trello board (`Em andamento` and `A fazer` lists) plus `git status` / `git log -n 5` before starting any work.
2. **Identify the next authorized card:** Pick ONLY the next dependency-ready, maintainer-authorized card from `A fazer` (never pull future stages out of `Backlog` without authorization).
3. **Move only the active card to `Em andamento`:** Keep `Em andamento` strictly limited to the single active task being implemented.
4. **Implement strictly within card scope:** Follow the card's `**Onde**`, `**O que fazer**`, `**Regras que não podem faltar**`, and checklist. Do not expand scope silently or implement unapproved features.
5. **Run all mandatory quality & security gates:** Execute formatting, linting, tests, security audits, and any UI/Wayland/X11 or FUSE checks required by the card.
6. **Record concrete evidence on the card:** Update the Trello card description (or post a structured comment) with **Estado implementado**, **Commit**, **Validações** (actual command outputs, never invented), and **Pendências**. Check off only verified checklist items.
7. **Move card to the matching Review column:** Move back-end/core/infra/docs cards to **`REVISÃO (BACK END)`** and GUI/UX/tray cards to **`REVISÃO (FRONT END)`**.
8. **Wait for maintainer approval before `Concluído`:** **NEVER** mark a card done or move it into **`Concluído`** without explicit approval from the maintainer (Enthony).
9. **Synchronize `HANDOFF.md` and `TRACEABILITY_MATRIX.md`:** Update `docs/audits/TRACEABILITY_MATRIX.md` with implementation/test status and overwrite `HANDOFF.md` (gitignored once Git is initialized) with the exact repository, commit, test, and Trello state.

### Language Convention (Strict Split)
- **English:** Source code, comments, identifiers, Conventional Commit messages, ADRs, and repository technical documentation (`docs/`, `AGENTS.md`, `README.md`, `CHANGELOG.md`).
- **Brazilian Portuguese (`pt-BR`):** Trello cards/comments and direct conversation with the maintainer.
- **End-user GUI/CLI:** Dual localization in **English (`en`)** and **Brazilian Portuguese (`pt-BR`)**.

---

## 5. Git, Workspace Safety & Authorization Gates

> **CRITICAL WORKSPACE NOTE (Observed in Stage 00):** Before Stage 01 begins, `/home/enthony/GitHub/google-drive-linux` does NOT contain its own `.git` directory, causing `git` commands to resolve to `/home/enthony`. Task `ETAPA 01 - T1.1` MUST initialize a dedicated `git init` inside `/home/enthony/GitHub/google-drive-linux` and IMMEDIATELY add `GoogleDriveSetup.exe` (268 MiB reference installer) and `HANDOFF.md` to `.gitignore` before creating any commit.

- **Stage-Gated Execution:** Follow `docs/ROADMAP.md`. Every stage delivers all 10 governance items.
- **Branches & Commits:** Per maintainer directive (2026-12-09), work directly on `main` using small atomic Conventional Commits in English (`feat(auth): ...`, `fix(sync): ...`, `docs(arch): ...`) — do not create new feature branches unless explicitly requested.
- **Strict Authorization Gates:** **NEVER** run `git push`, `git push --force`, create release tags, or publish releases without explicit maintainer authorization.

---

## 6. Mandatory Verification Commands (Stage 01+)

Before moving any Stage 01+ implementation card to `REVISÃO (BACK END)` or `REVISÃO (FRONT END)`, run and report real output from:

```bash
cargo fmt --all -- --check
cargo check --locked --workspace --all-targets
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
cargo audit
cargo deny --locked check
```

*(When touching `crates/desktop` / UI / windowing, also run Wayland and X11/XWayland smoke checks and verify reactive zero-idle repaint behavior.)*

---

## 7. Key Reference Documents

- Technical Research & REA Evidence: [docs/research/TECHNICAL_RESEARCH.md](docs/research/TECHNICAL_RESEARCH.md)
- Google Drive API v3 Feasibility: [docs/research/GOOGLE_API_FEASIBILITY.md](docs/research/GOOGLE_API_FEASIBILITY.md)
- Functional Parity Matrix (66 capabilities): [docs/audits/FUNCTIONAL_PARITY.md](docs/audits/FUNCTIONAL_PARITY.md)
- Traceability Matrix (Requirements <-> Trello <-> Tests): [docs/audits/TRACEABILITY_MATRIX.md](docs/audits/TRACEABILITY_MATRIX.md)
- Software Architecture (11-crate workspace): [docs/architecture/ARCHITECTURE.md](docs/architecture/ARCHITECTURE.md)
- Tech Stack Validation: [docs/architecture/TECH_STACK.md](docs/architecture/TECH_STACK.md)
- Security Threat Model (STRIDE): [docs/security/THREAT_MODEL.md](docs/security/THREAT_MODEL.md)
- Performance Baseline & Protocol: [docs/audits/PERFORMANCE_BASELINE.md](docs/audits/PERFORMANCE_BASELINE.md)
- Testing Strategy (16 mandatory scenarios): [docs/TEST_STRATEGY.md](docs/TEST_STRATEGY.md)
- Implementation Roadmap (Stages 00–10): [docs/ROADMAP.md](docs/ROADMAP.md)
- Session Continuity State (local, gitignored in Stage 01): [HANDOFF.md](HANDOFF.md)
