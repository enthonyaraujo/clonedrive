use crate::components::{status_badge, surface_card};
use crate::dbus_bridge::{DaemonCommand, DaemonSnapshot, DbusBridge};
use crate::icons::{IconKind, action};
use crate::theme::{Palette, Radius, Spacing};
use clonedrive_core::{Language, TextKey, t};
use clonedrive_ipc::{MassDeletionGateDto, SyncConflictDto, SyncRootDto};
use egui::{CornerRadius, Frame, Margin, RichText, Stroke, Ui};
use std::collections::HashMap;

/// Per-root inline edit buffers for mode, selective subtrees, and `.clonedriveignore` exclude rules.
#[derive(Debug, Clone)]
struct RootEditBuffer {
    mode: String,
    subtrees_text: String,
    excludes_text: String,
}

/// Interactive UI state for the Stage 05 Sync & Conflicts view (`T5.4`, `SYNC-02/07/08/09`, `T-D01`).
#[derive(Debug, Clone)]
pub(crate) struct SyncViewState {
    pub(crate) selected_account_id: String,
    pub(crate) drive_id_input: String,
    pub(crate) remote_folder_input: String,
    pub(crate) local_path_input: String,
    pub(crate) selected_mode: String,
    pub(crate) subtrees_input: String,
    pub(crate) excludes_input: String,
    add_open: bool,
    edit_buffers: HashMap<String, RootEditBuffer>,
    /// Explicit per-gate confirmation checkboxes (`T-D01`): ALWAYS default to `false`
    /// so destructive confirmation is NEVER pre-selected.
    mass_delete_confirm_checked: HashMap<String, bool>,
}

impl SyncViewState {
    pub(crate) fn new() -> Self {
        Self {
            selected_account_id: String::new(),
            drive_id_input: "my_drive".to_owned(),
            remote_folder_input: "root".to_owned(),
            local_path_input: String::new(),
            selected_mode: "mirror".to_owned(),
            subtrees_input: String::new(),
            excludes_input: String::new(),
            add_open: false,
            edit_buffers: HashMap::new(),
            mass_delete_confirm_checked: HashMap::new(),
        }
    }

    /// Returns whether the user has explicitly ticked the confirmation checkbox for `gate_id`.
    /// Defaults strictly to `false` (`T-D01`).
    #[cfg(test)]
    pub(crate) fn is_mass_delete_confirmed(&self, gate_id: &str) -> bool {
        self.mass_delete_confirm_checked
            .get(gate_id)
            .copied()
            .unwrap_or(false)
    }

    fn ensure_account_selected(&mut self, snapshot: &DaemonSnapshot) {
        if !snapshot
            .accounts
            .iter()
            .any(|a| a.account_id == self.selected_account_id)
        {
            *self = Self::new();
            if let Some(first) = snapshot.accounts.first() {
                self.selected_account_id.clone_from(&first.account_id);
                if snapshot.sync_status.roots.is_empty()
                    && let Some(home) = std::env::home_dir()
                {
                    self.local_path_input = suggested_folder(&home).unwrap_or_default();
                }
            }
        }
    }

    fn edit_buffer_for(&mut self, root: &SyncRootDto) -> &mut RootEditBuffer {
        self.edit_buffers
            .entry(root.root_id.clone())
            .or_insert_with(|| RootEditBuffer {
                mode: root.mode.clone(),
                subtrees_text: root.selected_subtrees.join("\n"),
                excludes_text: root.exclude_rules.join("\n"),
            })
    }
}

// Only propose unused locations. Linking an existing directory could upload private files.
fn suggested_folder(home: &std::path::Path) -> Option<String> {
    if !home.is_absolute() {
        return None;
    }
    (1..=100).find_map(|i| {
        let name = if i == 1 {
            "CloneDrive".to_owned()
        } else {
            format!("CloneDrive {i}")
        };
        let path = home.join(name);
        if std::fs::symlink_metadata(&path).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
        {
            path.to_str().map(str::to_owned)
        } else {
            None
        }
    })
}

