use crate::components::{status_badge, surface_card};
use crate::dbus_bridge::{DaemonCommand, DaemonSnapshot, DbusBridge};
use crate::icons::{IconKind, paint_icon};
use crate::theme::{Palette, Radius, Spacing};
use clonedrive_core::{Language, TextKey, t};
use clonedrive_ipc::{TransferJobDto, TransferQueueSummaryDto};
use egui::{CornerRadius, Frame, Margin, ProgressBar, RichText, Stroke, Ui};

/// Tabs in the Stage 04 Transfers view (`T4.3`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum TransfersTab {
    #[default]
    Active,
    Queued,
    Completed,
    Failed,
}

/// Interactive UI state for the Transfers view.
#[derive(Debug, Clone)]
pub(crate) struct TransfersViewState {
    pub(crate) active_tab: TransfersTab,
    pub(crate) upload_limit_input: String,
    pub(crate) download_limit_input: String,
    pub(crate) limits_initialized: bool,
    /// Optional deterministic benchmark state used strictly by `--audit-transfers-4`.
    pub(crate) bench_snapshot: Option<(TransferQueueSummaryDto, Vec<TransferJobDto>)>,
}

impl TransfersViewState {
    pub(crate) fn new() -> Self {
        Self {
            active_tab: TransfersTab::Active,
            upload_limit_input: "0".to_owned(),
            download_limit_input: "0".to_owned(),
            limits_initialized: false,
            bench_snapshot: None,
        }
    }
}

/// Generates a deterministic 4-concurrent-transfer dataset for `--audit-transfers-4` (`PERF-08`).
pub(crate) fn build_four_concurrent_transfers_bench(
    frame: u64,
    total_frames: u64,
) -> (TransferQueueSummaryDto, Vec<TransferJobDto>) {
    let frac = if total_frames == 0 {
        1.0
    } else {
        (frame as f64 / total_frames as f64).clamp(0.0, 1.0)
    };
    let finished = frame >= total_frames;

    let specs = [
        (
            "job-bench-1",
            "upload",
            "quarterly-report-2026.pdf",
            240_000_000_u64,
            18_400_000_u64,
        ),
        (
            "job-bench-2",
            "download",
            "fedora-45-workstation.iso",
            2_147_483_648_u64,
            42_100_000_u64,
        ),
        (
            "job-bench-3",
            "upload",
            "design-assets-bundle.tar.zst",
            512_000_000_u64,
            24_800_000_u64,
        ),
        (
            "job-bench-4",
            "download",
            "telemetry-archive.parquet",
            320_000_000_u64,
            31_200_000_u64,
        ),
    ];

    let mut jobs = Vec::with_capacity(specs.len());
    let mut total_active = 0_u64;
    let mut transferred_active = 0_u64;
    let mut agg_speed = 0_u64;

    for (idx, (id, dir, name, size, speed)) in specs.into_iter().enumerate() {
        let local_frac = (frac * (1.0 - (idx as f64) * 0.08)).clamp(0.0, 1.0);
        let done_bytes = if finished {
            size
        } else {
            (size as f64 * local_frac) as u64
        };
        let state = if finished { "completed" } else { "active" };
        let live_speed = if finished { 0 } else { speed };
        if !finished {
            total_active = total_active.saturating_add(size);
            transferred_active = transferred_active.saturating_add(done_bytes);
            agg_speed = agg_speed.saturating_add(live_speed);
        }
        jobs.push(TransferJobDto {
            job_id: id.to_owned(),
            account_id: "bench-account".to_owned(),
            direction: dir.to_owned(),
            file_id: format!("file-{idx}"),
            name: name.to_owned(),
            local_path: format!("/home/user/Drive/{name}"),
            total_bytes: size,
            transferred_bytes: done_bytes,
            speed_bytes_per_sec: live_speed,
            priority: 30,
            state: state.to_owned(),
            attempt_count: 0,
            last_error: String::new(),
            created_at: 1_765_000_000,
            updated_at: 1_765_000_000,
        });
    }

    let summary = TransferQueueSummaryDto {
        active_count: if finished { 0 } else { 4 },
        queued_count: 0,
        paused_count: 0,
        completed_count: if finished { 4 } else { 0 },
        failed_count: 0,
        cancelled_count: 0,
        total_bytes_active: total_active,
        transferred_bytes_active: transferred_active,
        aggregate_speed_bytes_per_sec: agg_speed,
        upload_limit_kib_s: 0,
        download_limit_kib_s: 0,
        network_online: true,
    };

    (summary, jobs)
}

