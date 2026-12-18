use crate::components::{status_badge, surface_card};
use crate::dbus_bridge::{DaemonCommand, DaemonSnapshot, DbusBridge};
use crate::icons::{IconKind, paint_icon};
use crate::theme::{Palette, Spacing};
use clonedrive_core::{Language, TextKey, t};
use clonedrive_ipc::AccountSummary;
use egui::{RichText, TextEdit, Ui};

/// Advanced custom credential ownership mode inside the collapsible BYOC section.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum WizardAuthMode {
    #[default]
    Byoc,
    PersonalTesting,
}

impl WizardAuthMode {
    const fn as_ipc_str(self) -> &'static str {
        match self {
            Self::Byoc => "byoc",
            Self::PersonalTesting => "personal_testing",
        }
    }
}

/// UI state for the Accounts view, default Google sign-in, and optional BYOC advanced section.
///
/// `client_secret` is cleared immediately upon submission to `clonedrived`.
#[derive(Debug, Default)]
pub(crate) struct AccountsViewState {
    pub(crate) mode: WizardAuthMode,
    pub(crate) client_id: String,
    pub(crate) client_secret: String,
    pub(crate) confirming_remove_id: Option<String>,
    pub(crate) revoke_remote: bool,
    pub(crate) purge_local: bool,
}

impl AccountsViewState {
    pub(crate) fn new() -> Self {
        Self {
            revoke_remote: true,
            ..Self::default()
        }
    }
}

/// Renders the native Accounts management view with one-click Google sign-in and optional
/// collapsible BYOC advanced settings.
pub(crate) fn render_accounts_view(
    ui: &mut Ui,
    palette: Palette,
    lang: Language,
    snapshot: &DaemonSnapshot,
    bridge: &DbusBridge,
    state: &mut AccountsViewState,
) {
    render_linked_accounts_card(ui, palette, lang, snapshot, bridge, state);
    ui.add_space(Spacing::LG);
    render_connect_account_card(ui, palette, lang, snapshot, bridge, state);
}

fn format_auth_mode_label(auth_mode: &str, lang: Language) -> &str {
    match auth_mode {
        "byoc" => t(lang, TextKey::AccountsModeByoc),
        "personal_testing" => t(lang, TextKey::AccountsModePersonal),
        other => other,
    }
}

fn render_linked_accounts_card(
    ui: &mut Ui,
    palette: Palette,
    lang: Language,
    snapshot: &DaemonSnapshot,
    bridge: &DbusBridge,
    state: &mut AccountsViewState,
) {
    surface_card(ui, palette, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            paint_icon(ui, IconKind::Accounts, 18.0, palette.accent);
            ui.label(
                RichText::new(t(lang, TextKey::AccountsLinkedTitle))
                    .size(15.5)
                    .strong()
                    .color(palette.text_primary),
            );
        });
        ui.add_space(Spacing::SM);

        if snapshot.accounts.is_empty() {
            ui.label(
                RichText::new(t(lang, TextKey::AccountsEmptyHint))
                    .size(13.0)
                    .color(palette.text_secondary),
            );
            return;
        }

        for acct in &snapshot.accounts {
            render_account_row(ui, palette, lang, acct, bridge, state);
            ui.add_space(Spacing::SM);
        }
    });
}

fn render_account_row(
    ui: &mut Ui,
    palette: Palette,
    lang: Language,
    acct: &AccountSummary,
    bridge: &DbusBridge,
    state: &mut AccountsViewState,
) {
    egui::Frame::new()
        .fill(palette.bg_surface_elevated)
        .stroke(egui::Stroke::new(1.0, palette.border_subtle))
        .corner_radius(egui::CornerRadius::same(6))
        .inner_margin(egui::Margin::same(12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(format!("{}  <{}>", acct.display_name, acct.email))
                        .size(13.5)
                        .strong()
                        .color(palette.text_primary),
                );
                ui.add_space(Spacing::SM);
                let (badge_label, badge_colors) = match acct.auth_state.as_str() {
                    "authenticated" => (
                        t(lang, TextKey::AccountsStatusAuthenticated),
                        palette.synced,
                    ),
                    "reauth_required" => (
                        t(lang, TextKey::AccountsStatusReauthRequired),
                        palette.conflict,
                    ),
                    _ => (t(lang, TextKey::AccountsStatusSignedOut), palette.paused),
                };
                status_badge(ui, badge_label, badge_colors);
                status_badge(
                    ui,
                    format_auth_mode_label(&acct.auth_mode, lang),
                    palette.syncing,
                );
            });

            ui.add_space(Spacing::XS);
            ui.label(
                RichText::new(format!(
                    "ID: {} · state: {}",
                    acct.account_id, acct.state_dir
                ))
                .monospace()
                .size(11.5)
                .color(palette.text_muted),
            );

            if acct.testing_mode_hint {
                ui.add_space(Spacing::XS);
                ui.label(
                    RichText::new(t(lang, TextKey::AccountsTestingCaveat))
                        .size(12.0)
                        .color(palette.conflict.fg),
                );
            }

            if !acct.last_auth_error.is_empty() {
                ui.add_space(Spacing::XS);
                ui.label(
                    RichText::new(&acct.last_auth_error)
                        .size(12.0)
                        .color(palette.error.fg),
                );
            }

            ui.add_space(Spacing::SM);
            render_account_row_actions(ui, palette, lang, acct, bridge, state);
        });
}

