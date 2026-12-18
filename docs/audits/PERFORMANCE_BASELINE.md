# Performance Baseline, Targets & Benchmarking Protocol

[Português (Brasil)](../pt-BR/audits/PERFORMANCE_BASELINE.md)

**Stage:** 00 — Research & Planning  
**Date:** 2026-12-08  
**Status:** Pre-Implementation Protocol (No Application Benchmarks Executed Yet)

> **Integrity Notice:** Because Stage 00 precedes product implementation, **no application runtime metrics have been measured yet**. All numbers in Section 3 are **preliminary engineering targets (hypotheses)** to be experimentally validated, refined, or challenged starting in Stage 01 and audited formally in Stage 09. No benchmark results have been invented.

---

## 1. Reference Hardware & OS Environment (Measured Locally)

All Fedora baseline measurements and regression runs will record exact host characteristics. Observed reference workstation on 2026-12-08:

| Dimension | Measured Host Specification |
|---|---|
| Distribution | Fedora Linux 45 (Workstation Edition) |
| Kernel | `7.3.7-300.fc45.x86_64` (`x86_64`) |
| Desktop & Display | GNOME Shell 51.1 on Wayland (`XDG_SESSION_TYPE=wayland`) |
| CPU | 13th Gen Intel Core i5-13420H (12 logical CPUs) |
| Memory | 15 GiB RAM + 23 GiB Swap |
| Storage | Btrfs on LUKS-encrypted NVMe (`/home`) |
| Rust Toolchain | `rustc 1.99.1` / `cargo 1.99.1` |
| Comparison Baseline Tool | `rclone v1.75.2` (`/usr/bin/rclone`) |
| FUSE Runtime | Kernel `/dev/fuse` + `/usr/bin/fusermount3` |

### 1.1. Profiling Tooling Readiness Audit (Observed)

| Tool | Purpose | Host Status (2026-12-08) | Action Required |
|---|---|---|---|
| `perf` | CPU flamegraphs, syscall & context-switch profiling | **Installed** (`/usr/bin/perf`) | Ready |
| `valgrind` | Memory leak / Massif heap profiling | **Installed** (`/usr/bin/valgrind`) | Ready |
| `sqlite3` | Query plan (`EXPLAIN QUERY PLAN`), WAL inspection | **Installed** (`/usr/bin/sqlite3`) | Ready |
| `systemd-analyze` | Service startup & resource accounting | **Installed** (`/usr/bin/systemd-analyze`) | Ready |
| `heaptrack` | Low-overhead allocation & peak RSS attribution | **Missing** | Install via `dnf install heaptrack` prior to Stage 09 |
| `hyperfine` | Statistical CLI/GUI cold-start benchmarking | **Missing** | Install via `dnf install hyperfine` or `cargo install hyperfine` |
| `pidstat` (`sysstat`) | Per-process CPU, RSS, disk I/O time-series | **Missing** | Install via `dnf install sysstat` |
| `Criterion` (`criterion.rs`) | Microbenchmarks (reconciler, chunker, SQLite, sanitizer) | **Cargo dev-dependency** | Add to workspace in Stage 01 |

---

## 2. Integrity-Over-Performance Invariants (Non-Negotiable)

Performance optimizations MUST NEVER violate the following data-safety invariants:

1. **Never skip checksum verification** on uploaded or downloaded binary files to save CPU.
2. **Never disable SQLite durability** (`PRAGMA synchronous = OFF` is forbidden; WAL mode with `synchronous = NORMAL` or `FULL` on critical intent commits is mandatory).
3. **Never mark a local write or download committed** before `fsync` + atomic `rename` into place.
4. **Never rely solely on file `mtime`** to skip conflict detection when size, inode, or `headRevisionId` diverges.
5. **Never spawn unbounded worker tasks or buffer entire large files in RAM** — all transfers MUST stream in fixed, bounded chunks (e.g., 8 MiB upload buffers, 256 KiB–4 MiB streaming I/O buffers).

---

## 3. Preliminary Performance Targets (Hypotheses to Validate)

| ID | Metric | Preliminary Target | Exact Measurement Method | Validation Stage |
|---|---|---|---|---|
| `PERF-01` | **Daemon RAM (idle, 1 account, 10k indexed files)** | `10–30 MB` PSS / RSS | `/proc/<pid>/smaps_rollup` (`Pss:` and `Rss:`) after 5 min idle post-sync | Stage 05, 09 |
| `PERF-02` | **GUI RAM (open, idle, browsing 1k folder)** | `30–80 MB` PSS / RSS | `/proc/<pid>/smaps_rollup` (including Wayland/Vulkan or GL buffers) | Stage 03, 09 |
| `PERF-03` | **Daemon CPU (idle)** | `0.0–1.0%` of 1 core | `pidstat -p <pid> 1 300` (5-minute rolling average) | Stage 05, 09 |
| `PERF-04` | **GUI CPU (idle, window visible)** | `~0.0%` (<0.2%) | `pidstat` + `egui` frame-repaint counter proving zero spurious repaints | Stage 01, 03, 09 |
| `PERF-05` | **GUI GPU (idle)** | Near zero (0 frames/sec submitted) | Wayland compositor / `egui` repaint telemetry confirming reactive sleep | Stage 01, 03, 09 |
| `PERF-06` | **GUI Cold Startup Time** | `<= 1.0 s` to first interactive frame | `hyperfine` + `tracing` timestamp from `main()` to first `eframe::App::update` paint | Stage 01, 03, 09 |
| `PERF-07` | **Transfer Throughput Overhead** | `>= 90%` of raw `curl`/`rclone` link speed (within API limits) | Controlled 1 GiB single-file upload/download timing & CPU utilization | Stage 04, 09 |
| `PERF-08` | **UI Responsiveness Under Heavy Sync** | `>= 60 FPS` (<=16.6 ms frame time) | `egui` frame-time histogram (p50/p95/p99) during 4 concurrent transfers | Stage 03, 04, 09 |
| `PERF-09` | **Cache Footprint Governance** | Hard-capped within `<= 105%` of user-configured limit | Eviction soak test verifying unpinned blobs never exceed configured ceiling | Stage 06, 09 |
| `PERF-10` | **Crash Recovery Time (100 queued jobs)** | `<= 3.0 s` from daemon restart to queue resumption | Automated `SIGKILL` + `recover_storage_state()` wall-clock timing | Stage 04–06, 09 |