/// Renders the Stage 05 Bidirectional Sync, Selective Folders, Exclude Rules, Conflict Resolver,
/// and Mass-Deletion Safety Confirmation view (`T5.4`).
///
/// Strictly reactive: never schedules idle repaints (`0` repaints/sec when idle).
#[allow(clippy::too_many_lines)]
pub(crate) fn render_sync_view(
    ui: &mut Ui,
    palette: Palette,
    lang: Language,
    snapshot: &DaemonSnapshot,
    bridge: &DbusBridge,
    state: &mut SyncViewState,
) {
    state.ensure_account_selected(snapshot);
    let sync = &snapshot.sync_status;

    let attention = sync.pending_mass_deletions > 0 || sync.unresolved_conflicts > 0;
    let active = sync.roots_total.saturating_sub(sync.roots_paused);
    let title = if !snapshot.connected {
        TextKey::DaemonDisconnected
    } else if attention {
        TextKey::SyncAttention
    } else if sync.roots_total == 0 {
        TextKey::SyncChooseFolders
    } else if active == 0 {
        TextKey::BadgePaused
    } else {
        TextKey::SyncAutomatic
    };
    crate::icons::banner(
        ui,
        palette.hero,
        active == 0 || attention || !snapshot.connected,
        |ui| {
            let size = if ui.available_width() < 435. {
                20.
            } else {
                23.
            };
            ui.label(
                RichText::new(t(lang, title))
                    .font(crate::components::heading(ui, size))
                    .color(if attention {
                        palette.conflict.fg
                    } else {
                        palette.text_primary
                    }),
            );
            ui.label(
                RichText::new(t(
                    lang,
                    if sync.roots_total == 0 {
                        TextKey::SyncEmptyRoots
                    } else {
                        TextKey::SyncDescription
                    },
                ))
                .size(14.)
                .color(palette.text_secondary),
            );
            if sync.roots_total > 0 {
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(format!("{}: {}", t(lang, TextKey::ActiveFolders), active))
                            .font(crate::components::heading(ui, 14.))
                            .color(palette.accent),
                    );
                    ui.label(
                        RichText::new(format!(
                            "  ·   {}: {}",
                            t(lang, TextKey::PausedFolders),
                            sync.roots_paused
                        ))
                        .size(14.)
                        .color(palette.text_secondary),
                    );
                });
            }
        },
    );
    if let Some(Err(err)) = &snapshot.sync_feedback {
        ui.colored_label(palette.error.fg, err);
    }
    ui.add_space(Spacing::LG);
    if !sync.roots.is_empty() {
        ui.horizontal(|ui| {
            let compact = ui.available_width() < 608.;
            ui.label(
                RichText::new(t(
                    lang,
                    if compact {
                        TextKey::FoldersShort
                    } else {
                        TextKey::LinkedFolders
                    },
                ))
                .font(crate::components::heading(ui, 18.)),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if state.add_open {
                    if crate::icons::action(
                        ui,
                        crate::icons::IconKind::Close,
                        t(lang, TextKey::TransfersCancel),
                        false,
                    )
                    .clicked()
                    {
                        state.add_open = false;
                    }
                } else if crate::components::primary(
                    ui,
                    palette,
                    &format!("+   {}", t(lang, TextKey::AddFolder)),
                )
                .clicked()
                {
                    state.add_open = true;
                }
                for (count, paused, kind, key) in [
                    (active, true, IconKind::Pause, TextKey::SyncPauseAllButton),
                    (
                        sync.roots_paused,
                        false,
                        IconKind::Play,
                        TextKey::SyncResumeAllButton,
                    ),
                ] {
                    if count <= 1 {
                        continue;
                    }
                    let response = if compact {
                        action(ui, kind, t(lang, key), false)
                    } else {
                        ui.button(t(lang, key))
                    };
                    if response.clicked() {
                        bridge.send(DaemonCommand::SetSyncPaused {
                            account_id: String::new(),
                            root_id: String::new(),
                            paused,
                        });
                    }
                }
            });
        });
        ui.separator();
    }
    if sync.roots.is_empty() || state.add_open {
        render_add_sync_root_card(ui, palette, lang, snapshot, bridge, state);
        ui.separator();
    }
    for root in &sync.roots {
        ui.push_id((&root.account_id, &root.root_id), |ui| {
            render_sync_root_row(ui, palette, lang, root, sync, bridge, state);
        });
        ui.separator();
    }
    ui.add_space(Spacing::LG);
    if !sync.conflicts.is_empty() || sync.unresolved_conflicts > 0 {
        // 4. Guided Conflict Resolution panel (`SYNC-08`, `T-T03`)
        surface_card(ui, palette, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(t(lang, TextKey::SyncConflictsTitle))
                        .size(18.0)
                        .strong()
                        .color(palette.text_primary),
                );
                if !sync.conflicts.is_empty() {
                    ui.add_space(Spacing::SM);
                    status_badge(
                        ui,
                        &format!(
                            "{} {}",
                            sync.conflicts.len(),
                            t(lang, TextKey::BadgeConflict)
                        ),
                        palette.conflict,
                    );
                }
            });
            ui.add_space(Spacing::SM);

            if sync.conflicts.is_empty() {
                ui.label(
                    RichText::new(t(lang, TextKey::SyncNoConflicts))
                        .size(13.0)
                        .color(palette.text_secondary),
                );
            } else {
                for conflict in &sync.conflicts {
                    render_conflict_card(ui, palette, lang, conflict, bridge);
                    ui.add_space(Spacing::SM);
                }
            }
        });
    }
    // 5. Blocking Mass-Deletion Circuit-Breaker Modal (`T-D01`, `SYNC-09`)
    render_mass_delete_modal(ui.ctx(), palette, lang, snapshot, bridge, state);
}

