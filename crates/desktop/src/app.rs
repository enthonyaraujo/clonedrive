use crate::accounts_view::{AccountsViewState, render_accounts_view};
use crate::components::{design_system_gallery, status_badge, surface_card};
use crate::dbus_bridge::{DaemonCommand, DbusBridge};
use crate::diagnostics::{
    AuditMode, ProcessMetrics, sample_process_metrics, spawn_idle_audit_observer,
    spawn_transfers_post_idle_observer,
};
use crate::files_view::{
    CloudViewKind, FilesViewState, build_ts02_ts04_dataset, render_files_view, render_quota_card,
};
use crate::icons::IconKind;
use crate::sync_view::{SyncViewState, render_mass_delete_modal, render_sync_view};
use crate::theme::{Palette, ResolvedTheme, Spacing, apply_theme};
use crate::transfers_view::{
    TransfersViewState, build_four_concurrent_transfers_bench, render_transfers_view,
};
use clonedrive_core::{AppConfig, AppPaths, Language, TextKey, ThemePreference, t};
use egui::{Frame, Key, Margin, Modifiers, RichText, Stroke, Ui};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

/// Primary desktop destinations. Overview also hosts the transfer queue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NavView {
    Overview,
    MyFiles,
    Shared,
    Recents,
    Starred,
    Trash,
    Sync,
    Settings,
}

impl NavView {
    const ALL: [Self; 8] = [
        Self::Overview,
        Self::MyFiles,
        Self::Shared,
        Self::Recents,
        Self::Starred,
        Self::Trash,
        Self::Sync,
        Self::Settings,
    ];

    const fn label_key(self) -> TextKey {
        match self {
            Self::Overview => TextKey::NavOverview,
            Self::MyFiles => TextKey::NavMyFiles,
            Self::Shared => TextKey::NavShared,
            Self::Recents => TextKey::NavRecents,
            Self::Starred => TextKey::NavStarred,
            Self::Trash => TextKey::NavTrash,
            Self::Sync => TextKey::NavSync,
            Self::Settings => TextKey::NavAccountsSettings,
        }
    }

    const fn icon(self) -> IconKind {
        match self {
            Self::Overview => IconKind::Overview,
            Self::MyFiles => IconKind::MyFiles,
            Self::Shared => IconKind::Shared,
            Self::Recents => IconKind::Recents,
            Self::Starred => IconKind::Starred,
            Self::Trash => IconKind::Trash,
            Self::Sync => IconKind::Sync,
            Self::Settings => IconKind::Settings,
        }
    }
}

/// Root reactive `eframe::App` for `clonedrive-gui`.
pub(crate) struct DesktopApp {
    logo: egui::TextureHandle,
    paths: Option<AppPaths>,
    config: AppConfig,
    active_view: NavView,
    settings_page: usize,
    bridge: DbusBridge,
    applied_theme: Option<ResolvedTheme>,
    palette: Palette,
    process_start: Instant,
    cold_startup_ms: Arc<AtomicU64>,
    frames_painted: Arc<AtomicU64>,
    input_driven_frames: Arc<AtomicU64>,
    audit_mode: AuditMode,
    scroll_stress_started: Option<(Instant, ProcessMetrics)>,
    scroll_stress_frame: u64,
    scroll_stress_reported: bool,
    backend_label: String,
    config_save_error: Option<String>,
    accounts_view: AccountsViewState,
    files_view: FilesViewState,
    transfers_view: TransfersViewState,
    sync_view: SyncViewState,
}

impl DesktopApp {
    /// Constructs the reactive desktop shell and connects the background D-Bus bridge.
    pub(crate) fn new(
        cc: &eframe::CreationContext<'_>,
        logo: egui::ColorImage,
        bus_name: String,
        process_start: Instant,
        audit_mode: AuditMode,
        backend_label: String,
    ) -> Self {
        // Use the local desktop font when available, keeping egui's glyph fallbacks.
        if let Ok(bytes) = std::fs::read("/usr/share/fonts/google-noto-vf/NotoSans[wght].ttf") {
            let mut fonts = egui::FontDefinitions::default();
            fonts
                .font_data
                .insert("Noto Sans".into(), egui::FontData::from_owned(bytes).into());
            fonts
                .families
                .entry(egui::FontFamily::Proportional)
                .or_default()
                .insert(0, "Noto Sans".into());
            if let Ok(bytes) = std::fs::read("/usr/share/fonts/rsms-inter-fonts/Inter-SemiBold.ttf")
            {
                fonts.font_data.insert(
                    "Inter SemiBold".into(),
                    egui::FontData::from_owned(bytes).into(),
                );
                let mut fallback = fonts.families[&egui::FontFamily::Proportional].clone();
                fallback.insert(0, "Inter SemiBold".into());
                fonts
                    .families
                    .insert(egui::FontFamily::Name("heading".into()), fallback);
                cc.egui_ctx
                    .data_mut(|data| data.insert_temp(egui::Id::unique("heading_font"), true));
            }
            cc.egui_ctx.set_fonts(fonts);
        }
        let paths = AppPaths::resolve().ok();
        let mut config = paths
            .as_ref()
            .and_then(|p| AppConfig::load_or_default(&p.config_file()).ok())
            .unwrap_or_default();

        if paths.as_ref().is_some_and(|p| !p.config_file().exists()) {
            config.language = Language::detect_from_env();
        }
        let bridge = DbusBridge::spawn(cc.egui_ctx.clone(), bus_name);
        let resolved = ResolvedTheme::resolve(config.theme, false);
        let palette = apply_theme(&cc.egui_ctx, resolved);

        let cold_startup_ms = Arc::new(AtomicU64::new(0));
        let frames_painted = Arc::new(AtomicU64::new(0));
        let input_driven_frames = Arc::new(AtomicU64::new(0));

        if let AuditMode::Idle { idle_secs } = audit_mode {
            spawn_idle_audit_observer(
                cc.egui_ctx.clone(),
                Arc::clone(&frames_painted),
                Arc::clone(&input_driven_frames),
                Arc::clone(&cold_startup_ms),
                idle_secs,
                backend_label.clone(),
            );
        }

        let mut files_view = FilesViewState::new();
        let mut transfers_view = TransfersViewState::new();
        let active_view = match audit_mode {
            AuditMode::ScrollStress { .. } => NavView::Settings,
            AuditMode::Files10kBench { .. } => {
                files_view.bench_items = Some(Arc::new(build_ts02_ts04_dataset(10_000)));
                NavView::MyFiles
            }
            AuditMode::Transfers4Bench { frames } => {
                transfers_view.bench_snapshot =
                    Some(build_four_concurrent_transfers_bench(0, frames));
                NavView::Overview
            }
            AuditMode::None | AuditMode::Idle { .. } => NavView::Overview,
        };

        Self {
            logo: cc
                .egui_ctx
                .load_texture("clonedrive", logo, egui::TextureOptions::LINEAR),
            paths,
            config,
            active_view,
            settings_page: 0,
            bridge,
            applied_theme: Some(resolved),
            palette,
            process_start,
            cold_startup_ms,
            frames_painted,
            input_driven_frames,
            audit_mode,
            scroll_stress_started: None,
            scroll_stress_frame: 0,
            scroll_stress_reported: false,
            backend_label,
            config_save_error: None,
            accounts_view: AccountsViewState::new(),
            files_view,
            transfers_view,
            sync_view: SyncViewState::new(),
        }
    }

