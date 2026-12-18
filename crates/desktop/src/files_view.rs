use crate::components::{status_badge, surface_card};
use crate::dbus_bridge::{DaemonCommand, DaemonSnapshot, DbusBridge};
use crate::icons::{IconKind, paint_at};
use crate::theme::{Palette, Spacing};
use crate::upload_picker::Selection;
use clonedrive_core::{Language, TextKey, t};
use clonedrive_ipc::{DriveNodeDto, StorageQuotaDto};
use egui::{Frame, Key, Modifiers, RichText, Stroke, Ui};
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
        reason: TextKey,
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

struct PendingUpload {
    lang: Language,
    account_id: String,
    drive_id: String,
    parent_id: String,
    reply: std::sync::mpsc::Receiver<Selection>,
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
    pending_upload: Option<PendingUpload>,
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
            pending_upload: None,
            bench_items: None,
            cached_key: None,
            cached_visible_indices: Arc::new(Vec::new()),
            cached_duplicate_names: Arc::new(HashMap::new()),
        }
    }

    fn choose_upload(&mut self, lang: Language, account_id: &str, bridge: &DbusBridge) {
        if self.pending_upload.is_some() {
            return;
        }
        let (reply, receiver) = std::sync::mpsc::channel();
        self.dialog = FileDialog::None;
        self.pending_upload = Some(PendingUpload {
            lang,
            account_id: account_id.to_owned(),
            drive_id: self.active_drive_id.clone(),
            parent_id: self.current_folder_id().to_owned(),
            reply: receiver,
        });
        bridge.send(DaemonCommand::ChooseUpload { lang, reply });
    }

    /// A late portal response must never upload to a different destination.
    pub(crate) fn poll_upload(&mut self, in_my_drive: bool, bridge: &DbusBridge) {
        let Some(pending) = self.pending_upload.as_ref() else {
            return;
        };
        if !in_my_drive
            || self.selected_account_id.as_ref() != Some(&pending.account_id)
            || self.active_drive_id != pending.drive_id
            || self.current_folder_id() != pending.parent_id
        {
            self.pending_upload = None;
            return;
        }
        let selection = match pending.reply.try_recv() {
            Ok(value) => value,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => Selection::Unavailable,
        };
        match selection {
            Selection::File(local_path) => bridge.send(DaemonCommand::UploadFile {
                lang: pending.lang,
                account_id: pending.account_id.clone(),
                parent_id: pending.parent_id.clone(),
                local_path,
            }),
            Selection::Cancelled => {}
            Selection::Invalid | Selection::Unavailable => {
                self.dialog = FileDialog::Upload {
                    reason: if selection == Selection::Invalid {
                        TextKey::UploadPickerInvalid
                    } else {
                        TextKey::UploadPickerUnavailable
                    },
                    local_path: String::new(),
                };
            }
        }
        self.pending_upload = None;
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
        if self.last_loaded_key.as_ref() != Some(&key)
            && matches!(self.dialog, FileDialog::Upload { .. })
        {
            self.dialog = FileDialog::None;
        }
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
        let refresh = ui
            .horizontal(|ui| {
                crate::icons::paint_icon(ui, IconKind::Disk, 21., palette.text_primary);
                ui.label(
                    RichText::new(t(lang, TextKey::LocalStorage))
                        .font(crate::components::heading(ui, 14.)),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add_enabled_ui(result.is_some(), |ui| {
                        crate::icons::action(
                            ui,
                            IconKind::Sync,
                            t(lang, TextKey::ActionRefresh),
                            false,
                        )
                        .clicked()
                    })
                    .inner
                })
                .inner
            })
            .inner;
        if refresh || state.quota_requested.as_deref() != Some(&account_id) {
            state.quota_requested = Some(account_id.clone());
            bridge.send(DaemonCommand::LoadQuota {
                account_id: account_id.clone(),
                refresh,
            });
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
            crate::components::format_bytes(lang, quota.usage_bytes),
            crate::components::format_bytes(lang, quota.limit_bytes),
            frac * 100.0
        )
    } else {
        format!(
            "{} · {}",
            crate::components::format_bytes(lang, quota.usage_bytes),
            t(lang, TextKey::QuotaUnlimited)
        )
    };

    if quota.has_limit && quota.limit_bytes > 0 {
        ui.scope(|ui| {
            ui.visuals_mut().extreme_bg_color = palette.border_strong;
            ui.add(
                egui::ProgressBar::new(frac)
                    .fill(palette.accent)
                    .desired_height(7.0),
            );
        });
    }
    ui.label(
        RichText::new(bar_text)
            .size(12.5)
            .color(palette.text_secondary),
    )
    .on_hover_text(
        RichText::new(format!(
            "Drive: {} · {}: {}",
            crate::components::format_bytes(lang, quota.usage_in_drive_bytes),
            t(lang, TextKey::NavTrash),
            crate::components::format_bytes(lang, quota.usage_in_trash_bytes),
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

    if view == CloudViewKind::MyFiles
        && (state.breadcrumbs.len() > 1 || state.active_drive_id != "my_drive")
    {
        render_breadcrumbs(ui, palette, &account_id, state, bridge);
        ui.add_space(Spacing::SM);
    }

    if state.pending_upload.is_some() {
        ui.label(RichText::new(t(lang, TextKey::ChooseUpload)).color(palette.text_secondary));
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
    } else {
        listing_controls(ui, lang, view, &account_id, state, bridge);
    }

    render_active_dialog(ui, palette, lang, &account_id, state, bridge);

    // Main virtualized listing + optional inspector side panel
    let available = ui.available_width();
    let selected = state
        .selected_file_id
        .as_deref()
        .and_then(|id| source_items.iter().find(|it| it.file_id == id));
    let side = state.inspector_open && selected.is_some() && available >= 850.0;
    let inspector_width = if side { 340.0 } else { available };
    let list_width = if side {
        available - inspector_width - Spacing::SM
    } else {
        available
    };
    let inspector = |ui: &mut Ui, state: &mut FilesViewState| {
        if state.inspector_open
            && let Some(item) = selected
        {
            ui.vertical(|ui| {
                ui.set_width(inspector_width);
                Frame::new()
                    .fill(palette.bg_surface_elevated)
                    .corner_radius(16)
                    .inner_margin(14)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        render_inspector_panel(
                            ui,
                            palette,
                            lang,
                            &account_id,
                            item,
                            snapshot,
                            state,
                            bridge,
                        );
                    });
            });
        }
    };
    if !side {
        inspector(ui, state);
    }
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
                        lang,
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
                        lang,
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

        if side {
            inspector(ui, state);
        }
    });

    ui.add_space(Spacing::SM);
    let shortcuts = t(lang, TextKey::FilesShortcutsHint);
    if ui.available_width() < 840.0 {
        ui.menu_button(t(lang, TextKey::ShortcutMenu), |ui| {
            ui.set_max_width(300.0);
            ui.label(shortcuts);
        });
    } else {
        crate::components::single_line(ui, shortcuts, 13.0, palette.text_muted);
    }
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
        let has_drives = view == CloudViewKind::MyFiles && !snapshot.shared_drives.is_empty();
        if snapshot.accounts.len() > 1 || has_drives {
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
                if has_drives {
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
                                    .selectable_label(
                                        state.active_drive_id == drv.drive_id,
                                        &drv.name,
                                    )
                                    .clicked()
                                {
                                    state.active_drive_id.clone_from(&drv.drive_id);
                                    state.breadcrumbs =
                                        vec![(drv.drive_id.clone(), drv.name.clone())];
                                    state.trigger_load(view, account_id, false, bridge);
                                }
                            }
                        });
                }
            });
        }
        let create = view == CloudViewKind::MyFiles;
        let width = ui.available_width();
        ui.horizontal(|ui| {
            egui::Frame::new()
                .fill(palette.bg_surface_elevated)
                .corner_radius(24)
                .inner_margin(egui::Margin::symmetric(6, 4))
                .show(ui, |ui| {
                    ui.set_width(width - if create { 148. } else { 12. });
                    ui.horizontal(|ui| {
                        let search = crate::icons::action(
                            ui,
                            IconKind::Search,
                            t(lang, TextKey::FileSearch),
                            false,
                        );
                        let edit = ui.add(
                            egui::TextEdit::singleline(&mut state.search_query)
                                .frame(egui::Frame::NONE)
                                .desired_width((ui.available_width() - 54.).max(78.))
                                .hint_text(t(lang, TextKey::FilesSearchPlaceholder)),
                        );
                        if state.focus_search_next_frame
                            || (search.clicked() && state.search_query.trim().is_empty())
                        {
                            edit.request_focus();
                            state.focus_search_next_frame = false;
                        }
                        let filter = crate::icons::action(
                            ui,
                            IconKind::Filter,
                            t(lang, TextKey::FilesSearchLocal),
                            state.search_local_only,
                        );
                        egui::Popup::menu(&filter).show(|ui| {
                            ui.checkbox(
                                &mut state.search_local_only,
                                t(lang, TextKey::FilesSearchLocal),
                            );
                        });
                        if (search.clicked()
                            || (edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))))
                            && !state.search_query.trim().is_empty()
                        {
                            bridge.send(DaemonCommand::SearchFiles {
                                account_id: account_id.to_owned(),
                                query: state.search_query.clone(),
                                local_only: state.search_local_only,
                            });
                        }
                    });
                });
            if create {
                let button = ui.add(
                    egui::Button::new(
                        RichText::new(format!("+    {}    ", t(lang, TextKey::NewItem)))
                            .color(palette.accent_on_fill)
                            .font(crate::components::heading(ui, 14.)),
                    )
                    .corner_radius(13)
                    .fill(palette.accent)
                    .min_size(egui::vec2(124., 44.)),
                );
                paint_at(
                    ui.painter(),
                    IconKind::Down,
                    egui::Rect::from_center_size(
                        button.rect.right_center() - egui::vec2(19., 0.),
                        egui::Vec2::splat(18.),
                    ),
                    palette.accent_on_fill,
                );
                egui::Popup::menu(&button).show(|ui| {
                    if ui.button(t(lang, TextKey::FilesNewFolder)).clicked() {
                        state.dialog = FileDialog::NewFolder {
                            name: String::new(),
                        };
                        ui.close();
                    }
                    if ui
                        .add_enabled(
                            state.pending_upload.is_none(),
                            egui::Button::new(t(lang, TextKey::FilesUpload)),
                        )
                        .clicked()
                    {
                        state.choose_upload(lang, account_id, bridge);
                        ui.close();
                    }
                });
            }
        });
    });
}