/// Renders the Stage 04 Transfers view (`XFER-05`, `XFER-06`, `PERF-08`).
#[allow(clippy::too_many_lines)]
pub(crate) fn render_transfers_view(
    ui: &mut Ui,
    palette: Palette,
    lang: Language,
    snapshot: &DaemonSnapshot,
    bridge: &DbusBridge,
    state: &mut TransfersViewState,
) {
    let (summary, jobs) = if let Some((ref bench_summary, ref bench_jobs)) = state.bench_snapshot {
        (bench_summary.clone(), bench_jobs.as_slice())
    } else {
        (
            snapshot.transfer_summary.clone(),
            snapshot.transfer_jobs.as_slice(),
        )
    };

    if !state.limits_initialized && (snapshot.connected || state.bench_snapshot.is_some()) {
        state.upload_limit_input = summary.upload_limit_kib_s.to_string();
        state.download_limit_input = summary.download_limit_kib_s.to_string();
        state.limits_initialized = true;
    }

    if snapshot.connected && !summary.network_online && state.bench_snapshot.is_none() {
        Frame::new()
            .fill(palette.paused.bg)
            .corner_radius(CornerRadius::same(Radius::SM))
            .inner_margin(Margin::symmetric(12, 8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(
                    RichText::new(t(lang, TextKey::TransfersNetworkOffline))
                        .strong()
                        .color(palette.paused.fg),
                );
            });
        ui.add_space(Spacing::MD);
    }

    // 1. Aggregate Progress & Telemetry Summary Card
    let agg_fraction = if summary.total_bytes_active > 0 {
        (summary.transferred_bytes_active as f32 / summary.total_bytes_active as f32)
            .clamp(0.0, 1.0)
    } else {
        0.0
    };

    surface_card(ui, palette, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_wrapped(|ui| {
            paint_icon(ui, IconKind::Transfers, 18.0, palette.accent);
            ui.label(
                RichText::new(t(lang, TextKey::NavTransfers))
                    .size(14.5)
                    .strong()
                    .color(palette.text_primary),
            );
            ui.add_space(Spacing::MD);
            if (summary.active_count > 0 || summary.queued_count > 0)
                && ui.button(t(lang, TextKey::TransfersPauseAll)).clicked()
            {
                bridge.send(DaemonCommand::PauseTransfers {
                    account_id: String::new(),
                    job_id: String::new(),
                });
            }
            if summary.paused_count > 0 && ui.button(t(lang, TextKey::TransfersResumeAll)).clicked()
            {
                bridge.send(DaemonCommand::ResumeTransfers {
                    account_id: String::new(),
                    job_id: String::new(),
                });
            }
        });
        // Keep the IDs of the controls below stable when progress disappears.
        ui.scope(|ui| {
            ui.add_space(Spacing::SM);
            if summary.total_bytes_active > 0 {
                ui.label(format!(
                    "{} / {} ({})",
                    format_bytes(summary.transferred_bytes_active),
                    format_bytes(summary.total_bytes_active),
                    format_speed(summary.aggregate_speed_bytes_per_sec)
                ));
                ui.add(
                    ProgressBar::new(agg_fraction)
                        .desired_height(8.0)
                        .fill(palette.accent),
                );
            }
        });
        ui.add_space(Spacing::MD);
        ui.collapsing(t(lang, TextKey::TransfersBandwidthTitle), |ui| {
            ui.add_space(Spacing::XS);
            ui.label(
                RichText::new(t(lang, TextKey::TransfersUnlimitedHint))
                    .size(11.5)
                    .color(palette.text_muted),
            );
            ui.add_space(Spacing::SM);
            ui.horizontal_wrapped(|ui| {
                ui.label(t(lang, TextKey::TransfersUploadLimit));
                ui.add(
                    egui::TextEdit::singleline(&mut state.upload_limit_input)
                        .desired_width(90.0)
                        .hint_text("0"),
                );
                ui.add_space(Spacing::MD);
                ui.label(t(lang, TextKey::TransfersDownloadLimit));
                ui.add(
                    egui::TextEdit::singleline(&mut state.download_limit_input)
                        .desired_width(90.0)
                        .hint_text("0"),
                );
                ui.add_space(Spacing::MD);
                let Some((ul, dl)) =
                    parse_limits(&state.upload_limit_input, &state.download_limit_input)
                else {
                    ui.colored_label(palette.error.fg, t(lang, TextKey::LimitInvalid));
                    return;
                };
                if ui.button(t(lang, TextKey::TransfersApplyLimits)).clicked() {
                    state.upload_limit_input = ul.to_string();
                    state.download_limit_input = dl.to_string();
                    bridge.send(DaemonCommand::SetBandwidthLimits {
                        upload_kib_s: ul,
                        download_kib_s: dl,
                    });
                }
            });
        });

        if let Some(ref feedback) = snapshot.transfers_feedback {
            ui.add_space(Spacing::XS);
            match feedback {
                Ok(msg) => {
                    ui.label(RichText::new(msg).size(12.0).color(palette.synced.fg));
                }
                Err(msg) => {
                    ui.label(RichText::new(msg).size(12.0).color(palette.error.fg));
                }
            }
        }
        ui.add_space(Spacing::MD);
        let active_tab_count = summary.active_count + summary.paused_count;
        let queued_tab_count = summary.queued_count;
        let completed_tab_count = summary.completed_count;
        let failed_tab_count = summary.failed_count + summary.cancelled_count;

        ui.horizontal_wrapped(|ui| {
            for (tab, key, count) in [
                (
                    TransfersTab::Active,
                    TextKey::TransfersTabActive,
                    active_tab_count,
                ),
                (
                    TransfersTab::Queued,
                    TextKey::TransfersTabQueued,
                    queued_tab_count,
                ),
                (
                    TransfersTab::Completed,
                    TextKey::TransfersTabCompleted,
                    completed_tab_count,
                ),
                (
                    TransfersTab::Failed,
                    TextKey::TransfersTabFailed,
                    failed_tab_count,
                ),
            ] {
                let label = format!("{} ({count})", t(lang, key));
                if ui
                    .selectable_label(state.active_tab == tab, label)
                    .clicked()
                {
                    state.active_tab = tab;
                }
            }
        });

        ui.add_space(Spacing::SM);
        ui.separator();
        ui.add_space(Spacing::SM);

        let filtered: Vec<&TransferJobDto> = jobs
            .iter()
            .filter(|job| matches_tab(state.active_tab, &job.state))
            .collect();

        if filtered.is_empty() {
            ui.label(
                RichText::new(t(lang, TextKey::TransfersEmpty))
                    .size(13.0)
                    .color(palette.text_muted),
            );
            return;
        }

        for job in filtered {
            render_transfer_row(ui, palette, lang, job, bridge);
            ui.add_space(Spacing::SM);
        }
    });
}

