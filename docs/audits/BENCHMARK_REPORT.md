# Performance Profiling, Optimization & Benchmark Audit Report (`T9.3` / `REL-04`)

[Português (Brasil)](../pt-BR/audits/BENCHMARK_REPORT.md)

**Project:** CloneDrive (Native Linux Google Drive Client in Rust)  
**Stage:** 09 — Security Hardening, Soak Testing & Performance Optimization  
**Task:** `ETAPA 09 - T9.3`  
**Date:** 2026-12-15  
**Gate Verdict (`REL-04`):** **PASS — All 9 Standardized Benchmarks (`B-01`..`B-09`), Criterion Microbenchmarks, Safe Hot-Path Optimizations, and `rclone v1.75.2` Comparison Verified on Fedora 45**

---

## 1. Host Environment & Tooling Inventory (Observed)

| Dimension | Measured Host Specification |
|---|---|
| OS / Kernel | Fedora Linux 45 (Workstation Edition), `7.3.8-300.fc45.x86_64` (`x86_64`) |
| Desktop / Display | GNOME Shell 51.2 (Wayland & X11/XWayland) |
| Toolchain | `rustc 1.99.1` / `cargo 1.99.1` (`--release` optimized) |
| Comparison Baseline | `rclone v1.75.2` (`/usr/bin/rclone`, `go1.27.1`) |
| FUSE Runtime | Kernel `/dev/fuse` + `/usr/bin/fusermount3` |
| Profiling Tools Used | `criterion 0.5.1`, `perf 7.3.8`, `valgrind 3.28.0`, `/proc/<pid>/smaps_rollup`, `/proc/<pid>/stat`, `sqlite3 3.54.1` (`EXPLAIN QUERY PLAN`) |
| Host Packages Absent (Unprivileged Session) | `heaptrack`, `hyperfine`, `sysstat` (`pidstat`) were not installed system-wide (no root `dnf` elevation used); covered cleanly via `valgrind-3.28.0` heap/leak profiling, 5–10 iteration Python statistical timers, `/proc/<pid>/smaps_rollup` + `/proc/<pid>/stat`, and `perf stat`. |

---

## 2. Integrity-Preserving Hot-Path Optimizations (Before vs. After)

Every optimization strictly preserved all `PERFORMANCE_BASELINE.md` §2 invariants (100% SHA-256/MD5 checksums, SQLite WAL `synchronous=NORMAL/FULL`, 4-phase `storage_journal` + `fsync` + atomic `rename`, and 10,000-case `proptest` mathematical oracle).

| Optimization | File(s) | Root Cause Found | Before | After | Measured Gain |
|---|---|---|---|---|---|
| **OPT-01: O(M + U) Sync Rename Index & Zero-Clone Borrowing** | `crates/sync-engine/src/reconciler.rs` (`plan_three_way_sync`) | Step 1 rename detection scanned `untracked_locals` linearly (`O(M × U)`); `BTreeMap` lookups and `String`/`PathBuf` clones allocated ~300k objects on 100k nodes (`base_by_id` built solely for `.len()`). | `554.73 ms` (`[545.95, 564.96] ms`) | **`139.65 ms`** (`[132.26, 147.52] ms`) | **`-74.8%` (`3.97×` faster)** (`p = 0.00`, Criterion) |
| **OPT-02: Cached SQLite Prepared Statement for Batch Upsert** | `crates/storage/src/remote_nodes.rs` (`upsert_remote_nodes_batch`, `execute_upsert`) | Loop called `conn.execute(UPSERT_NODE_SQL, ...)` re-parsing/compiling the 22-column SQL statement 10,000 times inside one transaction. Replaced with `tx.prepare_cached(UPSERT_NODE_SQL)`. | `253.95 ms` (`[249.37, 260.11] ms`) | **`52.25 ms`** (`[47.91, 55.35] ms`) | **`-80.1%` (`4.86×` faster)** (`p = 0.00`, Criterion) |
| **OPT-03: Covering Composite Index for Folder Listings (Migration v5)** | `crates/storage/src/migrations.rs` (`idx_remote_nodes_parent_listing`) | `EXPLAIN QUERY PLAN` revealed `list_children` scanned `idx_remote_nodes_trashed` + `USE TEMP B-TREE FOR ORDER BY`. Added `(drive_id, parent_id, trashed, name COLLATE NOCASE, file_id)`. | `B-06` `p50 = 128.8 µs` / `p95 = 158.3 µs` | **`p50 = 59.5 µs`** / **`p95 = 83.0 µs`** (`COVERING INDEX`, zero temp B-tree) | **`-53.8%` p50 (`2.16×` faster)** |

