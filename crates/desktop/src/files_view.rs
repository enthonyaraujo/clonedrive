use crate::components::{status_badge, surface_card};
use crate::dbus_bridge::{DaemonCommand, DaemonSnapshot, DbusBridge};
use crate::icons::{IconKind, paint_icon};
use crate::theme::{Palette, Radius, Spacing};
use clonedrive_core::{Language, TextKey, t};
use clonedrive_ipc::{DriveNodeDto, StorageQuotaDto};
use egui::{CornerRadius, Frame, Key, Margin, Modifiers, RichText, Stroke, Ui};
use std::collections::HashMap;
use std::sync::Arc;

/// View layout mode (`FM-03`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FilesLayoutMode {
    List,
    Grid,
}

/// Sort column for the cloud file browser (`FM-02`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SortColumn {
    Name,
    Modified,
    Size,
    MimeType,
}

/// Active inspector tab when a file is selected (`FM-11`, `FM-12`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum InspectorTab {
    Properties,
    Revisions,
    Sharing,
}

/// Active modal dialog state for cloud file manager actions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum FileDialog {
    None,
    NewFolder {
        name: String,
    },
    Rename {
        file_id: String,
        new_name: String,
    },
    Move {
        file_id: String,
        target_parent_id: String,
    },
    Copy {
        file_id: String,
        target_parent_id: String,
        new_name: String,
    },
    ConfirmPermanentDelete {
        file_id: String,
        name: String,
    },
    ExportWorkspace {
        file_id: String,
        name: String,
        mime_type: String,
        export_mime: String,
        dest_path: String,
    },
    Download {
        file_id: String,
        dest_path: String,
    },
    Upload {
        local_path: String,
    },
}

/// Which cloud file view is currently being displayed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CloudViewKind {
    MyFiles,
    Shared,
    Recents,
    Starred,
    Trash,
}

impl CloudViewKind {
    const fn dbus_view_name(self) -> Option<&'static str> {
        match self {
            Self::MyFiles => None,
            Self::Shared => Some("shared"),
            Self::Recents => Some("recents"),
            Self::Starred => Some("starred"),
            Self::Trash => Some("trash"),
        }
    }
}

/// Mutable UI state for the native `egui` Cloud File Manager (`T3.3`).
#[allow(clippy::struct_excessive_bools)]
pub(crate) struct FilesViewState {
    pub(crate) selected_account_id: Option<String>,
    pub(crate) active_drive_id: String,
    pub(crate) breadcrumbs: Vec<(String, String)>,
    pub(crate) layout_mode: FilesLayoutMode,
    pub(crate) sort_col: SortColumn,
    pub(crate) sort_asc: bool,
    pub(crate) search_query: String,
    pub(crate) search_local_only: bool,
    pub(crate) focus_search_next_frame: bool,
    pub(crate) selected_file_id: Option<String>,
    pub(crate) inspector_open: bool,
    pub(crate) inspector_tab: InspectorTab,
    pub(crate) dialog: FileDialog,
    pub(crate) new_perm_role: String,
    pub(crate) new_perm_type: String,
    pub(crate) new_perm_target: String,
    pub(crate) new_perm_expansive: bool,
    last_loaded_key: Option<String>,
    quota_requested: Option<String>,
    /// Optional synthetic dataset strictly for `--audit-files-10k` (`TS-02`/`TS-04`) benchmarking.
    pub(crate) bench_items: Option<Arc<Vec<DriveNodeDto>>>,
    cached_key: Option<(u64, usize, String, SortColumn, bool)>,
    cached_visible_indices: Arc<Vec<usize>>,
    cached_duplicate_names: Arc<HashMap<String, usize>>,
}

impl FilesViewState {
    pub(crate) fn new() -> Self {
        Self {
            selected_account_id: None,
            active_drive_id: "my_drive".to_owned(),
            breadcrumbs: vec![("root".to_owned(), "My Drive".to_owned())],
            layout_mode: FilesLayoutMode::List,
            sort_col: SortColumn::Name,
            sort_asc: true,
            search_query: String::new(),
            search_local_only: false,
            focus_search_next_frame: false,
            selected_file_id: None,
            inspector_open: false,
            inspector_tab: InspectorTab::Properties,
            dialog: FileDialog::None,
            new_perm_role: "reader".to_owned(),
            new_perm_type: "user".to_owned(),
            new_perm_target: String::new(),
            new_perm_expansive: false,
            last_loaded_key: None,
            quota_requested: None,
            bench_items: None,
            cached_key: None,
            cached_visible_indices: Arc::new(Vec::new()),
            cached_duplicate_names: Arc::new(HashMap::new()),
        }
    }

    pub(crate) fn current_folder_id(&self) -> &str {
        self.breadcrumbs
            .last()
            .map_or("root", |(id, _)| id.as_str())
    }

    pub(crate) fn ensure_active_account(&mut self, snapshot: &DaemonSnapshot) -> Option<String> {
        if let Some(ref current) = self.selected_account_id
            && snapshot.accounts.iter().any(|a| &a.account_id == current)
        {
            return Some(current.clone());
        }
        if self.selected_account_id.is_some() {
            *self = Self::new();
        }
        let first = snapshot.accounts.first().map(|a| a.account_id.clone());
        self.selected_account_id.clone_from(&first);
        first
    }

    pub(crate) fn trigger_load(
        &mut self,
        view: CloudViewKind,
        account_id: &str,
        refresh: bool,
        bridge: &DbusBridge,
    ) {
        let key = format!(
            "{account_id}:{view:?}:{}:{}",
            self.active_drive_id,
            self.current_folder_id()
        );
        self.last_loaded_key = Some(key);

        if let Some(dbus_view) = view.dbus_view_name() {
            bridge.send(DaemonCommand::LoadView {
                account_id: account_id.to_owned(),
                view_kind: dbus_view.to_owned(),
                refresh,
            });
        } else {
            bridge.send(DaemonCommand::LoadFolder {
                account_id: account_id.to_owned(),
                drive_id: self.active_drive_id.clone(),
                folder_id: self.current_folder_id().to_owned(),
                refresh,
            });
        }
    }

    fn ensure_loaded(&mut self, view: CloudViewKind, account_id: &str, bridge: &DbusBridge) {
        let key = format!(
            "{account_id}:{view:?}:{}:{}",
            self.active_drive_id,
            self.current_folder_id()
        );
        if self.last_loaded_key.as_deref() != Some(key.as_str()) {
            bridge.send(DaemonCommand::LoadSharedDrives {
                account_id: account_id.to_owned(),
                refresh: false,
            });
            self.trigger_load(view, account_id, false, bridge);
        }
    }
}