fn parse_limits(upload: &str, download: &str) -> Option<(u64, u64)> {
    Some((upload.trim().parse().ok()?, download.trim().parse().ok()?))
}

fn render_transfer_row(
    ui: &mut Ui,
    palette: Palette,
    lang: Language,
    job: &TransferJobDto,
    bridge: &DbusBridge,
) {
    let frac = if job.total_bytes > 0 {
        (job.transferred_bytes as f32 / job.total_bytes as f32).clamp(0.0, 1.0)
    } else if job.state == "completed" {
        1.0
    } else {
        0.0
    };

    let dir_label = match job.direction.as_str() {
        "upload" => t(lang, TextKey::TransfersDirectionUpload),
        "export" => t(lang, TextKey::TransfersDirectionExport),
        _ => t(lang, TextKey::TransfersDirectionDownload),
    };

    let state_tone = match job.state.as_str() {
        "active" => palette.syncing,
        "completed" => palette.synced,
        "paused" | "queued" => palette.paused,
        _ => palette.error,
    };

    Frame::new()
        .fill(palette.bg_canvas)
        .stroke(Stroke::new(1.0, palette.border_subtle))
        .corner_radius(CornerRadius::same(Radius::SM))
        .inner_margin(Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                status_badge(ui, dir_label, palette.syncing);
                status_badge(ui, &job.state, state_tone);
                ui.add_space(Spacing::XS);
                ui.label(
                    RichText::new(&job.name)
                        .size(13.5)
                        .strong()
                        .color(palette.text_primary),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if matches!(job.state.as_str(), "active" | "queued" | "paused")
                        && ui.small_button(t(lang, TextKey::TransfersCancel)).clicked()
                    {
                        bridge.send(DaemonCommand::CancelTransfer {
                            account_id: job.account_id.clone(),
                            job_id: job.job_id.clone(),
                        });
                    }
                    if matches!(job.state.as_str(), "paused" | "failed")
                        && ui.small_button(t(lang, TextKey::TransfersResume)).clicked()
                    {
                        bridge.send(DaemonCommand::ResumeTransfers {
                            account_id: job.account_id.clone(),
                            job_id: job.job_id.clone(),
                        });
                    }
                    if matches!(job.state.as_str(), "active" | "queued")
                        && ui.small_button(t(lang, TextKey::TransfersPause)).clicked()
                    {
                        bridge.send(DaemonCommand::PauseTransfers {
                            account_id: job.account_id.clone(),
                            job_id: job.job_id.clone(),
                        });
                    }
                });
            });

            ui.add_space(Spacing::XS);
            ui.label(
                RichText::new(&job.local_path)
                    .monospace()
                    .size(11.0)
                    .color(palette.text_muted),
            );
            ui.add_space(Spacing::XS);

            let speed_suffix = if job.speed_bytes_per_sec > 0 {
                format!(" · {}", format_speed(job.speed_bytes_per_sec))
            } else {
                String::new()
            };
            ui.add(ProgressBar::new(frac).desired_height(8.0).text(format!(
                "{} / {} ({:.0}%){speed_suffix}",
                format_bytes(job.transferred_bytes),
                format_bytes(job.total_bytes),
                frac * 100.0
            )));

            if !job.last_error.is_empty() {
                ui.add_space(Spacing::XS);
                ui.label(
                    RichText::new(&job.last_error)
                        .size(11.5)
                        .color(palette.error.fg),
                );
            }
        });
}