    fn persist_config(&mut self) {
        if let Some(ref paths) = self.paths {
            match self.config.save_atomic(&paths.config_file()) {
                Ok(()) => {
                    self.config_save_error = None;
                    self.bridge.send(DaemonCommand::ReloadConfig);
                }
                Err(err) => self.config_save_error = Some(err.to_string()),
            }
        }
    }

    fn handle_keyboard_shortcuts(&mut self, ctx: &egui::Context) {
        let mut target_view = None;
        let mut trigger_refresh = false;

        ctx.input(|i| {
            if i.key_pressed(Key::F5) {
                trigger_refresh = true;
            }
            if i.modifiers.matches_exact(Modifiers::COMMAND) {
                let mappings = [
                    (Key::Num1, NavView::Overview),
                    (Key::Num2, NavView::MyFiles),
                    (Key::Num3, NavView::Shared),
                    (Key::Num4, NavView::Recents),
                    (Key::Num5, NavView::Starred),
                    (Key::Num6, NavView::Trash),
                    (Key::Num7, NavView::Overview),
                    (Key::Num8, NavView::Sync),
                    (Key::Num9, NavView::Settings),
                    (Key::Num0, NavView::Settings),
                    (Key::Comma, NavView::Settings),
                ];
                for (key, view) in mappings {
                    if i.key_pressed(key) {
                        if view == NavView::Settings {
                            self.settings_page = usize::from(key != Key::Num9);
                        }
                        target_view = Some(view);
                        break;
                    }
                }
            }
        });

        if let Some(view) = target_view {
            self.active_view = view;
        }
        if trigger_refresh {
            self.bridge.send(DaemonCommand::Refresh);
        }
    }