/// Renders the blocking Mass-Deletion Safety Confirmation modal whenever any unconfirmed
/// circuit-breaker gate exists (`T-D01`). Destructive confirmation is NEVER pre-selected.
pub(crate) fn render_mass_delete_modal(
    ctx: &egui::Context,
    palette: Palette,
    lang: Language,
    snapshot: &DaemonSnapshot,
    bridge: &DbusBridge,
    state: &mut SyncViewState,
) {
    let Some(gate) = snapshot.sync_status.mass_delete_gates.first() else {
        return;
    };
    render_single_mass_delete_window(ctx, palette, lang, gate, bridge, state);
}

#[allow(clippy::too_many_lines)]
fn render_single_mass_delete_window(
    ctx: &egui::Context,
    palette: Palette,
    lang: Language,
    gate: &MassDeletionGateDto,
    bridge: &DbusBridge,
    state: &mut SyncViewState,
) {
    let checked = state
        .mass_delete_confirm_checked
        .entry(gate.gate_id.clone())
        .or_insert(false);

    egui::Window::new(t(lang, TextKey::SyncMassDeleteTitle))
        .id(egui::Id::NULL.with(("mass_delete_gate_modal", &gate.gate_id)))
        .collapsible(false)
        .resizable(true)
        .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
        .default_width((ctx.content_rect().width() - 64.0).min(540.0))
        .max_height((ctx.content_rect().height() - 80.0).max(180.0))
        .vscroll(true)
        .frame(
            Frame::new()
                .fill(palette.bg_surface_elevated)
                .stroke(Stroke::new(2.0, palette.error.fg))
                .corner_radius(CornerRadius::same(Radius::MD))
                .inner_margin(Margin::same(Spacing::LG as i8)),
        )
        .show(ctx, |ui| {
            ui.horizontal_wrapped(|ui| {
                status_badge(ui, t(lang, TextKey::BadgeError), palette.error);
                ui.add_space(Spacing::SM);
                ui.label(
                    RichText::new(format!(
                        "{} / {} files ({})",
                        gate.delete_count, gate.total_tracked, gate.direction
                    ))
                    .size(14.0)
                    .strong()
                    .color(palette.text_primary),
                );
            });
            ui.add_space(Spacing::SM);
            ui.label(
                RichText::new(t(lang, TextKey::SyncMassDeleteWarning))
                    .size(13.0)
                    .color(palette.text_secondary),
            );
            ui.add_space(Spacing::SM);

            Frame::new()
                .fill(palette.bg_canvas)
                .stroke(Stroke::new(1.0, palette.border_subtle))
                .corner_radius(CornerRadius::same(Radius::SM))
                .inner_margin(Margin::same(Spacing::SM as i8))
                .show(ui, |ui| {
                    egui::ScrollArea::vertical()
                        .max_height(140.0)
                        .show(ui, |ui| {
                            for path in gate.affected_paths.iter().take(100) {
                                ui.label(
                                    RichText::new(path)
                                        .monospace()
                                        .size(13.0)
                                        .color(palette.text_secondary),
                                );
                            }
                            if gate.affected_paths.len() > 100 {
                                ui.label(
                                    RichText::new(format!(
                                        "… +{} more",
                                        gate.affected_paths.len() - 100
                                    ))
                                    .size(13.0)
                                    .color(palette.text_muted),
                                );
                            }
                        });
                });

            ui.add_space(Spacing::MD);
            // Explicitly unchecked by default (`T-D01`).
            ui.checkbox(checked, t(lang, TextKey::SyncMassDeleteCheckbox));
            ui.add_space(Spacing::MD);

            ui.horizontal_wrapped(|ui| {
                // Safe default action is always enabled and first.
                if ui
                    .button(
                        RichText::new(t(lang, TextKey::SyncMassDeleteCancelSafe))
                            .strong()
                            .color(palette.text_primary),
                    )
                    .clicked()
                {
                    *checked = false;
                    bridge.send(DaemonCommand::ConfirmMassDeletion {
                        account_id: gate.account_id.clone(),
                        gate_id: gate.gate_id.clone(),
                        confirm_delete: false,
                    });
                }

                ui.add_space(Spacing::SM);

                // Destructive confirmation button strictly disabled until checkbox is ticked!
                let confirm_btn = ui.add_enabled(
                    *checked,
                    egui::Button::new(
                        RichText::new(t(lang, TextKey::SyncMassDeleteConfirmAction))
                            .strong()
                            .color(palette.error.fg),
                    ),
                );
                if confirm_btn.clicked() {
                    *checked = false;
                    bridge.send(DaemonCommand::ConfirmMassDeletion {
                        account_id: gate.account_id.clone(),
                        gate_id: gate.gate_id.clone(),
                        confirm_delete: true,
                    });
                }
            });
        });
}