/// Renders the Cloud Storage Quota progress bar card on the Overview screen (`AUTH-07`).
pub(crate) fn render_quota_card(
    ui: &mut Ui,
    palette: Palette,
    lang: Language,
    snapshot: &DaemonSnapshot,
    bridge: &DbusBridge,
    state: &mut FilesViewState,
) {
    surface_card(ui, palette, |ui| {
        ui.set_width(ui.available_width());
        let Some(account_id) = state.ensure_active_account(snapshot) else {
            ui.label(t(lang, TextKey::QuotaNoAccount));
            return;
        };
        let result = snapshot.quota.as_ref().filter(|(id, _)| *id == account_id);
        let mut refresh = false;
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(t(lang, TextKey::QuotaCardTitle))
                    .size(16.0)
                    .strong(),
            );
            refresh = ui
                .add_enabled(
                    result.is_some(),
                    egui::Button::new(t(lang, TextKey::ActionRefresh)),
                )
                .clicked();
        });
        if refresh || state.quota_requested.as_deref() != Some(&account_id) {
            state.quota_requested = Some(account_id.clone());
            bridge.send(DaemonCommand::LoadQuota {
                account_id: account_id.clone(),
                refresh,
            });
        }
        if let Some(account) = snapshot
            .accounts
            .iter()
            .find(|a| a.account_id == account_id)
        {
            ui.label(RichText::new(&account.email).color(palette.text_secondary));
        }
        match result {
            Some((_, Some(quota))) => render_quota_bar(ui, palette, lang, quota),
            Some((_, None)) => {
                ui.colored_label(palette.error.fg, t(lang, TextKey::QuotaError));
            }
            None => {
                ui.label(t(lang, TextKey::QuotaLoading));
            }
        }
    });
}

fn render_quota_bar(ui: &mut Ui, palette: Palette, lang: Language, quota: &StorageQuotaDto) {
    let frac = if quota.has_limit && quota.limit_bytes > 0 {
        (quota.usage_bytes as f32 / quota.limit_bytes as f32).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let bar_text = if quota.has_limit && quota.limit_bytes > 0 {
        format!(
            "{} / {} ({:.1}%)",
            format_bytes(quota.usage_bytes),
            format_bytes(quota.limit_bytes),
            frac * 100.0
        )
    } else {
        format!(
            "{} · {}",
            format_bytes(quota.usage_bytes),
            t(lang, TextKey::QuotaUnlimited)
        )
    };

    ui.label(bar_text);
    if quota.has_limit && quota.limit_bytes > 0 {
        ui.add(
            egui::ProgressBar::new(frac)
                .fill(palette.accent)
                .desired_height(7.0),
        );
    }
    ui.add_space(Spacing::XS);
    ui.label(
        RichText::new(format!(
            "Drive: {} · {}: {}",
            format_bytes(quota.usage_in_drive_bytes),
            t(lang, TextKey::NavTrash),
            format_bytes(quota.usage_in_trash_bytes),
        ))
        .size(12.0)
        .color(palette.text_secondary),
    );
}

/// Renders the full native `egui` Cloud File Manager view (`T3.3`).
#[allow(clippy::too_many_lines, clippy::too_many_arguments)]
pub(crate) fn render_files_view(
    ui: &mut Ui,
    palette: Palette,
    lang: Language,
    view: CloudViewKind,
    snapshot: &DaemonSnapshot,
    bridge: &DbusBridge,
    state: &mut FilesViewState,
    bench_scroll_offset: Option<f32>,
) {
    let bench_mode = state.bench_items.is_some();
    let account_id = if bench_mode {
        "bench-account".to_owned()
    } else if let Some(id) = state.ensure_active_account(snapshot) {
        if state.active_drive_id == "my_drive"
            && let Some((_, name)) = state.breadcrumbs.first_mut()
        {
            t(lang, TextKey::FilesMyDriveRoot).clone_into(name);
        }
        state.ensure_loaded(view, &id, bridge);
        id
    } else {
        surface_card(ui, palette, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                RichText::new(t(lang, TextKey::FilesNoAccountHint))
                    .size(13.5)
                    .color(palette.text_secondary),
            );
        });
        return;
    };

    if !bench_mode && snapshot.files_account.as_deref() != Some(&account_id) {
        if let Some(Err(message)) = &snapshot.files_feedback {
            ui.colored_label(palette.error.fg, message);
            if ui.button(t(lang, TextKey::ActionRefresh)).clicked() {
                state.last_loaded_key = None;
                state.ensure_loaded(view, &account_id, bridge);
            }
        } else {
            ui.label(t(lang, TextKey::FilesLoading));
        }
        return;
    }
    let bench_arc = state.bench_items.as_ref().map(Arc::clone);
    let source_items: &[DriveNodeDto] = bench_arc
        .as_deref()
        .map_or(snapshot.file_items.as_slice(), Vec::as_slice);

    let revision = if bench_mode {
        u64::MAX
    } else {
        snapshot.files_revision
    };
    let cache_key = (
        revision,
        source_items.len(),
        state.search_query.clone(),
        state.sort_col,
        state.sort_asc,
    );
    if state.cached_key.as_ref() != Some(&cache_key) {
        state.cached_visible_indices = Arc::new(compute_visible_indices(
            source_items,
            &state.search_query,
            state.sort_col,
            state.sort_asc,
        ));
        state.cached_duplicate_names = Arc::new(detect_duplicate_names(source_items));
        state.cached_key = Some(cache_key);
    }
    let visible_indices = Arc::clone(&state.cached_visible_indices);
    let duplicate_names = Arc::clone(&state.cached_duplicate_names);

    handle_files_keyboard(
        ui.ctx(),
        view,
        &account_id,
        source_items,
        &visible_indices,
        state,
        bridge,
    );

    render_toolbar(
        ui,
        palette,
        lang,
        view,
        &account_id,
        snapshot,
        state,
        bridge,
    );
    ui.add_space(Spacing::SM);

    if view == CloudViewKind::MyFiles {
        render_breadcrumbs(ui, palette, &account_id, state, bridge);
        ui.add_space(Spacing::SM);
    }

    render_feedback_and_prompts(ui, palette, lang, &account_id, snapshot, bridge);

    if let Some(selected_item) = state
        .selected_file_id
        .as_deref()
        .and_then(|id| source_items.iter().find(|it| it.file_id == id))
        .cloned()
    {
        render_selection_action_bar(
            ui,
            palette,
            lang,
            view,
            &account_id,
            &selected_item,
            state,
            bridge,
        );
        ui.add_space(Spacing::SM);
    }

    render_active_dialog(ui, palette, lang, &account_id, state, bridge);

    // Main virtualized listing + optional inspector side panel
    let inspector_width = if state.inspector_open { 320.0 } else { 0.0 };
    let list_width = (ui.available_width() - inspector_width - Spacing::MD).max(320.0);

    ui.horizontal_top(|ui| {
        ui.vertical(|ui| {
            ui.set_width(list_width);
            if snapshot.files_loading && !bench_mode {
                ui.label(t(lang, TextKey::FilesLoading));
                if visible_indices.is_empty() {
                    return;
                }
                ui.add_space(Spacing::SM);
            }
            if visible_indices.is_empty() {
                surface_card(ui, palette, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(
                        RichText::new(t(lang, TextKey::FilesEmptyFolder))
                            .size(13.0)
                            .color(palette.text_muted),
                    );
                });
            } else {
                match state.layout_mode {
                    FilesLayoutMode::List => render_virtual_list(
                        ui,
                        palette,
                        view,
                        &account_id,
                        source_items,
                        &visible_indices,
                        &duplicate_names,
                        state,
                        bridge,
                        bench_scroll_offset,
                    ),
                    FilesLayoutMode::Grid => render_virtual_grid(
                        ui,
                        palette,
                        view,
                        &account_id,
                        source_items,
                        &visible_indices,
                        &duplicate_names,
                        state,
                        bridge,
                        bench_scroll_offset,
                    ),
                }
            }
        });

        if state.inspector_open
            && let Some(selected_item) = state
                .selected_file_id
                .as_deref()
                .and_then(|id| source_items.iter().find(|it| it.file_id == id))
                .cloned()
        {
            ui.add_space(Spacing::MD);
            ui.vertical(|ui| {
                ui.set_width(inspector_width);
                render_inspector_panel(
                    ui,
                    palette,
                    lang,
                    &account_id,
                    &selected_item,
                    snapshot,
                    state,
                    bridge,
                );
            });
        }
    });

    ui.add_space(Spacing::SM);
    ui.label(
        RichText::new(t(lang, TextKey::FilesShortcutsHint))
            .size(11.5)
            .color(palette.text_muted),
    );
}