    fn welcome_header(&mut self, ui: &mut Ui) {
        let palette = self.palette;
        let lang = self.config.language;
        ui.horizontal(|ui| {
            ui.image((self.logo.id(), egui::Vec2::splat(32.0)));
            ui.label(
                RichText::new(t(lang, TextKey::AppTitle)).font(crate::components::heading(ui, 21.)),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                egui::ComboBox::from_id_salt("welcome_language")
                    .selected_text(lang.display_name())
                    .show_ui(ui, |ui| {
                        for language in [Language::PtBr, Language::En] {
                            ui.selectable_value(
                                &mut self.config.language,
                                language,
                                language.display_name(),
                            );
                        }
                    });
            });
        });
        if lang != self.config.language {
            self.persist_config();
        }
        if let Some(err) = &self.config_save_error {
            ui.colored_label(palette.error.fg, err);
        }
    }

    fn render_welcome(&mut self, ui: &mut Ui, snapshot: &crate::dbus_bridge::DaemonSnapshot) {
        let palette = self.palette;
        let lang = self.config.language;
        egui::CentralPanel::default()
            .frame(
                Frame::new()
                    .fill(palette.bg_canvas)
                    .inner_margin(Margin::symmetric(28, 20)),
            )
            .show(ui, |ui| {
                self.welcome_header(ui);
                egui::ScrollArea::vertical()
                    .id_salt("welcome_scroll")
                    .show(ui, |ui| {
                        let width = ui.available_width().min(940.0);
                        let inset = (ui.available_width() - width) * 0.5;
                        let compact = width < 685.0;
                        let form_width = if compact {
                            width
                        } else {
                            (width * 0.54).min(476.0)
                        };
                        let gap = if width > 800.0 { 60.0 } else { 22.0 };
                        let height = if snapshot.connected { 490.0 } else { 355.0 };
                        ui.add_space(((ui.available_height() - height) * 0.45).max(14.0));
                        ui.horizontal_top(|ui| {
                            ui.spacing_mut().item_spacing.x = 0.0;
                            ui.add_space(inset);
                            if !compact {
                                let left = width - form_width - gap;
                                ui.allocate_ui_with_layout(
                                    egui::vec2(left, 0.0),
                                    egui::Layout::top_down(egui::Align::Center),
                                    |ui| {
                                        ui.set_width(left);
                                        ui.add_space((height - 355.0) * 0.45);
                                        crate::welcome::intro(ui, palette, lang);
                                    },
                                );
                                ui.add_space(gap);
                            }
                            egui::Frame::new()
                                .fill(palette.bg_surface)
                                .corner_radius(24)
                                .stroke(Stroke::new(1.0, palette.border_subtle))
                                .inner_margin(26)
                                .show(ui, |ui| {
                                    ui.vertical(|ui| {
                                        ui.set_width((form_width - 54.0).max(100.0));
                                        ui.spacing_mut().item_spacing = egui::vec2(8.0, 9.0);
                                        crate::accounts_view::render_removal_feedback(
                                            ui,
                                            palette,
                                            lang,
                                            snapshot.removal,
                                        );
                                        if snapshot.connected {
                                            ui.label(
                                                RichText::new(t(
                                                    lang,
                                                    TextKey::AccountsWizardTitle,
                                                ))
                                                .font(crate::components::heading(ui, 25.)),
                                            );
                                            crate::accounts_view::render_login_form(
                                                ui,
                                                palette,
                                                lang,
                                                snapshot,
                                                &self.bridge,
                                                &mut self.accounts_view,
                                            );
                                        } else {
                                            crate::welcome::service_help(
                                                ui,
                                                lang,
                                                snapshot,
                                                &mut self.bridge,
                                            );
                                        }
                                    });
                                });
                        });
                    });
            });
    }

    fn render_sidebar(&mut self, ui: &mut Ui, compact: bool) {
        let lang = self.config.language;
        let palette = self.palette;
        ui.spacing_mut().item_spacing.y = 4.0;
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.add_space(if compact { 4.0 } else { 10.0 });
            ui.image((self.logo.id(), egui::Vec2::splat(34.0)));
            if compact {
                return;
            }
            ui.label(
                RichText::new(t(lang, TextKey::AppTitle))
                    .font(crate::components::heading(ui, 20.0)),
            );
        });
        let short = ui.ctx().content_rect().height() < 590.;
        ui.add_space(if short { 6. } else { 16. });
        for view in NavView::ALL {
            if matches!(view, NavView::Sync) {
                ui.separator();
            }
            let selected = self.active_view == view;
            let label = t(lang, view.label_key());
            let (rect, response) = ui.allocate_exact_size(
                egui::vec2(ui.available_width(), if short { 36. } else { 44. }),
                egui::Sense::click(),
            );
            response.widget_info(|| {
                egui::WidgetInfo::selected(egui::Role::Button, true, selected, label)
            });
            let color = if selected {
                palette.accent
            } else {
                palette.text_primary
            };
            if selected || response.hovered() || response.has_focus() {
                ui.painter().rect_filled(
                    rect,
                    20,
                    if selected {
                        palette.accent_tint
                    } else {
                        palette.bg_surface_elevated
                    },
                );
            }
            crate::icons::paint_at(
                ui.painter(),
                view.icon(),
                egui::Rect::from_center_size(
                    rect.left_center()
                        + egui::vec2(if compact { rect.width() * 0.5 } else { 24.0 }, 0.0),
                    egui::Vec2::splat(21.0),
                ),
                color,
            );
            if compact {
                response.clone().on_hover_text(label);
            } else {
                ui.painter().text(
                    rect.left_center() + egui::vec2(46.0, 0.0),
                    egui::Align2::LEFT_CENTER,
                    label,
                    if selected {
                        crate::components::heading(ui, 14.5)
                    } else {
                        egui::FontId::proportional(14.5)
                    },
                    color,
                );
            }
            if response.clicked() {
                self.active_view = view;
            }
        }
    }

    fn overview_title(snapshot: &crate::dbus_bridge::DaemonSnapshot) -> TextKey {
        let sync = &snapshot.sync_status;
        let summary = &snapshot.transfer_summary;
        let alert = sync.pending_mass_deletions > 0 || sync.unresolved_conflicts > 0;
        if !snapshot.connected {
            TextKey::DaemonDisconnected
        } else if alert {
            TextKey::SyncAttention
        } else if !summary.network_online {
            TextKey::BadgePaused
        } else if summary.active_count == 1 {
            TextKey::SyncOneFile
        } else if summary.active_count > 1 {
            TextKey::SyncManyFiles
        } else if summary.failed_count > 0 {
            TextKey::TransferReview
        } else if summary.paused_count > 0
            || (sync.roots_total > 0 && sync.roots_paused == sync.roots_total)
        {
            TextKey::BadgePaused
        } else if summary.queued_count > 0 {
            TextKey::TransfersTabQueued
        } else if sync.roots_total == 0 {
            TextKey::NavSync
        } else {
            TextKey::SyncAutomatic
        }
    }

    fn render_overview(&mut self, ui: &mut Ui, snapshot: &crate::dbus_bridge::DaemonSnapshot) {
        let lang = self.config.language;
        let palette = self.palette;

        if !matches!(self.audit_mode, AuditMode::Transfers4Bench { .. }) {
            let sync = &snapshot.sync_status;
            let summary = &snapshot.transfer_summary;
            let alert = sync.pending_mass_deletions > 0 || sync.unresolved_conflicts > 0;
            let title = Self::overview_title(snapshot);
            crate::icons::banner(ui, palette.hero, true, |ui| {
                let size = if ui.available_width() < 440. {
                    20.
                } else {
                    23.
                };
                ui.label(
                    RichText::new(
                        t(lang, title).replace("{count}", &summary.active_count.to_string()),
                    )
                    .font(crate::components::heading(ui, size))
                    .color(if alert {
                        palette.conflict.fg
                    } else {
                        palette.text_primary
                    }),
                );
                if summary.active_count > 0 && summary.total_bytes_active > 0 && snapshot.connected
                {
                    let fraction = (summary.transferred_bytes_active as f32
                        / summary.total_bytes_active as f32)
                        .clamp(0., 1.);
                    let bytes = |value| crate::components::format_bytes(lang, value);
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            RichText::new(format!(
                                "{} / {}    ·    {}/s",
                                bytes(summary.transferred_bytes_active),
                                bytes(summary.total_bytes_active),
                                bytes(summary.aggregate_speed_bytes_per_sec)
                            ))
                            .size(13.)
                            .color(palette.text_secondary),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(
                                RichText::new(format!("{:.0}%", fraction * 100.))
                                    .strong()
                                    .color(palette.accent),
                            );
                        });
                    });
                    ui.add(
                        egui::ProgressBar::new(fraction)
                            .fill(palette.accent)
                            .desired_height(7.),
                    );
                } else if sync.roots_total == 0 {
                    ui.label(t(lang, TextKey::SyncEmptyRoots));
                } else {
                    ui.label(format!(
                        "{}: {}    ·    {}: {}",
                        t(lang, TextKey::ActiveFolders),
                        sync.roots_total.saturating_sub(sync.roots_paused),
                        t(lang, TextKey::PausedFolders),
                        sync.roots_paused
                    ));
                }
                let key = if sync.roots_total == 0 {
                    TextKey::SyncChooseFolders
                } else {
                    TextKey::SyncManageFolders
                };
                ui.add_space(3.);
                if ui
                    .link(
                        RichText::new(format!("{}   ›", t(lang, key)))
                            .font(crate::components::heading(ui, 14.))
                            .color(palette.accent),
                    )
                    .clicked()
                {
                    self.active_view = NavView::Sync;
                }
            });
            ui.add_space(if ui.available_width() < 550. {
                Spacing::SM
            } else {
                Spacing::XL
            });
        }
        render_transfers_view(
            ui,
            palette,
            lang,
            snapshot,
            &self.bridge,
            &mut self.transfers_view,
        );
    }

    #[allow(clippy::too_many_lines)]
    fn render_settings(
        &mut self,
        ui: &mut Ui,
        snapshot: &crate::dbus_bridge::DaemonSnapshot,
        scroll_offset: Option<f32>,
    ) {
        let lang = self.config.language;
        let palette = self.palette;

        if !matches!(self.audit_mode, AuditMode::ScrollStress { .. }) {
            ui.horizontal_wrapped(|ui| {
                if ui.available_width() < 505. {
                    ui.spacing_mut().button_padding.x = 5.;
                    ui.spacing_mut().item_spacing.x = 3.;
                }
                for (index, key) in [
                    TextKey::NavAccounts,
                    TextKey::SettingsAppearance,
                    TextKey::LocalStorage,
                    TextKey::LinuxTab,
                ]
                .into_iter()
                .enumerate()
                {
                    if crate::components::tab(
                        ui,
                        palette,
                        self.settings_page == index,
                        t(lang, key),
                    )
                    .clicked()
                    {
                        self.settings_page = index;
                    }
                }
            });
            ui.separator();
            ui.add_space(Spacing::MD);
            if self.settings_page == 0 {
                render_accounts_view(
                    ui,
                    palette,
                    lang,
                    snapshot,
                    &self.bridge,
                    &mut self.accounts_view,
                );
                return;
            }
        }
        if self.settings_page == 1 {
            surface_card(ui, palette, |ui| {
                ui.set_width(ui.available_width());
                ui.label(
                    RichText::new(t(lang, TextKey::ThemeTitle))
                        .font(crate::components::heading(ui, 18.))
                        .color(palette.text_primary),
                );
                ui.add_space(Spacing::SM);
                ui.horizontal_wrapped(|ui| {
                    let mut changed = false;
                    changed |= ui
                        .selectable_value(
                            &mut self.config.theme,
                            ThemePreference::Auto,
                            t(lang, TextKey::ThemeAuto),
                        )
                        .changed();
                    changed |= ui
                        .selectable_value(
                            &mut self.config.theme,
                            ThemePreference::Light,
                            t(lang, TextKey::ThemeLight),
                        )
                        .changed();
                    changed |= ui
                        .selectable_value(
                            &mut self.config.theme,
                            ThemePreference::Dark,
                            t(lang, TextKey::ThemeDark),
                        )
                        .changed();
                    if changed {
                        self.persist_config();
                    }
                });

                ui.add_space(Spacing::LG);

                ui.label(
                    RichText::new(t(lang, TextKey::SettingsLanguage))
                        .font(crate::components::heading(ui, 18.))
                        .color(palette.text_primary),
                );
                ui.add_space(Spacing::SM);
                ui.horizontal_wrapped(|ui| {
                    let mut changed = false;
                    changed |= ui
                        .selectable_value(
                            &mut self.config.language,
                            Language::En,
                            Language::En.display_name(),
                        )
                        .changed();
                    changed |= ui
                        .selectable_value(
                            &mut self.config.language,
                            Language::PtBr,
                            Language::PtBr.display_name(),
                        )
                        .changed();
                    if changed {
                        self.persist_config();
                    }
                });

                if let Some(ref err) = self.config_save_error {
                    ui.add_space(Spacing::SM);
                    ui.label(RichText::new(err).color(palette.error.fg));
                }
            });

            ui.add_space(Spacing::LG);
        }
        if self.settings_page == 2 {
            // Stage 06 Bounded Local Cache & Offline Pinning Card (`VFS-05`, `VFS-06`)
            surface_card(ui, palette, |ui| {
                ui.set_width(ui.available_width());
                let usage = &snapshot.cache_usage;
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(t(lang, TextKey::CacheUsageTitle))
                            .font(crate::components::heading(ui, 18.))
                            .color(palette.text_primary),
                    );
                    if usage.pinned_count > 0 {
                        status_badge(
                            ui,
                            &format!(
                                "{} {}",
                                usage.pinned_count,
                                t(lang, TextKey::BadgeOfflinePinned)
                            ),
                            palette.offline_pinned,
                        );
                    }
                });
                ui.add_space(Spacing::SM);

                let bytes = |value| crate::components::format_bytes(lang, value);
                Frame::new()
                    .fill(palette.hero)
                    .corner_radius(14)
                    .inner_margin(16)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(format!(
                            "{}    {} / {}",
                            t(lang, TextKey::CacheMaxCapLabel),
                            bytes(usage.unpinned_bytes),
                            bytes(usage.max_cache_bytes)
                        ));
                        if usage.max_cache_bytes > 0 {
                            let fraction = (usage.unpinned_bytes as f32
                                / usage.max_cache_bytes as f32)
                                .clamp(0., 1.);
                            ui.add(
                                egui::ProgressBar::new(fraction)
                                    .desired_height(7.)
                                    .fill(palette.accent),
                            );
                        }
                        ui.horizontal_wrapped(|ui| {
                            for (key, value) in [
                                (TextKey::CachePinnedUsageLabel, usage.pinned_bytes),
                                (TextKey::CacheFreeDiskLabel, usage.available_disk_bytes),
                            ] {
                                ui.label(
                                    RichText::new(format!("{}: {}   ", t(lang, key), bytes(value)))
                                        .size(13.5)
                                        .color(palette.text_secondary),
                                );
                            }
                        });
                    });
                ui.add_space(Spacing::SM);
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .button(t(lang, TextKey::OfflineRefreshPinnedButton))
                        .clicked()
                    {
                        self.bridge.send(DaemonCommand::RefreshPinned {
                            account_id: String::new(),
                        });
                    }
                    if ui.button(t(lang, TextKey::CacheEvictNowButton)).clicked() {
                        self.bridge.send(DaemonCommand::EvictCacheNow {
                            account_id: String::new(),
                        });
                    }
                    if ui.button(t(lang, TextKey::ActionRefresh)).clicked() {
                        self.bridge.send(DaemonCommand::LoadOfflineState);
                    }
                });

                if let Some(ref fb) = snapshot.offline_feedback {
                    ui.add_space(Spacing::XS);
                    match fb {
                        Ok(msg) => {
                            ui.label(RichText::new(msg).size(12.0).color(palette.synced.fg));
                        }
                        Err(err) => {
                            ui.label(RichText::new(err).size(12.0).color(palette.error.fg));
                        }
                    }
                }

                ui.add_space(Spacing::MD);
                ui.label(
                    RichText::new(t(lang, TextKey::OfflinePinnedListTitle))
                        .size(13.5)
                        .strong()
                        .color(palette.text_primary),
                );
                ui.add_space(Spacing::XS);
                if snapshot.pinned_items.is_empty() {
                    ui.label(
                        RichText::new(t(lang, TextKey::OfflineEmptyHint))
                            .size(12.5)
                            .color(palette.text_secondary),
                    );
                } else {
                    for pinned in &snapshot.pinned_items {
                        ui.horizontal_wrapped(|ui| {
                            let badge_colors = if pinned.hydrated {
                                palette.offline_pinned
                            } else {
                                palette.syncing
                            };
                            let badge_text = if pinned.hydrated {
                                t(lang, TextKey::BadgeOfflinePinned)
                            } else {
                                t(lang, TextKey::BadgeSyncing)
                            };
                            status_badge(ui, badge_text, badge_colors);
                            ui.label(
                                RichText::new(format!(
                                    "{} ({} KiB)",
                                    pinned.name,
                                    pinned.size_bytes.div_ceil(1024)
                                ))
                                .size(12.5)
                                .color(palette.text_primary),
                            );
                            if ui.button(t(lang, TextKey::FilesUnpinOffline)).clicked() {
                                self.bridge.send(DaemonCommand::SetOfflinePin {
                                    account_id: pinned.account_id.clone(),
                                    file_id: pinned.file_id.clone(),
                                    pinned: false,
                                });
                            }
                        });
                    }
                }
            });

            ui.add_space(Spacing::LG);

            // Stage 07 Virtual Drive (FUSE3) Mount Controls Card (`VFS-01`)
            surface_card(ui, palette, |ui| {
                ui.set_width(ui.available_width());
                ui.label(
                    RichText::new(t(lang, TextKey::FuseSectionTitle))
                        .font(crate::components::heading(ui, 18.))
                        .color(palette.text_primary),
                );
                ui.add_space(Spacing::SM);

                if snapshot.fuse_mounts.is_empty() {
                    ui.label(
                        RichText::new(t(lang, TextKey::FilesNoAccountHint))
                            .size(12.5)
                            .color(palette.text_secondary),
                    );
                } else {
                    for m in &snapshot.fuse_mounts {
                        ui.horizontal_wrapped(|ui| {
                            let (badge_txt, badge_colors) = if m.mounted {
                                (t(lang, TextKey::FuseMountedBadge), palette.synced)
                            } else {
                                (t(lang, TextKey::FuseUnmountedBadge), palette.paused)
                            };
                            status_badge(ui, badge_txt, badge_colors);
                            ui.label(
                                RichText::new(format!("{} ({})", m.mountpoint, m.mode))
                                    .monospace()
                                    .size(12.0)
                                    .color(palette.text_primary),
                            );
                            if m.mounted {
                                if ui.button(t(lang, TextKey::FuseUnmountButton)).clicked() {
                                    self.bridge.send(DaemonCommand::UnmountFuse {
                                        account_id: m.account_id.clone(),
                                    });
                                }
                            } else if ui.button(t(lang, TextKey::FuseMountButton)).clicked() {
                                self.bridge.send(DaemonCommand::MountFuse {
                                    account_id: m.account_id.clone(),
                                    mountpoint: m.mountpoint.clone(),
                                    read_only: true,
                                });
                            }
                        });
                    }
                }

                if let Some(ref fb) = snapshot.fuse_feedback {
                    ui.add_space(Spacing::XS);
                    match fb {
                        Ok(msg) => {
                            ui.label(RichText::new(msg).size(12.0).color(palette.synced.fg));
                        }
                        Err(err) => {
                            ui.label(RichText::new(err).size(12.0).color(palette.error.fg));
                        }
                    }
                }
            });

            ui.add_space(Spacing::LG);
        }
        if self.settings_page == 3 {
            // Stage 08 Native Linux Desktop Integration Card (`LNX-02`, `LNX-04`, `LNX-05`)
            surface_card(ui, palette, |ui| {
                ui.set_width(ui.available_width());
                ui.label(
                    RichText::new(t(lang, TextKey::DesktopSectionTitle))
                        .font(crate::components::heading(ui, 18.))
                        .color(palette.text_primary),
                );
                ui.add_space(Spacing::SM);

                let mut desktop_changed = false;
                ui.separator();
                let autostart_resp = ui.checkbox(
                    &mut self.config.desktop.autostart_enabled,
                    t(lang, TextKey::DesktopAutostartToggle),
                );
                if autostart_resp.changed() {
                    desktop_changed = true;
                    let mgr = clonedrive_core::AutostartManager::resolve_default();
                    if let Err(err) = mgr.set_enabled(self.config.desktop.autostart_enabled) {
                        self.config_save_error = Some(format!("Autostart error: {err}"));
                    }
                }
                ui.separator();
                desktop_changed |= ui
                    .checkbox(
                        &mut self.config.desktop.notifications_enabled,
                        t(lang, TextKey::DesktopNotificationsToggle),
                    )
                    .changed();
                ui.separator();
                desktop_changed |= ui
                    .checkbox(
                        &mut self.config.desktop.tray_enabled,
                        t(lang, TextKey::DesktopTrayToggle),
                    )
                    .changed();
                if desktop_changed {
                    self.persist_config();
                }
            });

            ui.add_space(Spacing::LG);
        }
        if matches!(self.audit_mode, AuditMode::ScrollStress { .. }) {
            design_system_gallery(ui, palette, self.config.language, scroll_offset);
        }
    }
    fn advance_scroll_stress(&mut self, ctx: &egui::Context) -> Option<f32> {
        let (audit_name, frames, is_transfers) = match self.audit_mode {
            AuditMode::ScrollStress { frames } => ("scroll_stress", frames, false),
            AuditMode::Files10kBench { frames } => ("files_10k_bench", frames, false),
            AuditMode::Transfers4Bench { frames } => ("transfers_4_bench", frames, true),
            AuditMode::None | AuditMode::Idle { .. } => return None,
        };

        let (started_at, metrics_before) = *self
            .scroll_stress_started
            .get_or_insert_with(|| (Instant::now(), sample_process_metrics()));

        if is_transfers {
            self.transfers_view.bench_snapshot = Some(build_four_concurrent_transfers_bench(
                self.scroll_stress_frame,
                frames,
            ));
        }

        if self.scroll_stress_frame >= frames {
            if !self.scroll_stress_reported {
                self.scroll_stress_reported = true;
                let wall_ms = started_at.elapsed().as_millis();
                let metrics_after = sample_process_metrics();
                let cpu_ticks_delta = metrics_after
                    .cpu_ticks_total
                    .saturating_sub(metrics_before.cpu_ticks_total);
                let startup_ms = self.cold_startup_ms.load(Ordering::Relaxed);
                let fps = if wall_ms > 0 {
                    (frames as f64) * 1000.0 / (wall_ms as f64)
                } else {
                    0.0
                };
                if is_transfers {
                    // Stop requesting repaints and verify return to 0 idle repaints!
                    spawn_transfers_post_idle_observer(
                        ctx.clone(),
                        Arc::clone(&self.frames_painted),
                        Arc::clone(&self.input_driven_frames),
                        Arc::clone(&self.cold_startup_ms),
                        self.backend_label.clone(),
                        frames,
                        wall_ms,
                        fps,
                        cpu_ticks_delta,
                    );
                } else {
                    println!(
                        "{{\"audit\":\"{audit_name}\",\"backend\":\"{}\",\"accesskit\":{},\"cold_startup_ms\":{startup_ms},\"frames\":{frames},\"wall_ms\":{wall_ms},\"fps\":{fps:.1},\"cpu_ticks_delta\":{cpu_ticks_delta},\"rss_kib\":{},\"pss_kib\":{}}}",
                        self.backend_label,
                        cfg!(feature = "accesskit"),
                        metrics_after.rss_kib,
                        metrics_after.pss_kib
                    );
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        } else {
            self.scroll_stress_frame += 1;
            // Deliberately request repaint ONLY during explicit CLI `--audit-*` benchmarks.
            ctx.request_repaint();
        }
        (!is_transfers).then_some((self.scroll_stress_frame as f32) * 18.0)
    }

    fn render_header(
        &self,
        ui: &mut Ui,
        narrow: bool,
        account: Option<&clonedrive_ipc::AccountSummary>,
        connected: bool,
    ) {
        let palette = self.palette;
        let lang = self.config.language;
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(t(lang, self.active_view.label_key()))
                    .font(crate::components::heading(
                        ui,
                        if narrow { 22. } else { 26. },
                    ))
                    .color(palette.text_primary),
            );
            let (key, tone) = if connected {
                (TextKey::DaemonConnected, palette.synced)
            } else {
                (TextKey::DaemonDisconnected, palette.error)
            };
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if let Some(account) = account {
                    let name = if account.display_name.trim().is_empty() {
                        &account.email
                    } else {
                        &account.display_name
                    };
                    let initials = name
                        .split_whitespace()
                        .filter_map(|word| word.chars().next())
                        .take(2)
                        .collect::<String>()
                        .to_uppercase();
                    let (rect, response) =
                        ui.allocate_exact_size(egui::Vec2::splat(38.), egui::Sense::hover());
                    let (bg, ink) = if ui.visuals().dark_mode {
                        (
                            egui::Color32::from_rgb(75, 58, 97),
                            egui::Color32::from_rgb(237, 218, 255),
                        )
                    } else {
                        (
                            egui::Color32::from_rgb(237, 228, 255),
                            egui::Color32::from_rgb(89, 54, 143),
                        )
                    };
                    ui.painter().circle_filled(rect.center(), 19., bg);
                    ui.painter().text(
                        rect.center(),
                        egui::Align2::CENTER_CENTER,
                        initials,
                        crate::components::heading(ui, 14.),
                        ink,
                    );
                    response.on_hover_text(format!("{}\n{}", account.email, t(lang, key)));
                    if ui.available_width() > 315. {
                        let mut job = egui::text::LayoutJob::simple_singleline(
                            name.to_owned(),
                            crate::components::heading(ui, 14.),
                            palette.text_primary,
                        );
                        job.wrap = egui::text::TextWrapping::truncate_at_width(164.);
                        let galley = ui.painter().layout_job(job);
                        ui.label(galley).on_hover_text(&account.email);
                        ui.add_space(8.);
                        ui.separator();
                        ui.add_space(8.);
                    }
                }
                if ui.available_width() > 124. || !connected {
                    ui.label(
                        RichText::new(t(lang, key))
                            .size(13.)
                            .color(palette.text_secondary),
                    );
                    let (dot, _) =
                        ui.allocate_exact_size(egui::Vec2::splat(8.), egui::Sense::hover());
                    ui.painter().circle_filled(dot.center(), 4., tone.fg);
                }
            });
        });
    }

    fn render_workspace(
        &mut self,
        ui: &mut Ui,
        snapshot: &crate::dbus_bridge::DaemonSnapshot,
        scroll_offset: Option<f32>,
    ) {
        let palette = self.palette;
        let lang = self.config.language;
        let account_id = self.files_view.ensure_active_account(snapshot);
        let account = snapshot
            .accounts
            .iter()
            .find(|a| Some(&a.account_id) == account_id.as_ref());
        let compact = ui.available_width() < 930.0;
        let narrow = ui.available_width() < 680.0;
        let padding = if narrow {
            14
        } else if ui.available_width() > 1020.0 {
            32
        } else {
            22
        };
        egui::Panel::left("nav_sidebar")
            .resizable(false)
            .exact_size(if compact {
                68.0
            } else {
                Spacing::SIDEBAR_WIDTH
            })
            .frame(
                Frame::new()
                    .fill(palette.bg_sidebar)
                    .inner_margin(Margin::symmetric(if compact { 10 } else { 12 }, 14)),
            )
            .show(ui, |ui| {
                let popup = compact || ui.available_height() < 615.;
                let reserved = if popup { 48. } else { 116. };
                egui::ScrollArea::vertical()
                    .max_height((ui.available_height() - reserved).max(60.))
                    .id_salt("destinations")
                    .show(ui, |ui| self.render_sidebar(ui, compact));
                ui.add_space((ui.available_height() - reserved).max(0.));
                let mut quota = |ui: &mut Ui| {
                    render_quota_card(
                        ui,
                        palette,
                        lang,
                        snapshot,
                        &self.bridge,
                        &mut self.files_view,
                    );
                };
                if popup {
                    let button = crate::icons::action(
                        ui,
                        IconKind::Disk,
                        t(lang, TextKey::LocalStorage),
                        false,
                    );
                    egui::Popup::menu(&button).show(|ui| {
                        ui.set_width(222.);
                        quota(ui);
                    });
                } else {
                    ui.separator();
                    quota(ui);
                }
            });
        egui::CentralPanel::default()
            .frame(Frame::new().fill(palette.bg_canvas).inner_margin(Margin {
                left: 0,
                right: 12,
                top: 12,
                bottom: 12,
            }))
            .show(ui, |ui| {
                Frame::new()
                    .fill(palette.bg_surface)
                    .corner_radius(22)
                    .inner_margin(padding)
                    .show(ui, |ui| {
                        ui.set_min_size(ui.available_size());
                        self.render_header(ui, narrow, account, snapshot.connected);
                        ui.add_space(if narrow { 8.0 } else { 14.0 });
                        egui::ScrollArea::vertical()
                            .id_salt((
                                self.active_view as u8,
                                (self.active_view == NavView::Settings)
                                    .then_some(self.settings_page),
                            ))
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                self.render_active_view(ui, snapshot, scroll_offset);
                            });
                    });
            });
    }

    fn render_active_view(
        &mut self,
        ui: &mut Ui,
        snapshot: &crate::dbus_bridge::DaemonSnapshot,
        scroll_offset: Option<f32>,
    ) {
        let palette = self.palette;
        let lang = self.config.language;

        self.files_view.poll_upload(
            self.active_view == NavView::MyFiles && snapshot.connected,
            &self.bridge,
        );
        match self.active_view {
            NavView::Overview => self.render_overview(ui, snapshot),
            NavView::MyFiles => render_files_view(
                ui,
                palette,
                lang,
                CloudViewKind::MyFiles,
                snapshot,
                &self.bridge,
                &mut self.files_view,
                scroll_offset,
            ),
            NavView::Shared => render_files_view(
                ui,
                palette,
                lang,
                CloudViewKind::Shared,
                snapshot,
                &self.bridge,
                &mut self.files_view,
                scroll_offset,
            ),
            NavView::Recents => render_files_view(
                ui,
                palette,
                lang,
                CloudViewKind::Recents,
                snapshot,
                &self.bridge,
                &mut self.files_view,
                scroll_offset,
            ),
            NavView::Starred => render_files_view(
                ui,
                palette,
                lang,
                CloudViewKind::Starred,
                snapshot,
                &self.bridge,
                &mut self.files_view,
                scroll_offset,
            ),
            NavView::Trash => render_files_view(
                ui,
                palette,
                lang,
                CloudViewKind::Trash,
                snapshot,
                &self.bridge,
                &mut self.files_view,
                scroll_offset,
            ),
            NavView::Sync => {
                render_sync_view(
                    ui,
                    palette,
                    lang,
                    snapshot,
                    &self.bridge,
                    &mut self.sync_view,
                );
            }
            NavView::Settings => {
                self.render_settings(ui, snapshot, scroll_offset);
            }
        }
    }
}