#[allow(clippy::too_many_lines)]
fn render_add_sync_root_card(
    ui: &mut Ui,
    palette: Palette,
    lang: Language,
    snapshot: &DaemonSnapshot,
    bridge: &DbusBridge,
    state: &mut SyncViewState,
) {
    surface_card(ui, palette, |ui| {
        ui.set_width(ui.available_width());
        ui.vertical(|ui| {
            if snapshot.accounts.is_empty() {
                ui.label(
                    RichText::new(t(lang, TextKey::FilesNoAccountHint))
                        .size(13.0)
                        .color(palette.text_secondary),
                );
                return;
            }

            let previous = state.selected_account_id.clone();
            ui.horizontal_wrapped(|ui| {
                egui::ComboBox::from_id_salt("sync_account_selector")
                    .selected_text(
                        snapshot
                            .accounts
                            .iter()
                            .find(|a| a.account_id == state.selected_account_id)
                            .map_or_else(
                                || state.selected_account_id.as_str(),
                                |a| a.email.as_str(),
                            ),
                    )
                    .show_ui(ui, |ui| {
                        for acct in &snapshot.accounts {
                            ui.selectable_value(
                                &mut state.selected_account_id,
                                acct.account_id.clone(),
                                format!("{} <{}>", acct.display_name, acct.email),
                            );
                        }
                    });
            });
            if previous != state.selected_account_id {
                let selected_account_id = state.selected_account_id.clone();
                *state = SyncViewState {
                    selected_account_id,
                    ..SyncViewState::new()
                };
                if let Some(home) = std::env::home_dir() {
                    state.local_path_input = suggested_folder(&home).unwrap_or_default();
                }
            }
            ui.collapsing(t(lang, TextKey::SyncAdvanced), |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(t(lang, TextKey::SyncDriveId))
                            .size(12.5)
                            .color(palette.text_secondary),
                    );
                    ui.add(
                        egui::TextEdit::singleline(&mut state.drive_id_input)
                            .desired_width(120.0)
                            .hint_text("my_drive"),
                    );

                    ui.label(
                        RichText::new(t(lang, TextKey::SyncRemoteFolderLabel))
                            .size(12.5)
                            .color(palette.text_secondary),
                    );
                    ui.add(
                        egui::TextEdit::singleline(&mut state.remote_folder_input)
                            .desired_width(140.0)
                            .hint_text("root"),
                    );
                });
                ui.add_space(Spacing::XS);
                ui.label(
                    RichText::new(t(lang, TextKey::SyncExcludeRulesLabel))
                        .size(13.0)
                        .color(palette.text_secondary),
                );
                ui.add(
                    egui::TextEdit::multiline(&mut state.excludes_input)
                        .desired_rows(2)
                        .desired_width(ui.available_width().min(580.0))
                        .hint_text("node_modules/\n*.tmp"),
                );
            });

            ui.add_space(Spacing::SM);

            ui.vertical(|ui| {
                ui.label(
                    RichText::new(t(lang, TextKey::SyncLocalPathLabel))
                        .size(12.5)
                        .color(palette.text_secondary),
                );
                ui.add(
                    egui::TextEdit::singleline(&mut state.local_path_input)
                        .desired_width(ui.available_width())
                        .hint_text("/home/user/Drive"),
                );
            });

            ui.add_space(Spacing::SM);

            ui.horizontal_wrapped(|ui| {
                ui.radio_value(
                    &mut state.selected_mode,
                    "mirror".to_owned(),
                    t(lang, TextKey::SyncModeMirror),
                );
                ui.radio_value(
                    &mut state.selected_mode,
                    "selective".to_owned(),
                    t(lang, TextKey::SyncModeSelective),
                );
            });

            if state.selected_mode == "selective" {
                ui.add_space(Spacing::XS);
                ui.label(
                    RichText::new(t(lang, TextKey::SyncSelectiveSubtreesLabel))
                        .size(13.0)
                        .color(palette.text_secondary),
                );
                ui.add(
                    egui::TextEdit::multiline(&mut state.subtrees_input)
                        .desired_rows(2)
                        .desired_width(ui.available_width().min(580.0))
                        .hint_text("Documents\nProjects/2026"),
                );
            }

            ui.add_space(Spacing::SM);
            let path = state.local_path_input.trim();
            let absolute = std::path::Path::new(path).is_absolute();
            if !path.is_empty() && !absolute {
                ui.colored_label(palette.error.fg, t(lang, TextKey::SyncPathHint));
            }
            let overlap = absolute
                && snapshot.sync_status.roots.iter().any(|root| {
                    let current = std::path::Path::new(path);
                    let linked = std::path::Path::new(&root.local_path);
                    current.starts_with(linked) || linked.starts_with(current)
                });
            if overlap {
                ui.colored_label(palette.error.fg, t(lang, TextKey::SyncOverlappingFolder));
            }
            let can_add = absolute
                && !overlap
                && !state.selected_account_id.is_empty()
                && !state.drive_id_input.trim().is_empty()
                && !state.remote_folder_input.trim().is_empty()
                && (state.selected_mode != "selective" || !state.subtrees_input.trim().is_empty());
            if ui
                .add_enabled(
                    can_add,
                    egui::Button::new(
                        RichText::new(t(lang, TextKey::SyncAddRootButton))
                            .color(palette.accent_on_fill),
                    )
                    .fill(palette.accent)
                    .corner_radius(20),
                )
                .clicked()
            {
                bridge.send(DaemonCommand::AddSyncRoot {
                    account_id: state.selected_account_id.clone(),
                    drive_id: state.drive_id_input.trim().to_owned(),
                    remote_folder_id: state.remote_folder_input.trim().to_owned(),
                    local_path: state.local_path_input.trim().to_owned(),
                    mode: state.selected_mode.clone(),
                    exclude_rules: parse_lines(&state.excludes_input),
                    selected_subtrees: if state.selected_mode == "selective" {
                        parse_lines(&state.subtrees_input)
                    } else {
                        Vec::new()
                    },
                });
                state.add_open = false;
                state.local_path_input.clear();
            }
        });
    });
}