#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
fn render_toolbar(
    ui: &mut Ui,
    palette: Palette,
    lang: Language,
    view: CloudViewKind,
    account_id: &str,
    snapshot: &DaemonSnapshot,
    state: &mut FilesViewState,
    bridge: &DbusBridge,
) {
    surface_card(ui, palette, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_wrapped(|ui| {
            // Account switcher
            if snapshot.accounts.len() > 1 {
                ui.label(
                    RichText::new(format!("{}:", t(lang, TextKey::FilesAccountLabel)))
                        .size(12.0)
                        .color(palette.text_muted),
                );
                let active_label = snapshot
                    .accounts
                    .iter()
                    .find(|a| a.account_id == account_id)
                    .map_or(account_id, |a| a.email.as_str());
                egui::ComboBox::from_id_salt("files_account_combo")
                    .selected_text(active_label)
                    .show_ui(ui, |ui| {
                        for acct in &snapshot.accounts {
                            if ui
                                .selectable_label(acct.account_id == account_id, &acct.email)
                                .clicked()
                            {
                                *state = FilesViewState::new();
                                state.selected_account_id = Some(acct.account_id.clone());
                                state.ensure_loaded(view, &acct.account_id, bridge);
                            }
                        }
                    });
            }

            // Shared Drive selector when in My Files (`FM-10`)
            if view == CloudViewKind::MyFiles && !snapshot.shared_drives.is_empty() {
                ui.label(
                    RichText::new(format!("{}:", t(lang, TextKey::FilesSharedDriveLabel)))
                        .size(12.0)
                        .color(palette.text_muted),
                );
                let drive_label = if state.active_drive_id == "my_drive" {
                    t(lang, TextKey::FilesMyDriveRoot)
                } else {
                    snapshot
                        .shared_drives
                        .iter()
                        .find(|d| d.drive_id == state.active_drive_id)
                        .map_or(state.active_drive_id.as_str(), |d| d.name.as_str())
                };
                egui::ComboBox::from_id_salt("files_drive_combo")
                    .selected_text(drive_label)
                    .show_ui(ui, |ui| {
                        if ui
                            .selectable_label(
                                state.active_drive_id == "my_drive",
                                t(lang, TextKey::FilesMyDriveRoot),
                            )
                            .clicked()
                        {
                            "my_drive".clone_into(&mut state.active_drive_id);
                            state.breadcrumbs = vec![(
                                "root".to_owned(),
                                t(lang, TextKey::FilesMyDriveRoot).to_owned(),
                            )];
                            state.trigger_load(view, account_id, false, bridge);
                        }
                        for drv in &snapshot.shared_drives {
                            if ui
                                .selectable_label(state.active_drive_id == drv.drive_id, &drv.name)
                                .clicked()
                            {
                                state.active_drive_id.clone_from(&drv.drive_id);
                                state.breadcrumbs = vec![(drv.drive_id.clone(), drv.name.clone())];
                                state.trigger_load(view, account_id, false, bridge);
                            }
                        }
                    });
            }

            // Hybrid search bar (`FM-02`)
            let search_resp = ui.add(
                egui::TextEdit::singleline(&mut state.search_query)
                    .desired_width(210.0)
                    .hint_text(t(lang, TextKey::FilesSearchPlaceholder)),
            );
            if state.focus_search_next_frame {
                search_resp.request_focus();
                state.focus_search_next_frame = false;
            }
            ui.checkbox(
                &mut state.search_local_only,
                t(lang, TextKey::FilesSearchLocal),
            );
            if ui.button(t(lang, TextKey::FilesSearchRemote)).clicked()
                && !state.search_query.trim().is_empty()
            {
                bridge.send(DaemonCommand::SearchFiles {
                    account_id: account_id.to_owned(),
                    query: state.search_query.clone(),
                    local_only: state.search_local_only,
                });
            }

            // List / Grid toggle (`FM-03`)
            ui.selectable_value(
                &mut state.layout_mode,
                FilesLayoutMode::List,
                t(lang, TextKey::FilesViewList),
            );
            ui.selectable_value(
                &mut state.layout_mode,
                FilesLayoutMode::Grid,
                t(lang, TextKey::FilesViewGrid),
            );

            // Sort selector
            egui::ComboBox::from_id_salt("files_sort_combo")
                .selected_text(sort_label(lang, state.sort_col))
                .show_ui(ui, |ui| {
                    ui.selectable_value(
                        &mut state.sort_col,
                        SortColumn::Name,
                        t(lang, TextKey::FilesSortName),
                    );
                    ui.selectable_value(
                        &mut state.sort_col,
                        SortColumn::Modified,
                        t(lang, TextKey::FilesSortModified),
                    );
                    ui.selectable_value(
                        &mut state.sort_col,
                        SortColumn::Size,
                        t(lang, TextKey::FilesSortSize),
                    );
                    ui.selectable_value(
                        &mut state.sort_col,
                        SortColumn::MimeType,
                        t(lang, TextKey::FilesSortType),
                    );
                });
            if ui
                .button(if state.sort_asc { "A-Z" } else { "Z-A" })
                .clicked()
            {
                state.sort_asc = !state.sort_asc;
            }

            if view == CloudViewKind::MyFiles {
                if ui.button(t(lang, TextKey::FilesNewFolder)).clicked() {
                    state.dialog = FileDialog::NewFolder {
                        name: String::new(),
                    };
                }
                if ui.button(t(lang, TextKey::FilesUpload)).clicked() {
                    state.dialog = FileDialog::Upload {
                        local_path: String::new(),
                    };
                }
            }
            if ui.button(t(lang, TextKey::ActionRefresh)).clicked() {
                state.trigger_load(view, account_id, true, bridge);
            }
        });
    });
}

fn render_breadcrumbs(
    ui: &mut Ui,
    palette: Palette,
    account_id: &str,
    state: &mut FilesViewState,
    bridge: &DbusBridge,
) {
    ui.horizontal_wrapped(|ui| {
        let mut jump_to: Option<usize> = None;
        for (idx, (_, label)) in state.breadcrumbs.iter().enumerate() {
            if idx > 0 {
                ui.label(RichText::new("/").color(palette.text_muted));
            }
            if ui.link(RichText::new(label).size(12.5)).clicked() {
                jump_to = Some(idx);
            }
        }
        if let Some(idx) = jump_to {
            state.breadcrumbs.truncate(idx + 1);
            state.selected_file_id = None;
            state.trigger_load(CloudViewKind::MyFiles, account_id, false, bridge);
        }
    });
}