impl eframe::App for DesktopApp {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let painted = self.frames_painted.fetch_add(1, Ordering::SeqCst) + 1;
        if painted == 1 {
            let ms = u64::try_from(self.process_start.elapsed().as_millis()).unwrap_or(u64::MAX);
            self.cold_startup_ms.store(ms, Ordering::SeqCst);
            tracing::info!(
                cold_startup_ms = ms,
                backend = %self.backend_label,
                accesskit = cfg!(feature = "accesskit"),
                "first interactive frame painted"
            );
        }

        let has_input = ctx.input(|i| !i.events.is_empty() || i.pointer.has_pointer());
        if has_input {
            self.input_driven_frames.fetch_add(1, Ordering::SeqCst);
        }

        if matches!(self.audit_mode, AuditMode::Idle { .. }) && painted > 5 {
            tracing::debug!(
                painted,
                has_input,
                causes = ?ctx.repaint_causes(),
                "idle audit frame trace"
            );
        }

        let snapshot = self.bridge.snapshot();
        let resolved = ResolvedTheme::resolve(self.config.theme, snapshot.system_prefers_dark);
        if self.applied_theme != Some(resolved) {
            self.palette = apply_theme(&ctx, resolved);
            self.applied_theme = Some(resolved);
            // The root Ui was created before the portal or manual theme change.
            ui.set_style(ctx.global_style());
        }