#[allow(clippy::too_many_lines)]
fn render_sync_root_row(
    ui: &mut Ui,
    palette: Palette,
    lang: Language,
    root: &SyncRootDto,
    sync: &clonedrive_ipc::SyncStatusDto,
    bridge: &DbusBridge,
    state: &mut SyncViewState,
) {
    let has_gate = sync
        .mass_delete_gates
        .iter()
        .any(|g| g.root_id == root.root_id);
    let has_conflict = sync.conflicts.iter().any(|c| c.root_id == root.root_id);

    let width = ui.available_width();
    let compact = width < 710.;
    let name = std::path::Path::new(&root.local_path)
        .file_name()
        .and_then(|v| v.to_str())
        .unwrap_or(&root.local_path);
    let badge = if has_gate {
        (t(lang, TextKey::BadgeError), palette.error)
    } else if has_conflict {
        (t(lang, TextKey::BadgeConflict), palette.conflict)
    } else if root.paused {
        (t(lang, TextKey::TransferPaused), palette.paused)
    } else {
        (t(lang, TextKey::FolderActive), palette.synced)
    };

    let mode = t(
        lang,
        if root.mode == "mirror" {
            TextKey::SyncModeMirror
        } else {
            TextKey::SyncModeSelective
        },
    );
    let details = |ui: &mut Ui| {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 4.;
            ui.label(RichText::new(mode).size(13.5));
            ui.label(
                RichText::new(format!(
                    "{}: {}",
                    t(lang, TextKey::SyncTracked),
                    root.tracked_count
                ))
                .size(12.5)
                .color(palette.text_secondary),
            );
        });
    };
    let rules_id = ui.make_persistent_id("show_folder_rules");
    let mut show_rules = ui.data(|d| d.get_temp::<bool>(rules_id).unwrap_or(false));
    ui.add_space(Spacing::SM);
    ui.horizontal(|ui| {
        let (icon, _) = ui.allocate_exact_size(egui::Vec2::splat(36.), egui::Sense::hover());
        crate::icons::document(ui.painter(), icon, name, true);
        ui.vertical(|ui| {
            ui.set_width(if compact {
                width - 150.
            } else {
                (width * 0.35).min(width - 491.)
            });
            ui.spacing_mut().item_spacing.y = 4.;
            ui.add(
                egui::Label::new(RichText::new(name).font(crate::components::heading(ui, 16.)))
                    .truncate(),
            )
            .on_hover_text(name);
            crate::components::single_line(ui, &root.local_path, 13., palette.text_secondary);
        });
        if !compact {
            details(ui);
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let options = action(
                ui,
                IconKind::More,
                t(lang, TextKey::MoreOptions),
                show_rules,
            );
            egui::Popup::menu(&options).show(|ui| {
                if ui
                    .selectable_label(show_rules, t(lang, TextKey::FolderRules))
                    .clicked()
                {
                    show_rules = !show_rules;
                    ui.data_mut(|d| d.insert_temp(rules_id, show_rules));
                    ui.close();
                }
                if ui
                    .button(
                        RichText::new(t(lang, TextKey::SyncRemoveRootButton))
                            .color(palette.error.fg),
                    )
                    .clicked()
                {
                    bridge.send(DaemonCommand::RemoveSyncRoot {
                        account_id: root.account_id.clone(),
                        root_id: root.root_id.clone(),
                    });
                    ui.close();
                }
            });
            let (kind, key) = if root.paused {
                (IconKind::Play, TextKey::TransfersResume)
            } else {
                (IconKind::Pause, TextKey::TransfersPause)
            };
            if action(ui, kind, t(lang, key), false).clicked() {
                bridge.send(DaemonCommand::SetSyncPaused {
                    account_id: root.account_id.clone(),
                    root_id: root.root_id.clone(),
                    paused: !root.paused,
                });
            }
            if !compact {
                ui.add_space(16.);
                status_badge(ui, badge.0, badge.1);
            }
        });
    });
    if compact {
        ui.horizontal_wrapped(|ui| {
            ui.add_space(38.);
            details(ui);
            status_badge(ui, badge.0, badge.1);
        });
    }
    ui.add_space(Spacing::SM);
    if show_rules {
        let buf = state.edit_buffer_for(root);
        Frame::new()
            .fill(palette.bg_surface_elevated)
            .corner_radius(12)
            .inner_margin(14)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new(t(lang, TextKey::FolderRules)).strong());
                ui.horizontal_wrapped(|ui| {
                    ui.radio_value(
                        &mut buf.mode,
                        "mirror".to_owned(),
                        t(lang, TextKey::SyncModeMirror),
                    );
                    ui.radio_value(
                        &mut buf.mode,
                        "selective".to_owned(),
                        t(lang, TextKey::SyncModeSelective),
                    );
                });
                if buf.mode == "selective" {
                    ui.label(
                        RichText::new(t(lang, TextKey::SyncSelectiveSubtreesLabel))
                            .size(13.0)
                            .color(palette.text_secondary),
                    );
                    ui.add(
                        egui::TextEdit::multiline(&mut buf.subtrees_text)
                            .desired_rows(2)
                            .desired_width(ui.available_width().min(580.0)),
                    );
                }
                ui.label(
                    RichText::new(t(lang, TextKey::SyncExcludeRulesLabel))
                        .size(13.0)
                        .color(palette.text_secondary),
                );
                ui.add(
                    egui::TextEdit::multiline(&mut buf.excludes_text)
                        .desired_rows(2)
                        .desired_width(ui.available_width().min(580.0)),
                );
                if ui.button(t(lang, TextKey::SyncSaveConfigButton)).clicked() {
                    bridge.send(DaemonCommand::UpdateSyncRootConfig {
                        account_id: root.account_id.clone(),
                        root_id: root.root_id.clone(),
                        mode: buf.mode.clone(),
                        exclude_rules: parse_lines(&buf.excludes_text),
                        selected_subtrees: parse_lines(&buf.subtrees_text),
                    });
                }
            });
    }
}