fn matches_tab(tab: TransfersTab, state: &str) -> bool {
    match tab {
        TransfersTab::Active => matches!(state, "active" | "paused"),
        TransfersTab::Queued => state == "queued",
        TransfersTab::Completed => state == "completed",
        TransfersTab::Failed => matches!(state, "failed" | "cancelled"),
    }
}

fn format_bytes(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = KIB * 1024.0;
    const GIB: f64 = MIB * 1024.0;
    let b = bytes as f64;
    if b >= GIB {
        format!("{:.2} GiB", b / GIB)
    } else if b >= MIB {
        format!("{:.1} MiB", b / MIB)
    } else if b >= KIB {
        format!("{:.1} KiB", b / KIB)
    } else {
        format!("{bytes} B")
    }
}

fn format_speed(bytes_per_sec: u64) -> String {
    format!("{}/s", format_bytes(bytes_per_sec))
}

#[cfg(test)]
mod tests {
    #[test]
    fn invalid_limits_never_silently_disable_throttling() {
        assert_eq!(super::parse_limits(" 0 ", "123"), Some((0, 123)));
        for value in ["-1", "", "many", "1.5", "18446744073709551616"] {
            assert_eq!(super::parse_limits(value, "23"), None);
            assert_eq!(super::parse_limits("23", value), None);
        }
    }

    use super::*;
    use crate::theme::{ResolvedTheme, apply_theme};
    use std::time::{Duration, Instant};

    #[test]
    fn perf08_four_concurrent_transfers_renders_above_60fps_with_zero_spurious_repaints() {
        let ctx = egui::Context::default();
        let palette = apply_theme(&ctx, ResolvedTheme::Dark);
        let bridge = DbusBridge::spawn(ctx.clone(), "org.clonedrive.TestBenchNoop".to_owned());
        let snapshot = DaemonSnapshot::default();
        let mut state = TransfersViewState::new();

        // Warm-up frame (font atlas initialization)
        state.bench_snapshot = Some(build_four_concurrent_transfers_bench(0, 120));
        let mut warmup = ctx.run_ui(egui::RawInput::default(), |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                render_transfers_view(ui, palette, Language::En, &snapshot, &bridge, &mut state);
            });
        });
        warmup.textures_delta.clear();

        let frames: u64 = 120;
        let start = Instant::now();
        let mut final_repaint_delay = Duration::ZERO;
        for f in 1..=frames {
            state.bench_snapshot = Some(build_four_concurrent_transfers_bench(f, frames));
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    render_transfers_view(
                        ui,
                        palette,
                        Language::En,
                        &snapshot,
                        &bridge,
                        &mut state,
                    );
                });
            });
            output.textures_delta.clear();
            let _shapes = ctx.tessellate(output.shapes, output.pixels_per_point);
            if f == frames {
                final_repaint_delay = output
                    .viewport_output
                    .get(&egui::ViewportId::ROOT)
                    .map_or(Duration::ZERO, |v| v.repaint_delay);
            }
        }
        let elapsed = start.elapsed();
        let fps = (frames as f64) / elapsed.as_secs_f64().max(0.0001);
        let ms_per_frame = (elapsed.as_secs_f64() * 1000.0) / (frames as f64);
        eprintln!(
            "PERF-08 Transfers 4-concurrent headless egui layout+tessellation: {frames} frames in {:.2} ms ({ms_per_frame:.2} ms/frame, {fps:.1} FPS)",
            elapsed.as_secs_f64() * 1000.0
        );
        assert!(
            fps >= 60.0,
            "expected >= 60 FPS under 4 concurrent transfers, measured {fps:.1} FPS"
        );
        assert_eq!(
            final_repaint_delay,
            Duration::MAX,
            "completed Transfers view must request ZERO repaints (repaint_delay == MAX)"
        );
    }
}