fn render_feedback_and_prompts(
    ui: &mut Ui,
    palette: Palette,
    lang: Language,
    account_id: &str,
    snapshot: &DaemonSnapshot,
    bridge: &DbusBridge,
) {
    if let Some(ref fb) = snapshot.files_feedback {
        let (msg, color) = match fb {
            Ok(ok) => (ok.as_str(), palette.synced.fg),
            Err(err) => (err.as_str(), palette.error.fg),
        };
        ui.horizontal(|ui| {
            ui.label(RichText::new(msg).size(12.5).color(color));
            if ui.small_button("x").clicked() {
                bridge.send(DaemonCommand::ClearFilePrompts);
            }
        });
        ui.add_space(Spacing::XS);
    }

    if let Some((ref file_id, ref dest_path)) = snapshot.pending_abuse_consent {
        surface_card(ui, palette, |ui| {
            ui.label(
                RichText::new(t(lang, TextKey::FilesAbuseConsentTitle))
                    .strong()
                    .color(palette.conflict.fg),
            );
            ui.label(
                RichText::new(format!(
                    "File '{file_id}' was flagged by Google as malware/abusive. Confirm explicit consent to download to '{dest_path}'."
                ))
                .size(12.5)
                .color(palette.text_secondary),
            );
            ui.horizontal(|ui| {
                if ui
                    .button(t(lang, TextKey::FilesAbuseConsentConfirm))
                    .clicked()
                {
                    bridge.send(DaemonCommand::DownloadFile {
                        account_id: account_id.to_owned(),
                        file_id: file_id.clone(),
                        dest_path: dest_path.clone(),
                        acknowledge_abuse: true,
                    });
                }
                if ui.button(t(lang, TextKey::AccountsCancelButton)).clicked() {
                    bridge.send(DaemonCommand::ClearFilePrompts);
                }
            });
        });
        ui.add_space(Spacing::SM);
    }

    if let Some((ref url, ref reason)) = snapshot.pending_browser_fallback {
        surface_card(ui, palette, |ui| {
            ui.label(
                RichText::new(t(lang, TextKey::FilesBrowserFallbackNotice))
                    .size(12.5)
                    .color(palette.conflict.fg),
            );
            ui.label(RichText::new(reason).size(11.5).color(palette.text_muted));
            ui.horizontal(|ui| {
                if !url.is_empty() {
                    ui.label(RichText::new(url).monospace().size(11.5));
                }
                if ui.button(t(lang, TextKey::AccountsCancelButton)).clicked() {
                    bridge.send(DaemonCommand::ClearFilePrompts);
                }
            });
        });
        ui.add_space(Spacing::SM);
    }
}

#[allow(clippy::too_many_arguments)]
fn render_selection_action_bar(
    ui: &mut Ui,
    palette: Palette,
    lang: Language,
    view: CloudViewKind,
    account_id: &str,
    item: &DriveNodeDto,
    state: &mut FilesViewState,
    bridge: &DbusBridge,
) {
    surface_card(ui, palette, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(&item.name)
                    .strong()
                    .size(13.0)
                    .color(palette.text_primary),
            );

            if view == CloudViewKind::Trash {
                if ui.button(t(lang, TextKey::FilesRestore)).clicked() {
                    bridge.send(DaemonCommand::RestoreFile {
                        account_id: account_id.to_owned(),
                        file_id: item.file_id.clone(),
                    });
                }
                if ui.button(t(lang, TextKey::FilesDeletePermanent)).clicked() {
                    state.dialog = FileDialog::ConfirmPermanentDelete {
                        file_id: item.file_id.clone(),
                        name: item.name.clone(),
                    };
                }
            } else {
                if item.is_workspace_doc {
                    if ui.button(t(lang, TextKey::FilesOpenBrowser)).clicked() {
                        bridge.send(DaemonCommand::OpenInBrowser {
                            account_id: account_id.to_owned(),
                            file_id: item.file_id.clone(),
                        });
                    }
                    if ui.button(t(lang, TextKey::FilesExportWorkspace)).clicked() {
                        state.dialog = FileDialog::ExportWorkspace {
                            file_id: item.file_id.clone(),
                            name: item.sanitized_name.clone(),
                            mime_type: item.mime_type.clone(),
                            export_mime: "application/pdf".to_owned(),
                            dest_path: format!("/tmp/{}.pdf", item.sanitized_name),
                        };
                    }
                } else if !item.is_folder && ui.button(t(lang, TextKey::FilesDownload)).clicked() {
                    state.dialog = FileDialog::Download {
                        file_id: item.file_id.clone(),
                        dest_path: format!("/tmp/{}", item.sanitized_name),
                    };
                }

                if item.can_rename && ui.button(t(lang, TextKey::FilesRename)).clicked() {
                    state.dialog = FileDialog::Rename {
                        file_id: item.file_id.clone(),
                        new_name: item.name.clone(),
                    };
                }
                if item.can_move && ui.button(t(lang, TextKey::FilesMove)).clicked() {
                    state.dialog = FileDialog::Move {
                        file_id: item.file_id.clone(),
                        target_parent_id: "root".to_owned(),
                    };
                }
                if !item.is_folder && ui.button(t(lang, TextKey::FilesCopy)).clicked() {
                    state.dialog = FileDialog::Copy {
                        file_id: item.file_id.clone(),
                        target_parent_id: state.current_folder_id().to_owned(),
                        new_name: format!("Copy of {}", item.name),
                    };
                }

                let star_label = if item.starred {
                    t(lang, TextKey::FilesUnstar)
                } else {
                    t(lang, TextKey::FilesStar)
                };
                if ui.button(star_label).clicked() {
                    bridge.send(DaemonCommand::SetStarred {
                        account_id: account_id.to_owned(),
                        file_id: item.file_id.clone(),
                        starred: !item.starred,
                    });
                }
                if item.can_trash && ui.button(t(lang, TextKey::FilesTrash)).clicked() {
                    bridge.send(DaemonCommand::TrashFile {
                        account_id: account_id.to_owned(),
                        file_id: item.file_id.clone(),
                    });
                }
            }

            if ui.button(t(lang, TextKey::FilesProperties)).clicked() {
                state.inspector_open = !state.inspector_open;
                if state.inspector_open {
                    bridge.send(DaemonCommand::LoadInspector {
                        account_id: account_id.to_owned(),
                        file_id: item.file_id.clone(),
                    });
                }
            }
        });
    });
}