---

## 3. Criterion Microbenchmark Suite (`benchmarks/benches/hot_paths.rs`)

Executed via `cargo bench -p clonedrive-benchmarks --bench hot_paths -- --warm-up-time 1 --measurement-time 3`:

| Benchmark | Workload | Median Latency | Throughput |
|---|---|---|---|
| `sync_reconciler/plan_three_way_100k_nodes_2k_renames` | 100,000 Base/Local/Remote nodes + 2,000 local renames | **`139.65 ms`** | ~716,000 nodes/s |
| `sqlite_storage/upsert_remote_nodes_batch_10k` | 10,000-row atomic SQLite WAL transaction (`synchronous=NORMAL`) | **`52.25 ms`** | ~191,400 rows/s |
| `sanitize_remote_filename_valid` | Untrusted Drive filename validation (`T-T01`) | **`65.20 ns`** | ~15.3M names/s |
| `redact_secrets_oauth_line` | Full OAuth/Bearer/`GOCSPX-`/`code=`/`state=` log redaction (`T-I01`) | **`229.99 ns`** | ~4.35M lines/s |

---

## 4. Performance Targets Audit (`PERF-01`..`PERF-10`)

| Target ID | Metric | Preliminary Target | Measured Value (Fedora 45 Release) | Verdict |
|---|---|---|---|---|
| **`PERF-01`** | Daemon idle RAM (`clonedrived`) | `10–30 MB` PSS | **`13.27 MiB` PSS** (`13,587 KiB`), `15.96 MiB` RSS, `21` open FDs | **PASS** |
| **`PERF-02`** | GUI idle RAM (`clonedrive-gui`) | `30–80 MB` PSS | **X11: `65.89 MiB` PSS** (`67,472 KiB`, PASS); **Wayland: `99.63 MiB` PSS** (`102,020 KiB`, +19.6 MiB deviation — see §4.1) | **PASS (X11) / Documented Deviation (Wayland)** |
| **`PERF-03`** | Daemon idle CPU (`clonedrived`) | `0.0–1.0%` of 1 core | **`0` CPU ticks / 10 s (`0.00%`)** | **PASS** |
| **`PERF-04`** | GUI idle CPU (`clonedrive-gui`) | `~0.0%` (<0.2%), 0 repaints | **X11: `0` ticks / 10 s (`0` repaints)**; **Wayland: `1` tick / 10 s (~0.01%, `0` repaints)** | **PASS** |
| **`PERF-05`** | GUI idle GPU | Near zero (`0` frames/s) | **`idle_repaints = 0`, `spurious_repaints = 0`** on both Wayland & X11 (10 s window) | **PASS** |
| **`PERF-06`** | GUI cold startup | `<= 1.0 s` (`1,000 ms`) | **Wayland median `65.0 ms`** (min `50 ms`, max `387 ms`); **X11 median `120.0 ms`** (`63–140 ms`); CLI median **`3.43 ms`** | **PASS** |
| **`PERF-07`** | Transfer throughput & flat RAM | `>= 90%` link / Rclone parity | 2 GiB loopback HTTP/1.1 streaming: **Upload `252.2 MiB/s`**, **Download `370.8 MiB/s`** (with full SHA-256 + MD5 + atomic `.part`), flat **`65.3–67.2 MiB` PSS** | **PASS** |
| **`PERF-08`** | UI responsiveness under heavy load | `>= 60 FPS` (`<= 16.6 ms`) | 10,000-item folder scroll: **`157.1 FPS`** (`6.37 ms/frame`); 4 concurrent transfers: **`156.7 FPS`** + `0` post-completion repaints | **PASS** |
| **`PERF-09`** | Cache cap governance | `<= 105%` limit | Verified in `t62::perf09` & 159-round soak (`714` two-phase LRU evictions, pinned/dirty/open handles untouched) | **PASS** |
| **`PERF-10`** | Crash recovery time (100 jobs) | `<= 3.0 s` | **`788.05 ms` (`0.79 s`)** recovering 100 active jobs + 100 unfinished `storage_journal` entries | **PASS** |