---

## 4. Standardized Benchmark Scenarios

Every benchmark MUST run with a fixed synthetic dataset generator (`scripts/bench-gen.rs` or Python helper in `benchmarks/`), pinned config, cold vs. warm runs (minimum 5 iterations where applicable), and captured raw logs under `benchmarks/results/` (gitignored except curated audit summaries).

| Scenario ID | Workload Description | Primary Metrics Recorded |
|---|---|---|
| **B-01: Idle Daemon** | 1 account, 10,000 indexed files, FUSE mounted, zero filesystem activity for 5 min | RSS, PSS, CPU%, wakeups/sec (`perf stat`), open FDs |
| **B-02: Idle GUI** | GUI open to "My Drive" (1,000 items), untouched for 2 min on Wayland & X11 | RSS, PSS, CPU%, repaint count (must equal 0 after initial settle) |
| **B-03: Cold Metadata Hydration** | Initial full catalog fetch of 10,000 files across 200 folders into SQLite | Wall time, API calls, peak RSS, SQLite DB size on disk |
| **B-04: Small-Files Burst** | Create & sync 1,000 × 10 KiB files in a mirrored folder | Wall time, API call efficiency, peak RSS, CPU%, error/retry count |
| **B-05: Large-File Resumable Transfer** | Upload and download 1 × 2 GiB incompressible binary file (8 MiB chunks) | Throughput (MB/s), peak RSS (must stay flat, not proportional to file size!), SHA-256 verification time |
| **B-06: Deep Hierarchy Navigation** | 20 nested directory levels × 1,000 files browsed via FUSE and GUI | FUSE `lookup`/`readdir` p50/p95 latency, SQLite query time |
| **B-07: FUSE Random-Access Streaming** | Sequential + random 4 KiB / 128 KiB reads on a 500 MiB media file over FUSE | Time-to-first-byte, seek latency, sparse cache disk usage, HTTP Range efficiency |
| **B-08: Multi-Account Isolation Load** | 3 accounts active concurrently (1 heavy transfer, 2 idle) | Aggregate RSS/PSS, zero head-of-line blocking between accounts |
| **B-09: Interruption & Recovery** | `SIGKILL` daemon at 50% of 2 GiB upload + 200 pending small-file sync ops | Recovery time, bytes re-transmitted (should resume from last 8 MiB chunk), zero corrupted files |

---

## 5. Comparative Benchmark Protocol (Rclone & Google Drive for Desktop)

### 5.1. Rclone Comparison (Same-Host, Controlled Linux Comparison)
Because `rclone v1.75.2` runs natively on the exact same Fedora 45 workstation, direct apples-to-apples comparisons are feasible for:
- `rclone mount --vfs-cache-mode full` vs. our FUSE3 daemon (idle RSS/PSS, cold directory listing latency, 500 MiB media seek latency, write-back sync time).
- `rclone copy` / `rclone bisync` vs. our Transfer/Sync engine (1,000 small files, 2 GiB single file, peak RSS, CPU time).
- Both tools MUST use equivalent chunk sizes (8 MiB), equivalent concurrency caps, identical synthetic test accounts/folders, and separate runs spaced to avoid shared quota throttling.

### 5.2. Google Drive for Desktop Comparison (Cross-OS Reference Only)
Because Google Drive for Desktop does not exist on Linux, any comparison MUST run inside a controlled Windows 11 VM with explicit documentation of non-equivalent environmental variables:
- Windows NTFS + Dokan/CFAPI vs. Linux Btrfs + FUSE3.
- Windows WebView2 UI stack (`~457 MB` uncompressed on-disk x64 payload observed statically in `GoogleDriveSetup.exe` v134.0.1.0 — **note: installer size and WebView2 presence do NOT establish runtime RAM/CPU usage, which remains unobserved until measured in a live VM**) vs. native Rust `egui`/`eframe`.
- VM virtualization overhead on disk I/O and memory accounting.
- Results from Windows VM runs will be reported in a separate "Cross-Platform Behavioral Reference" section and NEVER presented as controlled single-variable Linux benchmarks.

---

## 6. Continuous Performance Guardrails (CI & Stage Gates)

1. **Microbenchmark Suite (`Criterion`):** Added in Stage 01/05 for hot paths (3-way sync reconciler diff on 100k nodes, path sanitizer, SQLite batch upsert, chunk ring-buffer).
2. **Memory Budget Smoke Check:** Every release candidate executes a scripted idle-memory check measuring daemon `Pss` and GUI `Pss`, flagging regressions >15% over previous milestone baselines.
3. **Reactive UI Audit:** Debug build instrumentation logs any frame repaint occurring without a user input event or explicit D-Bus state change, catching accidental continuous-repaint regressions immediately.