#[allow(clippy::too_many_lines)]
fn render_active_dialog(
    ui: &mut Ui,
    palette: Palette,
    lang: Language,
    account_id: &str,
    state: &mut FilesViewState,
    bridge: &DbusBridge,
) {
    if state.dialog == FileDialog::None {
        return;
    }

    let mut close = false;
    let current_parent = state.current_folder_id().to_owned();
    surface_card(ui, palette, |ui| {
        ui.set_width(ui.available_width());
        match &mut state.dialog {
            FileDialog::None => {}
            FileDialog::NewFolder { name } => {
                ui.label(RichText::new(t(lang, TextKey::FilesNewFolder)).strong());
                ui.text_edit_singleline(name);
                ui.horizontal(|ui| {
                    if ui.button(t(lang, TextKey::FilesNewFolder)).clicked()
                        && !name.trim().is_empty()
                    {
                        bridge.send(DaemonCommand::CreateFolder {
                            account_id: account_id.to_owned(),
                            parent_id: current_parent,
                            name: name.trim().to_owned(),
                        });
                        close = true;
                    }
                    if ui.button(t(lang, TextKey::AccountsCancelButton)).clicked() {
                        close = true;
                    }
                });
            }
            FileDialog::Rename { file_id, new_name } => {
                ui.label(RichText::new(t(lang, TextKey::FilesRename)).strong());
                ui.text_edit_singleline(new_name);
                ui.horizontal(|ui| {
                    if ui.button(t(lang, TextKey::FilesRename)).clicked()
                        && !new_name.trim().is_empty()
                    {
                        bridge.send(DaemonCommand::RenameFile {
                            account_id: account_id.to_owned(),
                            file_id: file_id.clone(),
                            new_name: new_name.trim().to_owned(),
                        });
                        close = true;
                    }
                    if ui.button(t(lang, TextKey::AccountsCancelButton)).clicked() {
                        close = true;
                    }
                });
            }
            FileDialog::Move {
                file_id,
                target_parent_id,
            } => {
                ui.label(RichText::new(t(lang, TextKey::FilesMove)).strong());
                ui.horizontal(|ui| {
                    ui.label("Target folder ID:");
                    ui.text_edit_singleline(target_parent_id);
                });
                ui.horizontal(|ui| {
                    if ui.button(t(lang, TextKey::FilesMove)).clicked()
                        && !target_parent_id.trim().is_empty()
                    {
                        bridge.send(DaemonCommand::MoveFile {
                            account_id: account_id.to_owned(),
                            file_id: file_id.clone(),
                            target_parent_id: target_parent_id.trim().to_owned(),
                        });
                        close = true;
                    }
                    if ui.button(t(lang, TextKey::AccountsCancelButton)).clicked() {
                        close = true;
                    }
                });
            }
            FileDialog::Copy {
                file_id,
                target_parent_id,
                new_name,
            } => {
                ui.label(RichText::new(t(lang, TextKey::FilesCopy)).strong());
                ui.horizontal(|ui| {
                    ui.label("Name:");
                    ui.text_edit_singleline(new_name);
                });
                ui.horizontal(|ui| {
                    ui.label("Target folder ID:");
                    ui.text_edit_singleline(target_parent_id);
                });
                ui.horizontal(|ui| {
                    if ui.button(t(lang, TextKey::FilesCopy)).clicked() {
                        bridge.send(DaemonCommand::CopyFile {
                            account_id: account_id.to_owned(),
                            file_id: file_id.clone(),
                            target_parent_id: target_parent_id.trim().to_owned(),
                            new_name: new_name.trim().to_owned(),
                        });
                        close = true;
                    }
                    if ui.button(t(lang, TextKey::AccountsCancelButton)).clicked() {
                        close = true;
                    }
                });
            }
            FileDialog::ConfirmPermanentDelete { file_id, name } => {
                ui.label(
                    RichText::new(t(lang, TextKey::FilesConfirmPermanentDelete))
                        .strong()
                        .color(palette.error.fg),
                );
                ui.label(RichText::new(name.as_str()).monospace());
                ui.horizontal(|ui| {
                    if ui.button(t(lang, TextKey::FilesDeletePermanent)).clicked() {
                        bridge.send(DaemonCommand::DeletePermanent {
                            account_id: account_id.to_owned(),
                            file_id: file_id.clone(),
                            confirmed_trash_delete: true,
                        });
                        close = true;
                    }
                    if ui.button(t(lang, TextKey::AccountsCancelButton)).clicked() {
                        close = true;
                    }
                });
            }
            FileDialog::ExportWorkspace {
                file_id,
                name,
                mime_type,
                export_mime,
                dest_path,
            } => {
                ui.label(
                    RichText::new(format!(
                        "{} — {name} ({mime_type})",
                        t(lang, TextKey::FilesExportWorkspace)
                    ))
                    .strong(),
                );
                ui.horizontal(|ui| {
                    ui.label("MIME:");
                    ui.selectable_value(export_mime, "application/pdf".to_owned(), "PDF");
                    ui.selectable_value(
                        export_mime,
                        "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
                            .to_owned(),
                        "DOCX",
                    );
                    ui.selectable_value(
                        export_mime,
                        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
                            .to_owned(),
                        "XLSX",
                    );
                    ui.selectable_value(export_mime, "text/csv".to_owned(), "CSV");
                });
                ui.horizontal(|ui| {
                    ui.label("Output path:");
                    ui.text_edit_singleline(dest_path);
                });
                ui.horizontal(|ui| {
                    if ui.button(t(lang, TextKey::FilesExportWorkspace)).clicked()
                        && !dest_path.trim().is_empty()
                    {
                        bridge.send(DaemonCommand::ExportWorkspace {
                            account_id: account_id.to_owned(),
                            file_id: file_id.clone(),
                            export_mime: export_mime.clone(),
                            dest_path: dest_path.trim().to_owned(),
                        });
                        close = true;
                    }
                    if ui.button(t(lang, TextKey::FilesOpenBrowser)).clicked() {
                        bridge.send(DaemonCommand::OpenInBrowser {
                            account_id: account_id.to_owned(),
                            file_id: file_id.clone(),
                        });
                        close = true;
                    }
                    if ui.button(t(lang, TextKey::AccountsCancelButton)).clicked() {
                        close = true;
                    }
                });
            }
            FileDialog::Download { file_id, dest_path } => {
                ui.label(RichText::new(t(lang, TextKey::FilesDownload)).strong());
                ui.horizontal(|ui| {
                    ui.label("Destination path:");
                    ui.text_edit_singleline(dest_path);
                });
                ui.horizontal(|ui| {
                    if ui.button(t(lang, TextKey::FilesDownload)).clicked()
                        && !dest_path.trim().is_empty()
                    {
                        bridge.send(DaemonCommand::DownloadFile {
                            account_id: account_id.to_owned(),
                            file_id: file_id.clone(),
                            dest_path: dest_path.trim().to_owned(),
                            acknowledge_abuse: false,
                        });
                        close = true;
                    }
                    if ui.button(t(lang, TextKey::AccountsCancelButton)).clicked() {
                        close = true;
                    }
                });
            }
            FileDialog::Upload { local_path } => {
                ui.label(RichText::new(t(lang, TextKey::FilesUpload)).strong());
                ui.horizontal(|ui| {
                    ui.label("Local file path:");
                    ui.text_edit_singleline(local_path);
                });
                ui.horizontal(|ui| {
                    if ui.button(t(lang, TextKey::FilesUpload)).clicked()
                        && !local_path.trim().is_empty()
                    {
                        bridge.send(DaemonCommand::UploadFile {
                            account_id: account_id.to_owned(),
                            parent_id: current_parent,
                            local_path: local_path.trim().to_owned(),
                        });
                        close = true;
                    }
                    if ui.button(t(lang, TextKey::AccountsCancelButton)).clicked() {
                        close = true;
                    }
                });
            }
        }
    });
    if close {
        state.dialog = FileDialog::None;
    }
    ui.add_space(Spacing::SM);
}