fn render_conflict_card(
    ui: &mut Ui,
    palette: Palette,
    lang: Language,
    conflict: &SyncConflictDto,
    bridge: &DbusBridge,
) {
    Frame::new()
        .fill(palette.bg_canvas)
        .stroke(Stroke::new(1.0, palette.conflict.border))
        .corner_radius(CornerRadius::same(Radius::SM))
        .inner_margin(Margin::same(Spacing::MD as i8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                status_badge(ui, t(lang, TextKey::BadgeConflict), palette.conflict);
                ui.label(
                    RichText::new(&conflict.local_path)
                        .strong()
                        .size(13.0)
                        .color(palette.text_primary),
                );
                ui.label(
                    RichText::new(format!("({})", conflict.reason))
                        .size(13.0)
                        .color(palette.text_muted),
                );
            });

            ui.add_space(Spacing::XS);
            ui.label(
                RichText::new(format!(
                    "{}: {}  [sha256: {}]",
                    t(lang, TextKey::SyncConflictOriginal),
                    conflict.local_path,
                    short_hash(&conflict.local_sha256),
                ))
                .monospace()
                .size(13.0)
                .color(palette.text_secondary),
            );
            ui.label(
                RichText::new(format!(
                    "{}: {}  [sha256: {}]",
                    t(lang, TextKey::SyncConflictCopy),
                    conflict.conflict_copy_path,
                    short_hash(&conflict.conflict_copy_sha256),
                ))
                .monospace()
                .size(13.0)
                .color(palette.text_secondary),
            );

            ui.add_space(Spacing::SM);
            ui.horizontal_wrapped(|ui| {
                if ui.button(t(lang, TextKey::SyncConflictKeepBoth)).clicked() {
                    bridge.send(DaemonCommand::ResolveConflict {
                        account_id: conflict.account_id.clone(),
                        conflict_id: conflict.conflict_id.clone(),
                        resolution: "keep_both".to_owned(),
                    });
                }
                if ui.button(t(lang, TextKey::SyncConflictKeepLocal)).clicked() {
                    bridge.send(DaemonCommand::ResolveConflict {
                        account_id: conflict.account_id.clone(),
                        conflict_id: conflict.conflict_id.clone(),
                        resolution: "keep_local".to_owned(),
                    });
                }
                if ui
                    .button(t(lang, TextKey::SyncConflictKeepRemote))
                    .clicked()
                {
                    bridge.send(DaemonCommand::ResolveConflict {
                        account_id: conflict.account_id.clone(),
                        conflict_id: conflict.conflict_id.clone(),
                        resolution: "keep_remote".to_owned(),
                    });
                }
            });
        });
}

