use std::fs;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// Diagnostic audit modes executed for Stage 01 empirical verification (`LNX-01`, `PERF-02/04/05/06`, `H-03`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AuditMode {
    /// Normal interactive desktop execution.
    None,
    /// Settles for 1s, then observes exact frame repaints over `idle_secs` without polling,
    /// prints JSON telemetry, and closes cleanly.
    Idle { idle_secs: u64 },
    /// Drives `frames` scroll/layout frames over the 1,000-row virtualized list to benchmark
    /// CPU and frame times with/without `accesskit` (`H-03`), prints JSON telemetry, and exits.
    ScrollStress { frames: u64 },
    /// Loads a 10,000-item folder (`TS-02`, `TS-04`) into the real Cloud File Manager view and
    /// drives `frames` virtualized scroll frames to measure real frame rate and RAM (`PERF-08`).
    Files10kBench { frames: u64 },
    /// Drives `frames` of 4 concurrently active transfers updating progress in the Transfers view
    /// (`PERF-08`), then observes post-completion idle repaints (`0` expected) before closing.
    Transfers4Bench { frames: u64 },
}

/// Snapshot of Linux `/proc/self/smaps_rollup` and `/proc/self/stat` metrics.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct ProcessMetrics {
    pub(crate) rss_kib: u64,
    pub(crate) pss_kib: u64,
    pub(crate) cpu_ticks_total: u64,
}

/// Reads current process RSS/PSS (KiB) and CPU ticks (`utime + stime`) from Linux `/proc/self`.
pub(crate) fn sample_process_metrics() -> ProcessMetrics {
    let mut metrics = ProcessMetrics::default();

    if let Ok(smaps) = fs::read_to_string("/proc/self/smaps_rollup") {
        for line in smaps.lines() {
            if let Some(rest) = line.strip_prefix("Rss:") {
                metrics.rss_kib = parse_kib(rest);
            } else if let Some(rest) = line.strip_prefix("Pss:") {
                metrics.pss_kib = parse_kib(rest);
            }
        }
    }

    if let Ok(stat) = fs::read_to_string("/proc/self/stat")
        && let Some((_, tail)) = stat.rsplit_once(')')
    {
        let fields: Vec<&str> = tail.split_whitespace().collect();
        // After ')': field 0 is state (field #3), utime is #14 -> index 11, stime is #15 -> index 12.
        if fields.len() > 12 {
            let utime = fields[11].parse::<u64>().unwrap_or(0);
            let stime = fields[12].parse::<u64>().unwrap_or(0);
            metrics.cpu_ticks_total = utime.saturating_add(stime);
        }
    }

    metrics
}

fn parse_kib(raw: &str) -> u64 {
    raw.split_whitespace()
        .next()
        .and_then(|num| num.parse::<u64>().ok())
        .unwrap_or(0)
}

/// Spawns a passive observer thread for [`AuditMode::Idle`].
///
/// The observer NEVER calls `ctx.request_repaint()` during the idle observation window,
/// guaranteeing an uncontaminated count of spurious repaints.
pub(crate) fn spawn_idle_audit_observer(
    ctx: egui::Context,
    frame_counter: Arc<AtomicU64>,
    input_frame_counter: Arc<AtomicU64>,
    cold_startup_ms: Arc<AtomicU64>,
    idle_secs: u64,
    backend_label: String,
) {
    let accesskit_enabled = cfg!(feature = "accesskit");
    std::thread::spawn(move || {
        // Allow initial frame + D-Bus status handshake to settle cleanly.
        std::thread::sleep(Duration::from_millis(1200));
        let frames_before = frame_counter.load(Ordering::SeqCst);
        let input_frames_before = input_frame_counter.load(Ordering::SeqCst);
        let metrics_before = sample_process_metrics();
        let wall_start = Instant::now();

        std::thread::sleep(Duration::from_secs(idle_secs));

        let wall_ms = wall_start.elapsed().as_millis();
        let frames_after = frame_counter.load(Ordering::SeqCst);
        let input_frames_after = input_frame_counter.load(Ordering::SeqCst);
        let metrics_after = sample_process_metrics();

        let idle_repaints = frames_after.saturating_sub(frames_before);
        let input_driven_frames = input_frames_after.saturating_sub(input_frames_before);
        let spurious_repaints = idle_repaints.saturating_sub(input_driven_frames);
        let cpu_ticks_delta = metrics_after
            .cpu_ticks_total
            .saturating_sub(metrics_before.cpu_ticks_total);
        let startup_ms = cold_startup_ms.load(Ordering::SeqCst);

        println!(
            "{{\"audit\":\"idle\",\"backend\":\"{backend_label}\",\"accesskit\":{accesskit_enabled},\"cold_startup_ms\":{startup_ms},\"idle_window_ms\":{wall_ms},\"frames_before\":{frames_before},\"frames_after\":{frames_after},\"idle_repaints\":{idle_repaints},\"input_driven_frames\":{input_driven_frames},\"spurious_repaints\":{spurious_repaints},\"cpu_ticks_delta\":{cpu_ticks_delta},\"rss_kib\":{},\"pss_kib\":{}}}",
            metrics_after.rss_kib, metrics_after.pss_kib
        );

        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        ctx.request_repaint();
    });
}

/// Spawns a passive observer after `--audit-transfers-4` finishes its active frames, verifying
/// that once all 4 transfers complete, the GUI returns to `0` spurious repaints (`T4.3`, `PERF-08`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn spawn_transfers_post_idle_observer(
    ctx: egui::Context,
    frame_counter: Arc<AtomicU64>,
    input_frame_counter: Arc<AtomicU64>,
    cold_startup_ms: Arc<AtomicU64>,
    backend_label: String,
    active_frames: u64,
    active_wall_ms: u128,
    active_fps: f64,
    active_cpu_ticks: u64,
) {
    let accesskit_enabled = cfg!(feature = "accesskit");
    std::thread::spawn(move || {
        // Wait 300ms for the final completed frame to settle, then observe 1500ms with ZERO repaint requests.
        std::thread::sleep(Duration::from_millis(300));
        let frames_before = frame_counter.load(Ordering::SeqCst);
        let input_before = input_frame_counter.load(Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(1500));
        let frames_after = frame_counter.load(Ordering::SeqCst);
        let input_after = input_frame_counter.load(Ordering::SeqCst);
        let metrics_after = sample_process_metrics();
        let post_idle_repaints = frames_after.saturating_sub(frames_before);
        let post_input_frames = input_after.saturating_sub(input_before);
        let post_spurious_repaints = post_idle_repaints.saturating_sub(post_input_frames);
        let startup_ms = cold_startup_ms.load(Ordering::SeqCst);

        println!(
            "{{\"audit\":\"transfers_4_bench\",\"backend\":\"{backend_label}\",\"accesskit\":{accesskit_enabled},\"cold_startup_ms\":{startup_ms},\"frames\":{active_frames},\"wall_ms\":{active_wall_ms},\"fps\":{active_fps:.1},\"cpu_ticks_delta\":{active_cpu_ticks},\"post_completion_idle_ms\":1500,\"post_completion_spurious_repaints\":{post_spurious_repaints},\"rss_kib\":{},\"pss_kib\":{}}}",
            metrics_after.rss_kib, metrics_after.pss_kib
        );

        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        ctx.request_repaint();
    });
}