fn render_account_row_actions(
    ui: &mut Ui,
    palette: Palette,
    lang: Language,
    acct: &AccountSummary,
    bridge: &DbusBridge,
    state: &mut AccountsViewState,
) {
    let confirming = state.confirming_remove_id.as_deref() == Some(&acct.account_id);
    if confirming {
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(
                &mut state.revoke_remote,
                t(lang, TextKey::AccountsRevokeRemote),
            );
            ui.checkbox(&mut state.purge_local, t(lang, TextKey::AccountsPurgeLocal));
        });
        ui.add_space(Spacing::XS);
        ui.horizontal(|ui| {
            if ui
                .button(
                    RichText::new(t(lang, TextKey::AccountsConfirmRemove)).color(palette.error.fg),
                )
                .clicked()
            {
                bridge.send(DaemonCommand::RemoveAccount {
                    account_id: acct.account_id.clone(),
                    revoke_remote: state.revoke_remote,
                    delete_local_state: state.purge_local,
                });
                state.confirming_remove_id = None;
                state.purge_local = false;
            }
            if ui.button(t(lang, TextKey::AccountsCancelButton)).clicked() {
                state.confirming_remove_id = None;
            }
        });
        return;
    }

    if ui.button(t(lang, TextKey::AccountsRemoveButton)).clicked() {
        state.confirming_remove_id = Some(acct.account_id.clone());
        state.revoke_remote = true;
        state.purge_local = false;
    }
}

fn render_connect_account_card(
    ui: &mut Ui,
    palette: Palette,
    lang: Language,
    snapshot: &DaemonSnapshot,
    bridge: &DbusBridge,
    state: &mut AccountsViewState,
) {
    surface_card(ui, palette, |ui| {
        ui.set_width(ui.available_width());
        ui.label(
            RichText::new(t(lang, TextKey::AccountsWizardTitle))
                .size(15.5)
                .strong()
                .color(palette.text_primary),
        );
        ui.add_space(Spacing::XS);
        ui.label(
            RichText::new(t(lang, TextKey::AccountsConnectSubtitle))
                .size(12.5)
                .color(palette.text_secondary),
        );

        ui.add_space(Spacing::MD);
        ui.horizontal(|ui| {
            ui.selectable_value(
                &mut state.mode,
                WizardAuthMode::Byoc,
                t(lang, TextKey::AccountsModeByoc),
            );
            ui.selectable_value(
                &mut state.mode,
                WizardAuthMode::PersonalTesting,
                t(lang, TextKey::AccountsModePersonal),
            );
        });

        if state.mode == WizardAuthMode::PersonalTesting {
            ui.add_space(Spacing::SM);
            egui::Frame::new()
                .fill(palette.conflict.bg)
                .stroke(egui::Stroke::new(1.0, palette.conflict.border))
                .corner_radius(egui::CornerRadius::same(6))
                .inner_margin(egui::Margin::same(10))
                .show(ui, |ui| {
                    ui.label(
                        RichText::new(t(lang, TextKey::AccountsTestingCaveat))
                            .size(12.0)
                            .color(palette.conflict.fg),
                    );
                });
        }

        ui.add_space(Spacing::MD);
        render_credentials_inputs(ui, palette, lang, state);

        ui.add_space(Spacing::MD);
        let can_submit =
            snapshot.connected && !snapshot.login_in_progress && !state.client_id.trim().is_empty();
        let btn_text = if snapshot.login_in_progress {
            t(lang, TextKey::AccountsSigningIn)
        } else {
            t(lang, TextKey::AccountsSignInButton)
        };
        let submit_btn = egui::Button::new(
            RichText::new(btn_text)
                .size(13.5)
                .strong()
                .color(palette.accent_on_fill),
        )
        .fill(palette.accent)
        .min_size(egui::vec2(220.0, 36.0));

        if ui.add_enabled(can_submit, submit_btn).clicked() {
            let submitted_secret = std::mem::take(&mut state.client_secret);
            bridge.send(DaemonCommand::StartLogin {
                auth_mode: state.mode.as_ipc_str().to_owned(),
                client_id: state.client_id.trim().to_owned(),
                client_secret: submitted_secret,
            });
        }

        if let Some(ref feedback) = snapshot.login_feedback {
            ui.add_space(Spacing::SM);
            match feedback {
                Ok(msg) => {
                    ui.label(RichText::new(msg).color(palette.synced.fg));
                }
                Err(err) => {
                    ui.label(RichText::new(err).color(palette.error.fg));
                }
            }
        }

        ui.add_space(Spacing::SM);
        ui.label(
            RichText::new(t(lang, TextKey::AccountsNoTokensNotice))
                .size(11.5)
                .color(palette.text_muted),
        );
    });
}

fn render_credentials_inputs(
    ui: &mut Ui,
    palette: Palette,
    lang: Language,
    state: &mut AccountsViewState,
) {
    ui.label(
        RichText::new(t(lang, TextKey::AccountsClientIdLabel))
            .size(12.5)
            .strong()
            .color(palette.text_secondary),
    );
    ui.add(
        TextEdit::singleline(&mut state.client_id)
            .desired_width(480.0)
            .hint_text("1234567890-xxxx.apps.googleusercontent.com"),
    );

    ui.add_space(Spacing::SM);
    ui.label(
        RichText::new(t(lang, TextKey::AccountsClientSecretLabel))
            .size(12.5)
            .strong()
            .color(palette.text_secondary),
    );
    ui.add(
        TextEdit::singleline(&mut state.client_secret)
            .password(true)
            .desired_width(480.0)
            .hint_text("GOCSPX-..."),
    );
}