fn parse_lines(raw: &str) -> Vec<String> {
    raw.lines()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .collect()
}

fn short_hash(hex: &str) -> &str {
    if hex.is_empty() {
        "n/a"
    } else if hex.len() > 12 {
        &hex[..12]
    } else {
        hex
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{ResolvedTheme, apply_theme};
    use clonedrive_ipc::SyncStatusDto;
    use std::time::Duration;

    #[test]
    fn first_folder_suggestion_skips_existing_data_and_dangling_links() {
        let dir = std::env::temp_dir().join(format!("clonedrive-folder-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        std::fs::create_dir(dir.join("CloneDrive")).unwrap();
        std::os::unix::fs::symlink(dir.join("missing"), dir.join("CloneDrive 2")).unwrap();
        assert_eq!(
            suggested_folder(&dir).as_deref(),
            dir.join("CloneDrive 3").to_str()
        );
        assert!(!dir.join("CloneDrive 3").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn td01_mass_delete_confirmation_is_never_preselected() {
        let state = SyncViewState::new();
        assert!(
            !state.is_mass_delete_confirmed("gate-001"),
            "T-D01 invariant: destructive mass-deletion confirmation MUST default to false"
        );
    }

    #[test]
    fn sync_view_with_conflicts_and_mass_delete_modal_requests_zero_idle_repaints() {
        let ctx = egui::Context::default();
        let palette = apply_theme(&ctx, ResolvedTheme::Dark);
        let (bridge, _commands) = DbusBridge::test_channel();

        let snapshot = DaemonSnapshot {
            sync_status: SyncStatusDto {
                roots_total: 1,
                roots_paused: 0,
                unresolved_conflicts: 1,
                pending_mass_deletions: 1,
                roots: vec![SyncRootDto {
                    root_id: "root-1".to_owned(),
                    account_id: "acct-1".to_owned(),
                    drive_id: "my_drive".to_owned(),
                    remote_folder_id: "root".to_owned(),
                    local_path: "/home/user/Drive".to_owned(),
                    mode: "selective".to_owned(),
                    paused: false,
                    exclude_rules: vec!["*.tmp".to_owned()],
                    selected_subtrees: vec!["Docs".to_owned()],
                    tracked_count: 60,
                }],
                conflicts: vec![SyncConflictDto {
                    conflict_id: "cf-1".to_owned(),
                    account_id: "acct-1".to_owned(),
                    root_id: "root-1".to_owned(),
                    file_id: "file-42".to_owned(),
                    local_path: "Docs/spec.md".to_owned(),
                    conflict_copy_path: "Docs/spec (conflict 2026-12-10-150000).md".to_owned(),
                    reason: "toctou_post_upload_lineage_race".to_owned(),
                    local_sha256: "aaaaaaaaaaaaaaaa".to_owned(),
                    conflict_copy_sha256: "bbbbbbbbbbbbbbbb".to_owned(),
                    local_mtime: 1_765_000_000,
                    conflict_copy_mtime: 1_765_000_010,
                    detected_at: 1_765_000_010,
                    resolved_at: 0,
                    resolution: String::new(),
                }],
                mass_delete_gates: vec![MassDeletionGateDto {
                    gate_id: "gate-99".to_owned(),
                    account_id: "acct-1".to_owned(),
                    root_id: "root-1".to_owned(),
                    direction: "local_to_remote".to_owned(),
                    delete_count: 55,
                    total_tracked: 60,
                    affected_paths: (0..55).map(|i| format!("Docs/file-{i}.txt")).collect(),
                    created_at: 1_765_000_020,
                }],
            },
            ..DaemonSnapshot::default()
        };

        let mut state = SyncViewState::new();
        // Warm-up + settle pass (first pass lays out Window, second pass settles)
        for _ in 0..3 {
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    render_sync_view(ui, palette, Language::En, &snapshot, &bridge, &mut state);
                });
            });
            out.textures_delta.clear();
        }

        let mut final_out = ctx.run_ui(egui::RawInput::default(), |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                render_sync_view(ui, palette, Language::PtBr, &snapshot, &bridge, &mut state);
            });
        });
        final_out.textures_delta.clear();

        let repaint_delay = final_out
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .map_or(Duration::ZERO, |v| v.repaint_delay);
        assert_eq!(
            repaint_delay,
            Duration::MAX,
            "Sync & Conflicts view must emit ZERO idle repaints (repaint_delay == MAX)"
        );
        assert!(
            !state.is_mass_delete_confirmed("gate-99"),
            "T-D01: gate-99 confirmation checkbox must remain false after rendering modal"
        );
    }
}