#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
fn render_virtual_list(
    ui: &mut Ui,
    palette: Palette,
    view: CloudViewKind,
    account_id: &str,
    items: &[DriveNodeDto],
    visible_indices: &[usize],
    duplicate_names: &HashMap<String, usize>,
    state: &mut FilesViewState,
    bridge: &DbusBridge,
    bench_scroll_offset: Option<f32>,
) {
    let mut scroll = egui::ScrollArea::vertical()
        .id_salt("cloud_files_virtual_list")
        .max_height(460.0)
        .auto_shrink([false, false]);
    if let Some(offset) = bench_scroll_offset {
        scroll = scroll.vertical_scroll_offset(offset);
    }

    let mut open_folder: Option<(String, String)> = None;
    let mut inspect_id: Option<String> = None;

    scroll.show_rows(ui, 32.0, visible_indices.len(), |ui, row_range| {
        for row_idx in row_range {
            let item = &items[visible_indices[row_idx]];
            let is_selected = state.selected_file_id.as_deref() == Some(item.file_id.as_str());
            let fill = if is_selected {
                palette.accent_tint
            } else if row_idx % 2 == 0 {
                palette.bg_surface
            } else {
                palette.bg_surface_elevated
            };

            let resp = Frame::new()
                .fill(fill)
                .stroke(if is_selected {
                    Stroke::new(1.0, palette.accent)
                } else {
                    Stroke::NONE
                })
                .corner_radius(CornerRadius::same(Radius::SM))
                .inner_margin(Margin::symmetric(10, 5))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        let icon = if item.is_folder {
                            IconKind::MyFiles
                        } else if item.starred {
                            IconKind::Starred
                        } else {
                            IconKind::Overview
                        };
                        paint_icon(
                            ui,
                            icon,
                            15.0,
                            if item.is_folder {
                                palette.accent
                            } else {
                                palette.text_secondary
                            },
                        );

                        let display_name = format_display_name(item, duplicate_names);
                        ui.label(
                            RichText::new(display_name)
                                .size(13.0)
                                .color(palette.text_primary),
                        );
                        if item.is_workspace_doc {
                            ui.label(
                                RichText::new("[Workspace]")
                                    .size(11.0)
                                    .color(palette.syncing.fg),
                            );
                        } else if item.is_shortcut {
                            ui.label(
                                RichText::new("[Shortcut]")
                                    .size(11.0)
                                    .color(palette.text_muted),
                            );
                        }

                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let size_label = if item.is_folder || item.is_workspace_doc {
                                "—".to_owned()
                            } else {
                                format_bytes(item.size_bytes)
                            };
                            ui.label(
                                RichText::new(size_label)
                                    .monospace()
                                    .size(11.5)
                                    .color(palette.text_secondary),
                            );
                            ui.add_space(Spacing::MD);
                            let mod_short = item
                                .modified_time
                                .get(..10)
                                .unwrap_or(item.modified_time.as_str());
                            ui.label(
                                RichText::new(mod_short)
                                    .monospace()
                                    .size(11.5)
                                    .color(palette.text_muted),
                            );
                        });
                    });
                })
                .response
                .interact(egui::Sense::click());

            if resp.clicked() {
                state.selected_file_id = Some(item.file_id.clone());
                if state.inspector_open {
                    inspect_id = Some(item.file_id.clone());
                }
            }
            if resp.double_clicked() {
                if item.is_folder && view == CloudViewKind::MyFiles {
                    open_folder = Some((item.file_id.clone(), item.name.clone()));
                } else {
                    state.selected_file_id = Some(item.file_id.clone());
                    state.inspector_open = true;
                    inspect_id = Some(item.file_id.clone());
                }
            }
        }
    });

    if let Some((fid, name)) = open_folder {
        state.breadcrumbs.push((fid, name));
        state.selected_file_id = None;
        state.trigger_load(view, account_id, false, bridge);
    } else if let Some(fid) = inspect_id
        && state.bench_items.is_none()
    {
        bridge.send(DaemonCommand::LoadInspector {
            account_id: account_id.to_owned(),
            file_id: fid,
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn render_virtual_grid(
    ui: &mut Ui,
    palette: Palette,
    view: CloudViewKind,
    account_id: &str,
    items: &[DriveNodeDto],
    visible_indices: &[usize],
    duplicate_names: &HashMap<String, usize>,
    state: &mut FilesViewState,
    bridge: &DbusBridge,
    bench_scroll_offset: Option<f32>,
) {
    let cols = ((ui.available_width() / 190.0).floor() as usize).max(1);
    let total_rows = visible_indices.len().div_ceil(cols);
    let tile_width =
        ((ui.available_width() - ((cols as f32 - 1.0) * Spacing::SM)) / cols as f32).max(140.0);

    let mut scroll = egui::ScrollArea::vertical()
        .id_salt("cloud_files_virtual_grid")
        .max_height(460.0)
        .auto_shrink([false, false]);
    if let Some(offset) = bench_scroll_offset {
        scroll = scroll.vertical_scroll_offset(offset);
    }

    let mut open_folder: Option<(String, String)> = None;

    scroll.show_rows(ui, 92.0, total_rows, |ui, row_range| {
        for grid_row in row_range {
            ui.horizontal(|ui| {
                for col in 0..cols {
                    let idx = grid_row * cols + col;
                    if idx >= visible_indices.len() {
                        break;
                    }
                    let item = &items[visible_indices[idx]];
                    let selected = state.selected_file_id.as_deref() == Some(item.file_id.as_str());
                    let resp = Frame::new()
                        .fill(if selected {
                            palette.accent_tint
                        } else {
                            palette.bg_surface
                        })
                        .stroke(Stroke::new(
                            1.0,
                            if selected {
                                palette.accent
                            } else {
                                palette.border_subtle
                            },
                        ))
                        .corner_radius(CornerRadius::same(Radius::MD))
                        .inner_margin(Margin::same(10))
                        .show(ui, |ui| {
                            ui.set_width(tile_width - 24.0);
                            ui.set_min_height(68.0);
                            paint_icon(
                                ui,
                                if item.is_folder {
                                    IconKind::MyFiles
                                } else {
                                    IconKind::Overview
                                },
                                18.0,
                                palette.accent,
                            );
                            let name = format_display_name(item, duplicate_names);
                            ui.label(
                                RichText::new(truncate_label(&name, 24))
                                    .size(12.5)
                                    .strong()
                                    .color(palette.text_primary),
                            );
                            ui.label(
                                RichText::new(if item.is_folder {
                                    "Folder".to_owned()
                                } else {
                                    format_bytes(item.size_bytes)
                                })
                                .size(11.0)
                                .color(palette.text_muted),
                            );
                        })
                        .response
                        .interact(egui::Sense::click());

                    if resp.clicked() {
                        state.selected_file_id = Some(item.file_id.clone());
                    }
                    if resp.double_clicked() && item.is_folder && view == CloudViewKind::MyFiles {
                        open_folder = Some((item.file_id.clone(), item.name.clone()));
                    }
                }
            });
            ui.add_space(Spacing::XS);
        }
    });

    if let Some((fid, name)) = open_folder {
        state.breadcrumbs.push((fid, name));
        state.selected_file_id = None;
        state.trigger_load(view, account_id, false, bridge);
    }
}

#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
fn render_inspector_panel(
    ui: &mut Ui,
    palette: Palette,
    lang: Language,
    account_id: &str,
    item: &DriveNodeDto,
    snapshot: &DaemonSnapshot,
    state: &mut FilesViewState,
    bridge: &DbusBridge,
) {
    surface_card(ui, palette, |ui| {
        ui.horizontal(|ui| {
            ui.selectable_value(
                &mut state.inspector_tab,
                InspectorTab::Properties,
                t(lang, TextKey::FilesProperties),
            );
            ui.selectable_value(
                &mut state.inspector_tab,
                InspectorTab::Revisions,
                t(lang, TextKey::FilesRevisions),
            );
            ui.selectable_value(
                &mut state.inspector_tab,
                InspectorTab::Sharing,
                t(lang, TextKey::FilesSharing),
            );
        });
        ui.separator();

        match state.inspector_tab {
            InspectorTab::Properties => {
                let is_pinned = snapshot
                    .pinned_items
                    .iter()
                    .any(|p| p.file_id == item.file_id);
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(&item.name).strong().size(13.5));
                    if is_pinned {
                        status_badge(
                            ui,
                            t(lang, TextKey::BadgeOfflinePinned),
                            palette.offline_pinned,
                        );
                    }
                });
                ui.add_space(Spacing::XS);
                let pin_btn_label = if is_pinned {
                    t(lang, TextKey::FilesUnpinOffline)
                } else {
                    t(lang, TextKey::FilesPinOffline)
                };
                if ui.button(pin_btn_label).clicked() {
                    bridge.send(DaemonCommand::SetOfflinePin {
                        account_id: account_id.to_owned(),
                        file_id: item.file_id.clone(),
                        pinned: !is_pinned,
                    });
                }
                ui.add_space(Spacing::XS);
                ui.label(
                    RichText::new(format!("ID: {}", item.file_id))
                        .monospace()
                        .size(11.5)
                        .color(palette.text_muted),
                );
                ui.label(
                    RichText::new(format!("MIME: {}", item.mime_type))
                        .size(11.5)
                        .color(palette.text_secondary),
                );
                ui.label(
                    RichText::new(format!("Size: {}", format_bytes(item.size_bytes)))
                        .size(11.5)
                        .color(palette.text_secondary),
                );
                if !item.head_revision_id.is_empty() {
                    ui.label(
                        RichText::new(format!("Head rev: {}", item.head_revision_id))
                            .monospace()
                            .size(11.0),
                    );
                }
                if !item.sha256_checksum.is_empty() {
                    ui.label(
                        RichText::new(format!("SHA-256: {}", item.sha256_checksum))
                            .monospace()
                            .size(10.5),
                    );
                }
                if !item.md5_checksum.is_empty() {
                    ui.label(
                        RichText::new(format!("MD5: {}", item.md5_checksum))
                            .monospace()
                            .size(10.5),
                    );
                }
                ui.label(
                    RichText::new(format!(
                        "Capabilities: edit={} share={} trash={} delete={}",
                        item.can_edit, item.can_share, item.can_trash, item.can_delete
                    ))
                    .size(11.0)
                    .color(palette.text_muted),
                );
            }
            InspectorTab::Revisions => {
                if snapshot.selected_revisions.is_empty() {
                    ui.label(
                        RichText::new("No revisions available.")
                            .size(12.0)
                            .color(palette.text_muted),
                    );
                } else {
                    for rev in &snapshot.selected_revisions {
                        ui.label(
                            RichText::new(format!(
                                "{} · {} · {}",
                                rev.revision_id,
                                format_bytes(rev.size_bytes),
                                rev.modified_time
                            ))
                            .monospace()
                            .size(11.0),
                        );
                    }
                }
            }
            InspectorTab::Sharing => {
                for perm in &snapshot.selected_permissions {
                    ui.horizontal(|ui| {
                        let target = if !perm.email_address.is_empty() {
                            perm.email_address.as_str()
                        } else if !perm.domain.is_empty() {
                            perm.domain.as_str()
                        } else {
                            perm.perm_type.as_str()
                        };
                        ui.label(RichText::new(format!("{target} ({})", perm.role)).size(11.5));
                        if item.can_share {
                            let next_role = match perm.role.as_str() {
                                "reader" => "commenter",
                                "commenter" => "writer",
                                _ => "reader",
                            };
                            if ui.small_button(format!("-> {next_role}")).clicked() {
                                bridge.send(DaemonCommand::UpdatePermission {
                                    account_id: account_id.to_owned(),
                                    file_id: item.file_id.clone(),
                                    permission_id: perm.permission_id.clone(),
                                    role: next_role.to_owned(),
                                });
                            }
                            if ui.small_button("x").clicked() {
                                bridge.send(DaemonCommand::DeletePermission {
                                    account_id: account_id.to_owned(),
                                    file_id: item.file_id.clone(),
                                    permission_id: perm.permission_id.clone(),
                                });
                            }
                        }
                    });
                }

                if item.can_share {
                    ui.separator();
                    ui.horizontal(|ui| {
                        ui.selectable_value(&mut state.new_perm_type, "user".to_owned(), "User");
                        ui.selectable_value(
                            &mut state.new_perm_type,
                            "anyone".to_owned(),
                            "Anyone",
                        );
                    });
                    ui.horizontal(|ui| {
                        ui.selectable_value(
                            &mut state.new_perm_role,
                            "reader".to_owned(),
                            "Reader",
                        );
                        ui.selectable_value(
                            &mut state.new_perm_role,
                            "commenter".to_owned(),
                            "Commenter",
                        );
                        ui.selectable_value(
                            &mut state.new_perm_role,
                            "writer".to_owned(),
                            "Editor",
                        );
                    });
                    if state.new_perm_type == "anyone" {
                        ui.checkbox(&mut state.new_perm_expansive, "enforceExpansiveAccess");
                    } else {
                        ui.add(
                            egui::TextEdit::singleline(&mut state.new_perm_target)
                                .hint_text("email@example.com"),
                        );
                    }
                    if ui.button("Add permission").clicked() {
                        bridge.send(DaemonCommand::CreatePermission {
                            account_id: account_id.to_owned(),
                            file_id: item.file_id.clone(),
                            role: state.new_perm_role.clone(),
                            perm_type: state.new_perm_type.clone(),
                            email_or_domain: state.new_perm_target.clone(),
                            enforce_expansive_access: state.new_perm_expansive,
                        });
                        state.new_perm_target.clear();
                    }
                } else {
                    ui.label(
                        RichText::new("capabilities.canShare = false (read-only sharing)")
                            .size(11.5)
                            .color(palette.text_muted),
                    );
                }
            }
        }
    });
}