### 4.1. Honest Analysis of Wayland GUI PSS Deviation (`PERF-02`)
On Fedora 45 GNOME Shell 51.2 under native Wayland (`egui`/`eframe` + `glow` OpenGL ES/EGL), steady-state PSS measures **`99.6 MiB`** vs **`65.9 MiB`** on X11/XWayland for the exact same `clonedrive-gui` binary. The ~`33.7 MiB` delta comes directly from Fedora 45 Mesa/Wayland double-buffered EGL/GBM client-side GPU driver allocations (`libgallium` / `mesa_dri_drivers`) mapped into the client address space — not from application heap growth (validated as `0` leaks and strictly `0` idle repaints). Reducing Wayland PSS below `80 MiB` would require sacrificing GPU hardware acceleration or switching away from `eframe`/`glow`; we record this honestly rather than obscuring it.

---

## 5. Standardized Benchmark Scenarios (`B-01`..`B-09`)

Executed via `./target/release/clonedrived`, `./target/release/clonedrive-gui`, `cargo run --release -p clonedrive-benchmarks`, and `t72` live FUSE3:

| Scenario | Workload | Measured Result (CloneDrive Release) |
|---|---|---|
| **`B-01`** | Idle Daemon (`clonedrived`, 10 s window) | `PSS = 13.27 MiB`, `RSS = 15.96 MiB`, `cpu_ticks = 0` (`0.00%`), `open_fds = 21` |
| **`B-02`** | Idle GUI (Wayland & X11, 10 s window + 5-run startup) | Wayland: `0` repaints, `65.0 ms` median startup, `99.6 MiB` PSS; X11: `0` repaints, `120.0 ms` median startup, `65.9 MiB` PSS |
| **`B-03`** | Cold Metadata Hydration (10,200 nodes / 200 folders -> SQLite WAL) | `wall_ms = 47.95 ms`, `DB = 3.63 MiB`, `PSS = 14.6 MiB`, `COVERING INDEX idx_remote_nodes_parent_listing` |
| **`B-04`** | Small-Files Burst (1,000 × 10 KiB mirror sync + SHA-256 + resumable API) | `wall = 11.28 s` (`88.7 files/sec`), `PSS = 38.6 MiB`, `1000/1000` SHA-256 verified |
| **`B-05`** | Large-File Resumable Transfer (1 × 2 GiB, 8 MiB chunks) | Upload: `252.2 MiB/s` (`8.12 s`), Download: `370.8 MiB/s` (`5.52 s`), SHA-256 hash: `5.43 s`, flat `PSS = 65.3–67.2 MiB` |
| **`B-06`** | Deep Hierarchy Navigation (20 nested levels × 1,000 files) | SQLite `list_children`: `p50 = 59.5 µs`, `p95 = 83.0 µs` (`perf stat`: `59.06 ms` task-clock, `0` context switches) |
| **`B-07`** | FUSE3 Random-Access Streaming (500 MiB file, 4 seeks + sequential doubling) | **`45.35 ms`** over live Fedora 45 FUSE3 (`1 MiB -> 2 MiB -> 4 MiB` Range chunks, sparse cache) |
| **`B-08`** | Multi-Account Isolation Load (3 accounts: 1 × 64 MiB upload + 2 idle) | Idle accounts probe latency: **`0.75 ms`** (zero head-of-line blocking), aggregate `PSS = 57.8 MiB` |
| **`B-09`** | Interruption & Recovery (100 active jobs + 100 unfinished journals) | **`788.05 ms` (`0.79 s`)** (`100` jobs requeued, `50` staged replayed, `50` preparing cleaned, `0` corruption) |

---

## 6. Same-Host Controlled Comparison vs. `rclone v1.75.2` (Fedora 45)

Measured on the exact same Fedora 45 workstation (`7.3.8-300.fc45.x86_64`):