fn listing_controls(
    ui: &mut Ui,
    lang: Language,
    view: CloudViewKind,
    account_id: &str,
    state: &mut FilesViewState,
    bridge: &DbusBridge,
) {
    ui.horizontal(|ui| {
        let small = ui.available_width() < 500.;
        if !small {
            ui.label(
                RichText::new(t(lang, TextKey::FilesAndFolders))
                    .font(crate::components::heading(ui, 16.)),
            );
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            for (mode, kind, key) in [
                (
                    FilesLayoutMode::Grid,
                    IconKind::Grid,
                    TextKey::FilesViewGrid,
                ),
                (
                    FilesLayoutMode::List,
                    IconKind::List,
                    TextKey::FilesViewList,
                ),
            ] {
                if crate::icons::action(ui, kind, t(lang, key), state.layout_mode == mode).clicked()
                {
                    state.layout_mode = mode;
                }
            }
            if crate::icons::action(ui, IconKind::Sync, t(lang, TextKey::ActionRefresh), false)
                .clicked()
            {
                state.trigger_load(view, account_id, true, bridge);
            }
            if state.layout_mode == FilesLayoutMode::List {
                return;
            }
            let sort = ui.add(
                egui::Button::new(format!("{}     ", sort_label(lang, state.sort_col)))
                    .frame_when_inactive(false),
            );
            paint_at(
                ui.painter(),
                if state.sort_asc {
                    IconKind::Up
                } else {
                    IconKind::Down
                },
                egui::Rect::from_center_size(
                    sort.rect.right_center() - egui::vec2(14., 0.),
                    egui::Vec2::splat(15.),
                ),
                ui.visuals().text_color(),
            );
            egui::Popup::menu(&sort)
                .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                .show(|ui| {
                    for col in [
                        SortColumn::Name,
                        SortColumn::Modified,
                        SortColumn::Size,
                        SortColumn::MimeType,
                    ] {
                        if ui
                            .selectable_label(state.sort_col == col, sort_label(lang, col))
                            .clicked()
                        {
                            state.sort_col = col;
                        }
                    }
                    ui.separator();
                    ui.selectable_value(&mut state.sort_asc, true, t(lang, TextKey::SortAscending));
                    ui.selectable_value(
                        &mut state.sort_asc,
                        false,
                        t(lang, TextKey::SortDescending),
                    );
                });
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
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(msg).size(12.5).color(color));
            if ui.button(t(lang, TextKey::FilesDismiss)).clicked() {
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
                    "{}\nID: {file_id}\n{}: {dest_path}",
                    t(lang, TextKey::FilesFlagWarning),
                    t(lang, TextKey::FilesDestination)
                ))
                .size(12.5)
                .color(palette.text_secondary),
            );
            ui.horizontal_wrapped(|ui| {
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
            ui.label(RichText::new(reason).size(13.0).color(palette.text_muted));
            ui.horizontal_wrapped(|ui| {
                if !url.is_empty() {
                    ui.label(RichText::new(url).monospace().size(13.0));
                }
                if ui.button(t(lang, TextKey::AccountsCancelButton)).clicked() {
                    bridge.send(DaemonCommand::ClearFilePrompts);
                }
            });
        });
        ui.add_space(Spacing::SM);
    }
}