        let scroll_offset = self.advance_scroll_stress(&ctx);
        let palette = self.palette;
        let lang = self.config.language;
        if (!snapshot.connected || snapshot.accounts.is_empty())
            && snapshot.sync_status.mass_delete_gates.is_empty()
            && matches!(self.audit_mode, AuditMode::None | AuditMode::Idle { .. })
        {
            self.active_view = NavView::Overview;
            if self.files_view.selected_account_id.is_some() {
                self.files_view = FilesViewState::new();
                self.sync_view = SyncViewState::new();
            }
            self.accounts_view.confirming_remove_id = None;
            self.render_welcome(ui, &snapshot);
            return;
        }
        if self.accounts_view.confirming_remove_id.is_none() {
            self.handle_keyboard_shortcuts(&ctx);
        }
        self.render_workspace(ui, &snapshot, scroll_offset);
        // Always surface blocking Mass-Deletion Safety Modal regardless of active view (`T-D01`).
        if self.active_view != NavView::Sync && !snapshot.sync_status.mass_delete_gates.is_empty() {
            render_mass_delete_modal(
                &ctx,
                palette,
                lang,
                &snapshot,
                &self.bridge,
                &mut self.sync_view,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dbus_bridge::DaemonSnapshot;

    #[test]
    fn overview_prioritizes_disconnection_and_pending_safety_gates() {
        let mut snapshot = DaemonSnapshot::default();
        snapshot.transfer_summary.network_online = true;
        snapshot.transfer_summary.active_count = 2;
        assert_eq!(
            DesktopApp::overview_title(&snapshot),
            TextKey::DaemonDisconnected
        );
        snapshot.connected = true;
        assert_eq!(
            DesktopApp::overview_title(&snapshot),
            TextKey::SyncManyFiles
        );
        snapshot.transfer_summary.active_count = 1;
        assert_eq!(DesktopApp::overview_title(&snapshot), TextKey::SyncOneFile);
        snapshot.sync_status.pending_mass_deletions = 1;
        assert_eq!(
            DesktopApp::overview_title(&snapshot),
            TextKey::SyncAttention
        );
        snapshot.sync_status.pending_mass_deletions = 0;
        snapshot.transfer_summary.active_count = 0;
        snapshot.sync_status.roots_total = 1;
        snapshot.sync_status.roots_paused = 1;
        assert_eq!(DesktopApp::overview_title(&snapshot), TextKey::BadgePaused);
        snapshot.sync_status.roots_paused = 0;
        assert_eq!(
            DesktopApp::overview_title(&snapshot),
            TextKey::SyncAutomatic
        );
    }
}