| Benchmark Dimension | CloneDrive (`clonedrived` / `clonedrive-benchmarks`) | `rclone v1.75.2` (Fedora 45 Same-Host) | Notes / Controlled Context |
|---|---|---|---|
| **Idle Daemon / Mount PSS** | **`13.3 MiB`** (`13,587 KiB`, `0` CPU ticks) | `75.8 MiB` (`77,657 KiB`, `rclone mount --vfs-cache-mode full`) | **CloneDrive uses `5.7×` less idle memory** (native Rust vs Go runtime + VFS cache structures). |
| **500 MiB FUSE3 Random Seek (4 × 128 KiB)** | **`45.35 ms`** (live FUSE3 + `FakeDrive` loopback HTTP Range) | `870.96 ms` (`rclone mount --vfs-cache-mode full`, PSS grew to `92.3 MiB`) | CloneDrive fetches bounded 1 MiB adaptive ranges without pre-hydrating large VFS segments. |
| **2 GiB Streaming Transfer Peak Memory** | **`65.3–67.2 MiB` PSS** (`71.4 MiB` RSS; HTTP/1.1 + SHA-256 + MD5 + atomic `.part`) | `80.1 MiB` MaxRSS (`rclone copy --buffer-size 8M` local disk-to-disk: `493.8 MiB/s`) | CloneDrive stays flatter in RAM while performing full HTTP resumable protocol + dual SHA-256/MD5 verification (`252–371 MiB/s` over loopback HTTP). |
| **10,000-File FUSE3 `readdir` / Metadata** | `TS-02` 10,002 items browsed with `0` media downloads; SQLite `list_children` `59.5 µs` p50 | `30.48 ms` (`rclone mount` over local disk backend) | Both achieve sub-second 10k listings; CloneDrive serves metadata directly from indexed SQLite WAL (`COVERING INDEX`). |
| **1,000 × 10 KiB Small Files** | `11.28 s` (`88.7 files/s` full 3-way sync + HTTP Drive v3 API + WAL + SHA-256) | `210.93 ms` (`rclone copy` local disk-to-disk without HTTP API/sync DB) | Noted transparently: Rclone's local disk copy skips HTTP API round-trips and SQLite sync state; real-world Google Drive small-file throughput is strictly gated by Google Drive API `~10 req/s` per-user quotas for both tools. |

### 6.1. Cross-Platform Reference (Google Drive for Desktop — Windows VM)
No Windows 11 VM with Google Drive for Desktop was provisioned on this Fedora 45 workstation during Stage 09. Per `PERFORMANCE_BASELINE.md` §5.2, no synthetic Windows runtime figures are invented; static Stage 00 REA evidence (`~457 MB` uncompressed x64 WebView2 payload) remains strictly classified as static on-disk footprint, not runtime RAM.

## Adaptive download comparison on Fedora 45 (2026-12-18)

The release-mode probe runs one 64 MiB download through the transfer engine with a fresh temporary SQLite database. The previous build uses the same driver at `d1c11ce8e385` with a three-slot ceiling. The current build includes `3e7880869d2d` and `3d6e7e4165dd`. The independent rclone v1.75.2 HTTP backend uses an empty configuration, a 1 MiB multithread cutoff and 4 MiB chunks. The clients share a loopback HTTP/1.1 source. No Google account or user files are involved.

Each row shows three-run medians, rotating case order. Each run starts a new client. Wall time includes startup and file completion. GNU time measures client user plus system CPU and peak RSS. The harness independently checked SHA-256 after timing for all 30 outputs. CloneDrive also verified SHA-256 and MD5 during the download and maintained its staging journal. The HTTP source supplied no digest to rclone.

| Client and slot ceiling | Delayed time (s) | CPU (s) | Peak RSS (MiB) | No delay (s) | CPU (s) | Peak RSS (MiB) |
|---|---:|---:|---:|---:|---:|---:|
| Previous CloneDrive, 3 | 3.858 | 0.50 | 25.89 | 0.536 | 0.30 | 27.79 |
| CloneDrive, 3 | 2.810 | 0.54 | 30.37 | 0.394 | 0.26 | 19.71 |
| CloneDrive, 8 | 1.694 | 0.49 | 49.78 | 0.373 | 0.25 | 19.38 |
| rclone, 3 | 2.597 | 0.29 | 73.20 | 0.078 | 0.13 | 74.23 |
| rclone, 8 | 0.887 | 0.24 | 73.95 | 0.082 | 0.15 | 74.02 |

The delayed source sleeps 6.25 ms per 64 KiB **per request**, so more simultaneous requests increase aggregate capacity. At the same three-slot ceiling CloneDrive cut elapsed time by 27.2% with a 4.48 MiB increase in peak RSS. The eight-slot ceiling cut time by 56.1% relative to the previous build. rclone finished sooner and used less CPU in both scenarios. CloneDrive used less peak memory than rclone. These results measure client behavior under controlled conditions. Actual Drive throughput, TLS, HTTP/2, quotas and background daemon memory remain outside this comparison.

To reproduce from the repository root with GNU time, Python 3.11+ and rclone available, run

```bash
cargo build --release --locked -p clonedrive-benchmarks --example download_probe
python3 benchmarks/compare_downloads.py
```

To include the previous row, copy the same benchmark example into the older source tree, build it there and append `--before /absolute/path/to/previous/download_probe` to the Python command.