fn handle_files_keyboard(
    ctx: &egui::Context,
    view: CloudViewKind,
    account_id: &str,
    items: &[DriveNodeDto],
    visible_indices: &[usize],
    state: &mut FilesViewState,
    bridge: &DbusBridge,
) {
    if ctx.egui_wants_keyboard_input() {
        return;
    }

    let mut move_delta: i32 = 0;
    let mut enter = false;
    let mut backspace = false;
    let mut focus_search = false;
    let mut rename = false;
    let mut delete_key = false;
    let mut new_folder = false;

    ctx.input(|i| {
        if i.key_pressed(Key::ArrowDown) {
            move_delta = 1;
        } else if i.key_pressed(Key::ArrowUp) {
            move_delta = -1;
        }
        enter = i.key_pressed(Key::Enter);
        backspace = i.key_pressed(Key::Backspace);
        focus_search = i.modifiers.matches_exact(Modifiers::COMMAND) && i.key_pressed(Key::F);
        rename = i.key_pressed(Key::F2);
        delete_key = i.key_pressed(Key::Delete);
        new_folder = i
            .modifiers
            .matches_exact(Modifiers::COMMAND | Modifiers::SHIFT)
            && i.key_pressed(Key::N);
    });

    if focus_search {
        state.focus_search_next_frame = true;
    }
    if new_folder && view == CloudViewKind::MyFiles {
        state.dialog = FileDialog::NewFolder {
            name: String::new(),
        };
    }
    if backspace && view == CloudViewKind::MyFiles && state.breadcrumbs.len() > 1 {
        state.breadcrumbs.pop();
        state.selected_file_id = None;
        state.trigger_load(view, account_id, false, bridge);
        return;
    }

    if move_delta != 0 && !visible_indices.is_empty() {
        let cur_pos = state.selected_file_id.as_deref().and_then(|id| {
            visible_indices
                .iter()
                .position(|&idx| items[idx].file_id == id)
        });
        let next_pos = match cur_pos {
            Some(pos) if move_delta > 0 => (pos + 1).min(visible_indices.len() - 1),
            Some(pos) => pos.saturating_sub(1),
            None => 0,
        };
        state.selected_file_id = Some(items[visible_indices[next_pos]].file_id.clone());
    }

    if let Some(selected) = state
        .selected_file_id
        .as_deref()
        .and_then(|id| items.iter().find(|it| it.file_id == id))
        .cloned()
    {
        if enter {
            if selected.is_folder && view == CloudViewKind::MyFiles {
                state
                    .breadcrumbs
                    .push((selected.file_id.clone(), selected.name.clone()));
                state.selected_file_id = None;
                state.trigger_load(view, account_id, false, bridge);
            } else {
                state.inspector_open = true;
                bridge.send(DaemonCommand::LoadInspector {
                    account_id: account_id.to_owned(),
                    file_id: selected.file_id,
                });
            }
        } else if rename && selected.can_rename {
            state.dialog = FileDialog::Rename {
                file_id: selected.file_id,
                new_name: selected.name,
            };
        } else if delete_key {
            if view == CloudViewKind::Trash {
                state.dialog = FileDialog::ConfirmPermanentDelete {
                    file_id: selected.file_id,
                    name: selected.name,
                };
            } else if selected.can_trash {
                bridge.send(DaemonCommand::TrashFile {
                    account_id: account_id.to_owned(),
                    file_id: selected.file_id,
                });
            }
        }
    }
}