fn render_file_options(
    ui: &mut Ui,
    lang: Language,
    view: CloudViewKind,
    account_id: &str,
    item: &DriveNodeDto,
    state: &mut FilesViewState,
    bridge: &DbusBridge,
) {
    let error_color = ui.visuals().error_fg_color;

    ui.set_min_width(180.);
    if view == CloudViewKind::Trash {
        if ui.button(t(lang, TextKey::FilesDeletePermanent)).clicked() {
            state.dialog = FileDialog::ConfirmPermanentDelete {
                file_id: item.file_id.clone(),
                name: item.name.clone(),
            };
        }
    } else {
        if item.is_workspace_doc && ui.button(t(lang, TextKey::FilesExportWorkspace)).clicked() {
            state.dialog = FileDialog::ExportWorkspace {
                file_id: item.file_id.clone(),
                name: item.sanitized_name.clone(),
                mime_type: item.mime_type.clone(),
                export_mime: "application/pdf".to_owned(),
                dest_path: format!("/tmp/{}.pdf", item.sanitized_name),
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
        if item.can_trash
            && ui
                .button(RichText::new(t(lang, TextKey::FilesTrash)).color(error_color))
                .clicked()
        {
            bridge.send(DaemonCommand::TrashFile {
                account_id: account_id.to_owned(),
                file_id: item.file_id.clone(),
            });
        }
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
    egui::Frame::new()
        .fill(palette.hero)
        .corner_radius(12)
        .inner_margin(egui::Margin::symmetric(6, 2))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                if crate::icons::action(
                    ui,
                    IconKind::Close,
                    t(lang, TextKey::ClearSelection),
                    false,
                )
                .clicked()
                {
                    state.selected_file_id = None;
                    state.inspector_open = false;
                }
                let compact = ui.available_width() < 485.;
                if !compact {
                    ui.label(
                        RichText::new(t(lang, TextKey::OneSelected))
                            .color(palette.accent)
                            .strong(),
                    );
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let more = crate::icons::action(
                        ui,
                        IconKind::More,
                        t(lang, TextKey::MoreOptions),
                        false,
                    );
                    egui::Popup::menu(&more).show(|ui| {
                        render_file_options(ui, lang, view, account_id, item, state, bridge);
                    });
                    let details = if compact {
                        crate::icons::action(
                            ui,
                            IconKind::Info,
                            t(lang, TextKey::FilesDetails),
                            state.inspector_open,
                        )
                    } else {
                        crate::components::labeled_action(
                            ui,
                            palette,
                            IconKind::Info,
                            t(lang, TextKey::FilesDetails),
                        )
                    };
                    if details.clicked() {
                        state.inspector_open = !state.inspector_open;
                        if state.inspector_open {
                            bridge.send(DaemonCommand::LoadInspector {
                                account_id: account_id.to_owned(),
                                file_id: item.file_id.clone(),
                            });
                        }
                    }
                    if view == CloudViewKind::Trash {
                        if ui.button(t(lang, TextKey::FilesRestore)).clicked() {
                            bridge.send(DaemonCommand::RestoreFile {
                                account_id: account_id.to_owned(),
                                file_id: item.file_id.clone(),
                            });
                        }
                    } else if item.is_workspace_doc {
                        if ui.button(t(lang, TextKey::FilesOpenBrowser)).clicked() {
                            bridge.send(DaemonCommand::OpenInBrowser {
                                account_id: account_id.to_owned(),
                                file_id: item.file_id.clone(),
                            });
                        }
                    } else if !item.is_folder
                        && crate::components::labeled_action(
                            ui,
                            palette,
                            IconKind::Transfers,
                            t(lang, TextKey::FilesDownload),
                        )
                        .clicked()
                    {
                        state.dialog = FileDialog::Download {
                            file_id: item.file_id.clone(),
                            dest_path: format!("/tmp/{}", item.sanitized_name),
                        };
                    }
                });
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
                ui.horizontal_wrapped(|ui| {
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
                ui.horizontal_wrapped(|ui| {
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
                ui.horizontal_wrapped(|ui| {
                    ui.label(t(lang, TextKey::FilesTargetFolder));
                    ui.text_edit_singleline(target_parent_id);
                });
                ui.horizontal_wrapped(|ui| {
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
                ui.horizontal_wrapped(|ui| {
                    ui.label(t(lang, TextKey::FilesSortName));
                    ui.text_edit_singleline(new_name);
                });
                ui.horizontal_wrapped(|ui| {
                    ui.label(t(lang, TextKey::FilesTargetFolder));
                    ui.text_edit_singleline(target_parent_id);
                });
                ui.horizontal_wrapped(|ui| {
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
                ui.horizontal_wrapped(|ui| {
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
                ui.horizontal_wrapped(|ui| {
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
                ui.horizontal_wrapped(|ui| {
                    ui.label(t(lang, TextKey::FilesDestination));
                    ui.text_edit_singleline(dest_path);
                });
                ui.horizontal_wrapped(|ui| {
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
                ui.horizontal_wrapped(|ui| {
                    ui.label(t(lang, TextKey::FilesDestination));
                    ui.text_edit_singleline(dest_path);
                });
                ui.horizontal_wrapped(|ui| {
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
            FileDialog::Upload { local_path, reason } => {
                ui.colored_label(palette.conflict.fg, t(lang, *reason));
                ui.horizontal_wrapped(|ui| {
                    ui.label(t(lang, TextKey::FilesSourcePath));
                    ui.text_edit_singleline(local_path);
                });
                ui.horizontal_wrapped(|ui| {
                    if crate::components::primary(ui, palette, t(lang, TextKey::FilesUpload))
                        .clicked()
                        && !local_path.trim().is_empty()
                    {
                        bridge.send(DaemonCommand::UploadFile {
                            lang,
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

fn sort_by(state: &mut FilesViewState, column: SortColumn) {
    state.sort_asc = state.sort_col != column || !state.sort_asc;
    state.sort_col = column;
}

fn hidden_sort_fields(
    ui: &mut Ui,
    palette: Palette,
    lang: Language,
    state: &mut FilesViewState,
    wide: bool,
    anchor: egui::Pos2,
) {
    let more = ui.put(
        egui::Rect::from_center_size(anchor + egui::vec2(45., 0.), egui::vec2(34., 32.)),
        egui::Button::new("").frame_when_inactive(false),
    );
    more.widget_info(|| {
        egui::WidgetInfo::labeled(egui::Role::Button, true, t(lang, TextKey::OtherSortFields))
    });
    let hidden =
        state.sort_col == SortColumn::MimeType || (!wide && state.sort_col == SortColumn::Modified);
    paint_at(
        ui.painter(),
        IconKind::Down,
        egui::Rect::from_center_size(more.rect.center(), egui::Vec2::splat(16.)),
        if hidden {
            palette.accent
        } else {
            palette.text_secondary
        },
    );
    if hidden {
        let label = sort_label(lang, state.sort_col);
        let rect = ui.painter().text(
            more.rect.right_center(),
            egui::Align2::LEFT_CENTER,
            label,
            crate::components::heading(ui, 13.),
            palette.accent,
        );
        paint_at(
            ui.painter(),
            if state.sort_asc {
                IconKind::Up
            } else {
                IconKind::Down
            },
            egui::Rect::from_center_size(
                rect.right_center() + egui::vec2(12., 0.),
                egui::Vec2::splat(15.),
            ),
            palette.accent,
        );
    }
    egui::Popup::menu(&more.on_hover_text(t(lang, TextKey::OtherSortFields))).show(|ui| {
        for col in [SortColumn::MimeType, SortColumn::Modified] {
            if col == SortColumn::Modified && wide {
                continue;
            }
            if ui
                .selectable_label(state.sort_col == col, sort_label(lang, col))
                .clicked()
            {
                sort_by(state, col);
                ui.close();
            }
        }
    });
}

fn list_header(
    ui: &mut Ui,
    palette: Palette,
    lang: Language,
    state: &mut FilesViewState,
    wide: bool,
) {
    let header = ui
        .allocate_exact_size(egui::vec2(ui.available_width(), 34.), egui::Sense::hover())
        .0;
    let x = header.left() + 10.;
    let right = header.right() - 14.;
    let mut column = |col: SortColumn, end: f32| {
        let name = sort_label(lang, col);
        let galley = ui.painter().layout_no_wrap(
            name.to_owned(),
            crate::components::heading(ui, 13.),
            palette.text_secondary,
        );
        let left = if col == SortColumn::Name {
            x
        } else {
            end - galley.size().x
        };
        let rect = egui::Rect::from_center_size(
            egui::pos2(left + galley.size().x / 2., header.center().y),
            galley.size(),
        );
        let arrow_space = if col == SortColumn::Name {
            egui::vec2(11., 0.)
        } else {
            egui::vec2(-11., 0.)
        };
        let hit = rect.expand2(egui::vec2(12., 8.)).translate(arrow_space);
        let response = ui.interact(
            hit,
            ui.make_persistent_id(("sort_list", col as u8)),
            egui::Sense::click(),
        );
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
        if response.hovered() || response.has_focus() {
            ui.painter()
                .rect_filled(hit, 8, palette.bg_surface_elevated);
        }
        ui.painter()
            .galley(rect.min, galley, palette.text_secondary);
        if state.sort_col == col {
            let center = if col == SortColumn::Name {
                rect.right_center()
            } else {
                rect.left_center()
            } + arrow_space;
            paint_at(
                ui.painter(),
                if state.sort_asc {
                    IconKind::Up
                } else {
                    IconKind::Down
                },
                egui::Rect::from_center_size(center, egui::Vec2::splat(15.)),
                palette.accent,
            );
        }
        if response.clicked() {
            sort_by(state, col);
        }
        rect
    };
    let name = column(SortColumn::Name, x);
    if wide {
        column(SortColumn::Modified, right - 128.);
    }
    column(SortColumn::Size, right);
    hidden_sort_fields(ui, palette, lang, state, wide, name.right_center());
    ui.painter().hline(
        header.x_range(),
        header.bottom(),
        Stroke::new(1., palette.border_subtle),
    );
}

#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
fn render_virtual_list(
    ui: &mut Ui,
    lang: Language,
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
    let wide = ui.available_width() >= 570.0;
    list_header(ui, palette, lang, state, wide);
    ui.spacing_mut().item_spacing.y = 0.0;
    let mut scroll = egui::ScrollArea::vertical()
        .id_salt("cloud_files_virtual_list")
        .max_height((ui.clip_rect().bottom() - ui.cursor().top() - 64.0).max(145.0))
        .auto_shrink([false, false]);
    if let Some(offset) = bench_scroll_offset {
        scroll = scroll.vertical_scroll_offset(offset);
    }

    let mut open_folder: Option<(String, String)> = None;
    let mut inspect_id: Option<String> = None;

    scroll.show_rows(ui, 50.0, visible_indices.len(), |ui, row_range| {
        for row_idx in row_range {
            let item = &items[visible_indices[row_idx]];
            let is_selected = state.selected_file_id.as_deref() == Some(item.file_id.as_str());
            let (rect, resp) = ui
                .allocate_exact_size(egui::vec2(ui.available_width(), 50.0), egui::Sense::click());
            let name = format_display_name(item, duplicate_names);

            resp.widget_info(|| {
                egui::WidgetInfo::selected(egui::Role::Button, true, is_selected, &name)
            });
            let painter = ui.painter();
            if is_selected || resp.hovered() || resp.has_focus() {
                painter.rect_filled(
                    rect,
                    8,
                    if is_selected {
                        palette.accent_tint
                    } else {
                        palette.bg_surface_elevated
                    },
                );
            }
            painter.hline(
                rect.x_range(),
                rect.bottom(),
                Stroke::new(1.0, palette.border_subtle),
            );
            let icon = egui::Rect::from_center_size(
                rect.left_center() + egui::vec2(23.0, 0.0),
                egui::Vec2::splat(24.0),
            );
            if is_selected {
                painter.circle_filled(icon.center(), 11., palette.accent);
                paint_at(
                    painter,
                    IconKind::Check,
                    icon.shrink(4.),
                    palette.accent_on_fill,
                );
            } else {
                file_icon(painter, icon, item, palette);
            }
            let y = rect.center().y;
            let end = rect.right() - if wide { 250.0 } else { 110.0 };
            let name_rect = egui::Rect::from_min_max(
                egui::pos2(rect.left() + 46.0, rect.top()),
                egui::pos2(end, rect.bottom()),
            );
            let caption = file_caption(item, lang, &name);
            if paint_name(ui, name_rect, &caption, palette) {
                resp.clone().on_hover_text(&name);
            }
            if wide {
                let date = display_date(&item.modified_time, lang);
                painter.text(
                    egui::pos2(rect.right() - 142.0, y),
                    egui::Align2::RIGHT_CENTER,
                    date,
                    egui::FontId::proportional(13.0),
                    palette.text_secondary,
                );
            }
            let bytes = if item.is_folder || item.is_workspace_doc {
                "—".to_owned()
            } else {
                crate::components::format_bytes(lang, item.size_bytes)
            };
            painter.text(
                egui::pos2(rect.right() - 14.0, y),
                egui::Align2::RIGHT_CENTER,
                bytes,
                egui::FontId::proportional(13.0),
                palette.text_secondary,
            );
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
    lang: Language,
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
        .max_height((ui.clip_rect().bottom() - ui.cursor().top() - 64.0).max(145.0))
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
                    let (tile, resp) =
                        ui.allocate_exact_size(egui::vec2(tile_width, 92.0), egui::Sense::click());
                    let name = format_display_name(item, duplicate_names);

                    resp.widget_info(|| {
                        egui::WidgetInfo::selected(egui::Role::Button, true, selected, &name)
                    });
                    ui.painter().rect_filled(
                        tile,
                        14,
                        if selected {
                            palette.accent_tint
                        } else {
                            palette.bg_surface_elevated
                        },
                    );
                    if resp.hovered() || resp.has_focus() {
                        ui.painter().rect_stroke(
                            tile,
                            14,
                            Stroke::new(1.0, palette.accent),
                            egui::StrokeKind::Inside,
                        );
                    }
                    let icon = egui::Rect::from_min_size(
                        tile.min + egui::vec2(14.0, 13.0),
                        egui::Vec2::splat(27.0),
                    );
                    file_icon(ui.painter(), icon, item, palette);
                    let kind = if item.is_folder {
                        t(lang, TextKey::FolderKind).to_owned()
                    } else if item.is_workspace_doc {
                        "Workspace".into()
                    } else {
                        crate::components::format_bytes(lang, item.size_bytes)
                    };
                    ui.painter().text(
                        tile.right_top() + egui::vec2(-14.0, 27.0),
                        egui::Align2::RIGHT_CENTER,
                        kind,
                        egui::FontId::proportional(13.0),
                        palette.text_secondary,
                    );
                    let area = egui::Rect::from_min_max(
                        tile.min + egui::vec2(14.0, 44.0),
                        tile.max - egui::vec2(14.0, 8.0),
                    );
                    if paint_name(ui, area, &file_caption(item, lang, &name), palette) {
                        resp.clone().on_hover_text(&name);
                    }
                    if resp.clicked() {
                        state.selected_file_id = Some(item.file_id.clone());
                        if resp.double_clicked()
                            && !(item.is_folder && view == CloudViewKind::MyFiles)
                        {
                            state.inspector_open = true;
                        }
                        if state.inspector_open && state.bench_items.is_none() {
                            bridge.send(DaemonCommand::LoadInspector {
                                account_id: account_id.to_owned(),
                                file_id: item.file_id.clone(),
                            });
                        }
                    }
                    if resp.double_clicked() && item.is_folder && view == CloudViewKind::MyFiles {
                        open_folder = Some((item.file_id.clone(), item.name.clone()));
                    }
                }
            });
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
        ui.horizontal_wrapped(|ui| {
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
                if !item.is_folder {
                    ui.label(format!(
                        "{}: {}",
                        t(lang, TextKey::FilesSortSize),
                        crate::components::format_bytes(lang, item.size_bytes)
                    ));
                }
                if !item.modified_time.is_empty() {
                    ui.label(format!(
                        "{}: {}",
                        t(lang, TextKey::FilesSortModified),
                        display_date(&item.modified_time, lang)
                    ))
                    .on_hover_text(&item.modified_time);
                }
                let actions: Vec<_> = [
                    (item.can_edit, TextKey::FilesAllowEdit),
                    (item.can_share, TextKey::FilesAllowShare),
                    (item.can_trash, TextKey::FilesTrash),
                    (item.can_delete, TextKey::FilesDeletePermanent),
                ]
                .into_iter()
                .filter(|(allowed, _)| *allowed)
                .map(|(_, key)| t(lang, key))
                .collect();
                if actions.is_empty() {
                    ui.label(t(lang, TextKey::FilesAccessReadOnly));
                } else {
                    ui.label(format!(
                        "{}: {}",
                        t(lang, TextKey::FilesAllowed),
                        actions.join(", ")
                    ));
                }
                ui.collapsing(t(lang, TextKey::FilesTechnical), |ui| {
                    for (label, value) in [
                        ("ID", &item.file_id),
                        ("MIME", &item.mime_type),
                        (t(lang, TextKey::FilesRevision), &item.head_revision_id),
                        ("SHA-256", &item.sha256_checksum),
                        ("MD5", &item.md5_checksum),
                    ] {
                        if !value.is_empty() {
                            ui.label(
                                RichText::new(format!("{label}: {value}"))
                                    .monospace()
                                    .size(13.0)
                                    .color(palette.text_secondary),
                            );
                        }
                    }
                });
            }
            InspectorTab::Revisions => {
                if snapshot.selected_revisions.is_empty() {
                    ui.label(
                        RichText::new(t(lang, TextKey::FilesNoRevisions))
                            .size(12.0)
                            .color(palette.text_muted),
                    );
                } else {
                    for rev in &snapshot.selected_revisions {
                        ui.label(
                            RichText::new(format!(
                                "{} · {} · {}",
                                rev.revision_id,
                                crate::components::format_bytes(lang, rev.size_bytes),
                                rev.modified_time
                            ))
                            .monospace()
                            .size(13.0),
                        );
                    }
                }
            }
            InspectorTab::Sharing => {
                for perm in &snapshot.selected_permissions {
                    ui.horizontal_wrapped(|ui| {
                        let target = if !perm.email_address.is_empty() {
                            perm.email_address.as_str()
                        } else if !perm.domain.is_empty() {
                            perm.domain.as_str()
                        } else {
                            perm.perm_type.as_str()
                        };
                        let role = |value: &str| match value {
                            "reader" => t(lang, TextKey::FilesReader),
                            "commenter" => t(lang, TextKey::FilesCommenter),
                            "writer" => t(lang, TextKey::FilesWriter),
                            _ => perm.role.as_str(),
                        };
                        ui.label(
                            RichText::new(format!("{target} ({})", role(&perm.role))).size(13.0),
                        );
                        if item.can_share {
                            let next_role = match perm.role.as_str() {
                                "reader" => "commenter",
                                "commenter" => "writer",
                                _ => "reader",
                            };
                            if ui.button(format!("→ {}", role(next_role))).clicked() {
                                bridge.send(DaemonCommand::UpdatePermission {
                                    account_id: account_id.to_owned(),
                                    file_id: item.file_id.clone(),
                                    permission_id: perm.permission_id.clone(),
                                    role: next_role.to_owned(),
                                });
                            }
                            if ui.button(t(lang, TextKey::FilesRemoveAccess)).clicked() {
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
                    ui.horizontal_wrapped(|ui| {
                        ui.selectable_value(
                            &mut state.new_perm_type,
                            "user".to_owned(),
                            t(lang, TextKey::FilesSharedUser),
                        );
                        ui.selectable_value(
                            &mut state.new_perm_type,
                            "anyone".to_owned(),
                            t(lang, TextKey::FilesSharedPublic),
                        );
                    });
                    ui.horizontal_wrapped(|ui| {
                        ui.selectable_value(
                            &mut state.new_perm_role,
                            "reader".to_owned(),
                            t(lang, TextKey::FilesReader),
                        );
                        ui.selectable_value(
                            &mut state.new_perm_role,
                            "commenter".to_owned(),
                            t(lang, TextKey::FilesCommenter),
                        );
                        ui.selectable_value(
                            &mut state.new_perm_role,
                            "writer".to_owned(),
                            t(lang, TextKey::FilesWriter),
                        );
                    });
                    if state.new_perm_type == "anyone" {
                        ui.checkbox(
                            &mut state.new_perm_expansive,
                            t(lang, TextKey::FilesExpansive),
                        )
                        .on_hover_text("enforceExpansiveAccess");
                    } else {
                        ui.add(
                            egui::TextEdit::singleline(&mut state.new_perm_target)
                                .hint_text("email@example.com"),
                        );
                    }
                    if ui.button(t(lang, TextKey::FilesGrantAccess)).clicked() {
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
                        RichText::new(t(lang, TextKey::FilesNoSharing))
                            .size(13.0)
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

fn file_icon(p: &egui::Painter, rect: egui::Rect, item: &DriveNodeDto, palette: Palette) {
    crate::icons::document(p, rect, &item.name, item.is_folder);
    if item.starred {
        let star = egui::Rect::from_center_size(
            rect.right_bottom() - egui::vec2(2.0, 3.0),
            egui::Vec2::splat(14.0),
        );
        p.circle_filled(star.center(), 8.0, palette.bg_surface);
        paint_at(p, IconKind::Starred, star, palette.accent);
    }
}

fn display_date(timestamp: &str, lang: Language) -> String {
    let Some(date) = timestamp.get(..10) else {
        return "—".into();
    };
    let mut parts = date.split('-');
    if let (Some(year), Some(month), Some(day), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
        && year.len() == 4
        && month.len() == 2
        && day.len() == 2
        && [year, month, day]
            .iter()
            .all(|part| part.bytes().all(|b| b.is_ascii_digit()))
    {
        if lang == Language::PtBr {
            format!("{day}/{month}/{year}")
        } else {
            format!("{month}/{day}/{year}")
        }
    } else {
        "—".into()
    }
}

fn file_caption(item: &DriveNodeDto, lang: Language, name: &str) -> String {
    if item.is_shortcut {
        format!("{} · {name}", t(lang, TextKey::FileShortcut))
    } else if item.is_workspace_doc {
        format!("Workspace · {name}")
    } else {
        name.to_owned()
    }
}

fn paint_name(ui: &Ui, rect: egui::Rect, name: &str, palette: Palette) -> bool {
    let mut job = egui::text::LayoutJob::simple_singleline(
        name.to_owned(),
        egui::FontId::proportional(14.5),
        palette.text_primary,
    );
    job.wrap = egui::text::TextWrapping::truncate_at_width(rect.width().max(1.0));
    let galley = ui.painter().layout_job(job);
    let elided = galley.elided;
    ui.painter().galley(
        rect.left_center() - egui::vec2(0.0, galley.size().y / 2.0),
        galley,
        palette.text_primary,
    );
    elided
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
    fn picker_submits_once_to_the_original_folder() {
        let (bridge, mut commands) = DbusBridge::test_channel();
        let mut state = FilesViewState::new();
        state.selected_account_id = Some("a".into());
        state
            .breadcrumbs
            .push(("folder-id".into(), "Reports".into()));
        state.choose_upload(Language::PtBr, "a", &bridge);
        state.choose_upload(Language::PtBr, "a", &bridge);
        let DaemonCommand::ChooseUpload { reply, .. } = commands.try_recv().unwrap() else {
            panic!("expected the portal request")
        };
        state.poll_upload(true, &bridge);
        assert!(commands.try_recv().is_err());
        reply
            .send(Selection::File("/tmp/Relatório #1.pdf".into()))
            .unwrap();
        state.poll_upload(true, &bridge);
        state.poll_upload(true, &bridge);
        let DaemonCommand::UploadFile {
            lang,
            account_id,
            parent_id,
            local_path,
        } = commands.try_recv().unwrap()
        else {
            panic!("expected a file upload")
        };
        assert_eq!(lang, Language::PtBr);
        assert_eq!(account_id, "a");
        assert_eq!(parent_id, "folder-id");
        assert_eq!(local_path, "/tmp/Relatório #1.pdf");
        assert!(commands.try_recv().is_err());
        assert_eq!(state.dialog, FileDialog::None);
    }

    #[test]
    fn cancellation_and_stale_picker_results_never_upload() {
        for case in ["cancel", "account", "drive", "folder", "view"] {
            let (bridge, mut commands) = DbusBridge::test_channel();
            let mut state = FilesViewState::new();
            state.selected_account_id = Some("a".into());
            state.choose_upload(Language::En, "a", &bridge);
            let DaemonCommand::ChooseUpload { reply, .. } = commands.try_recv().unwrap() else {
                panic!("expected the portal request")
            };
            match case {
                "account" => state.selected_account_id = Some("b".into()),
                "drive" => state.active_drive_id = "shared".into(),
                "folder" => state.breadcrumbs.push(("other".into(), "other".into())),
                _ => {}
            }
            reply
                .send(if case == "cancel" {
                    Selection::Cancelled
                } else {
                    Selection::File("/tmp/ignored".into())
                })
                .unwrap();
            state.poll_upload(case != "view", &bridge);
            assert!(commands.try_recv().is_err());
            assert!(state.pending_upload.is_none());
            assert_eq!(state.dialog, FileDialog::None);
        }
    }

    #[test]
    fn unavailable_picker_offers_the_existing_path_input_without_sending() {
        let (bridge, mut commands) = DbusBridge::test_channel();
        let mut state = FilesViewState::new();
        state.selected_account_id = Some("a".into());
        state.choose_upload(Language::En, "a", &bridge);
        let DaemonCommand::ChooseUpload { reply, .. } = commands.try_recv().unwrap() else {
            panic!("expected the portal request")
        };
        reply.send(Selection::Unavailable).unwrap();
        state.poll_upload(true, &bridge);
        assert!(
            matches!(state.dialog,FileDialog::Upload{reason:TextKey::UploadPickerUnavailable,ref local_path} if local_path.is_empty())
        );
        assert!(commands.try_recv().is_err());
    }

    #[test]
    fn column_clicks_reverse_only_the_current_sort() {
        let mut state = FilesViewState::new();
        sort_by(&mut state, SortColumn::Name);
        assert!(!state.sort_asc);
        sort_by(&mut state, SortColumn::Size);
        assert!(state.sort_asc);
        assert_eq!(state.sort_col, SortColumn::Size);
    }

    #[test]
    fn date_labels_preserve_the_drive_calendar_date() {
        assert_eq!(
            display_date("2026-12-18T00:00:00Z", Language::PtBr),
            "18/12/2026"
        );
        assert_eq!(display_date("2026-12-18", Language::En), "12/18/2026");
        assert_eq!(display_date("unknown", Language::PtBr), "—");
    }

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