/// Computes filtered and sorted row indices over `items` (folders first, O(N log N) only on
/// visible slice; `TS-02`, `TS-04`).
pub(crate) fn compute_visible_indices(
    items: &[DriveNodeDto],
    search_query: &str,
    sort_col: SortColumn,
    sort_asc: bool,
) -> Vec<usize> {
    let needle = search_query.trim().to_ascii_lowercase();
    let mut indices: Vec<usize> = items
        .iter()
        .enumerate()
        .filter(|(_, item)| needle.is_empty() || item.name.to_ascii_lowercase().contains(&needle))
        .map(|(idx, _)| idx)
        .collect();

    indices.sort_by(|&a_idx, &b_idx| {
        let a = &items[a_idx];
        let b = &items[b_idx];
        let folder_ord = b.is_folder.cmp(&a.is_folder);
        if folder_ord != std::cmp::Ordering::Equal {
            return folder_ord;
        }
        let cmp = match sort_col {
            SortColumn::Name => a
                .name
                .to_ascii_lowercase()
                .cmp(&b.name.to_ascii_lowercase())
                .then(a.file_id.cmp(&b.file_id)),
            SortColumn::Modified => a
                .modified_time
                .cmp(&b.modified_time)
                .then(a.file_id.cmp(&b.file_id)),
            SortColumn::Size => a
                .size_bytes
                .cmp(&b.size_bytes)
                .then(a.file_id.cmp(&b.file_id)),
            SortColumn::MimeType => a.mime_type.cmp(&b.mime_type).then(a.name.cmp(&b.name)),
        };
        if sort_asc { cmp } else { cmp.reverse() }
    });

    indices
}

/// Counts duplicate sibling names so colliding items render with deterministic `(id-<short>)`
/// badges (`TS-04`, `T-T06`).
pub(crate) fn detect_duplicate_names(items: &[DriveNodeDto]) -> HashMap<String, usize> {
    let mut counts: HashMap<String, usize> = HashMap::new();
    for item in items {
        *counts.entry(item.name.clone()).or_insert(0) += 1;
    }
    counts
}

fn format_display_name(item: &DriveNodeDto, counts: &HashMap<String, usize>) -> String {
    if counts.get(&item.name).copied().unwrap_or(0) > 1 {
        let short = &item.file_id[..item.file_id.len().min(8)];
        format!("{}  (id-{short})", item.name)
    } else {
        item.name.clone()
    }
}

fn sort_label(lang: Language, col: SortColumn) -> &'static str {
    match col {
        SortColumn::Name => t(lang, TextKey::FilesSortName),
        SortColumn::Modified => t(lang, TextKey::FilesSortModified),
        SortColumn::Size => t(lang, TextKey::FilesSortSize),
        SortColumn::MimeType => t(lang, TextKey::FilesSortType),
    }
}

fn truncate_label(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        return s.to_owned();
    }
    let mut out: String = s.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// Formats a byte count into a clean binary-prefixed human string (`KiB`, `MiB`, `GiB`).
pub(crate) fn format_bytes(bytes: u64) -> String {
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

/// Builds a deterministic 10,000-item folder fixture combining `TS-02` (10k siblings) and `TS-04`
/// (duplicate names, Unicode NFC/NFD, emojis, folders, Workspace docs) for empirical Fedora 45
/// Wayland/X11 frame-time verification.
pub(crate) fn build_ts02_ts04_dataset(count: usize) -> Vec<DriveNodeDto> {
    let mut out = Vec::with_capacity(count);
    for idx in 0..count {
        let is_folder = idx < 25;
        let is_workspace = !is_folder && idx % 17 == 0;
        let name = match idx {
            25 | 26 => "Relatório Financeiro 2026 📊.pdf".to_owned(), // exact duplicate + emoji
            27 => "Cafe\u{0301} NFD.txt".to_owned(),                  // Unicode NFD
            28 => "Café NFC.txt".to_owned(),                          // Unicode NFC
            _ if is_folder => format!("Folder {idx:03}"),
            _ if is_workspace => format!("Workspace Spec {idx:05}"),
            _ => format!("dataset-item-{idx:05}.bin"),
        };
        out.push(DriveNodeDto {
            file_id: format!("ts02_id_{idx:05}"),
            drive_id: "my_drive".to_owned(),
            parent_id: "root".to_owned(),
            sanitized_name: name.clone(),
            name,
            mime_type: if is_folder {
                "application/vnd.google-apps.folder".to_owned()
            } else if is_workspace {
                "application/vnd.google-apps.document".to_owned()
            } else {
                "application/octet-stream".to_owned()
            },
            size_bytes: if is_folder || is_workspace {
                0
            } else {
                ((idx as u64 % 4096) + 1) * 1024
            },
            modified_time: format!("2026-12-{:02}T10:00:00Z", (idx % 28) + 1),
            md5_checksum: String::new(),
            sha256_checksum: String::new(),
            head_revision_id: "rev-1".to_owned(),
            trashed: false,
            starred: idx % 19 == 0,
            shared_with_me: false,
            is_folder,
            is_workspace_doc: is_workspace,
            is_shortcut: false,
            shortcut_target_id: String::new(),
            web_view_link: format!("https://drive.google.com/file/d/ts02_id_{idx:05}/view"),
            thumbnail_link: String::new(),
            can_edit: true,
            can_share: true,
            can_trash: true,
            can_delete: true,
            can_rename: true,
            can_move: true,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ts02_and_ts04_10k_items_sort_filter_and_disambiguate_fast() {
        let items = build_ts02_ts04_dataset(10_000);
        assert_eq!(items.len(), 10_000);

        let counts = detect_duplicate_names(&items);
        assert_eq!(counts.get("Relatório Financeiro 2026 📊.pdf"), Some(&2));
        let disambiguated = format_display_name(&items[25], &counts);
        assert!(disambiguated.contains("id-ts02_id_"));

        let all_sorted = compute_visible_indices(&items, "", SortColumn::Name, true);
        assert_eq!(all_sorted.len(), 10_000);
        assert!(items[all_sorted[0]].is_folder, "folders sort first");

        let unicode_hits = compute_visible_indices(&items, "relatório", SortColumn::Name, true);
        assert_eq!(unicode_hits.len(), 2);
    }
}
