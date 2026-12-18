use crate::components::{status_badge, surface_card};
use crate::dbus_bridge::{DaemonCommand, DaemonSnapshot, DbusBridge};
use crate::icons::{IconKind, paint_icon};
use crate::theme::{Palette, Spacing};
use clonedrive_core::{Language, TextKey, t};
use clonedrive_ipc::AccountSummary;
use egui::{RichText, TextEdit, Ui};

use secrecy::SecretString;
use zeroize::Zeroizing;

/// Keep the masked input out of debug representations and clear it on submission.
#[derive(Default)]
pub(crate) struct AccountsViewState {
    testing: bool,
    client_id: String,
    client_secret: Zeroizing<String>,
    cloud_result: Option<std::io::Result<()>>,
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
    surface_card(ui, palette, |ui| {
        ui.set_width(ui.available_width());
        ui.collapsing(t(lang, TextKey::AccountsWizardTitle), |ui| {
            render_login_form(ui, palette, lang, snapshot, bridge, state);
        });
    });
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
        ui.horizontal_wrapped(|ui| {
            paint_icon(ui, IconKind::Accounts, 18.0, palette.accent);
            ui.label(
                RichText::new(t(lang, TextKey::AccountsLinkedTitle))
                    .size(18.0)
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
        .corner_radius(16)
        .inner_margin(16)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let (rect, _) =
                    ui.allocate_exact_size(egui::Vec2::splat(44.0), egui::Sense::hover());
                ui.painter()
                    .circle_filled(rect.center(), 22.0, palette.accent_tint);
                let initial = acct
                    .display_name
                    .chars()
                    .next()
                    .or_else(|| acct.email.chars().next())
                    .unwrap_or('?')
                    .to_uppercase()
                    .to_string();
                ui.painter().text(
                    rect.center(),
                    egui::Align2::CENTER_CENTER,
                    initial,
                    egui::FontId::proportional(20.0),
                    palette.accent,
                );
                ui.vertical(|ui| {
                    if !acct.display_name.is_empty() {
                        crate::components::single_line(
                            ui,
                            &acct.display_name,
                            17.0,
                            palette.text_primary,
                        );
                    }
                    crate::components::single_line(ui, &acct.email, 14.0, palette.text_secondary);
                });
            });
            ui.horizontal_wrapped(|ui| {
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
                ui.label(
                    RichText::new(format_auth_mode_label(&acct.auth_mode, lang))
                        .size(13.0)
                        .color(palette.text_secondary),
                );
            });

            if acct.testing_mode_hint {
                ui.add_space(Spacing::XS);
                ui.label(
                    RichText::new(t(lang, TextKey::AccountsTestingCaveat))
                        .size(13.0)
                        .color(palette.conflict.fg),
                );
            }

            if !acct.last_auth_error.is_empty() {
                ui.add_space(Spacing::XS);
                ui.label(
                    RichText::new(&acct.last_auth_error)
                        .size(13.0)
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
        ui.horizontal_wrapped(|ui| {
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

    if ui
        .add(
            egui::Button::new(
                RichText::new(t(lang, TextKey::AccountsRemoveButton)).color(palette.error.fg),
            )
            .frame_when_inactive(false),
        )
        .clicked()
    {
        state.confirming_remove_id = Some(acct.account_id.clone());
        state.revoke_remote = true;
        state.purge_local = false;
    }
}

fn valid_client_id(input: &str) -> bool {
    input
        .trim()
        .strip_suffix(".apps.googleusercontent.com")
        .is_some_and(|prefix| {
            !prefix.is_empty()
                && prefix
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}

fn valid_secret(input: &str) -> bool {
    !input.trim().is_empty() && input.trim().bytes().all(|b| b.is_ascii_graphic())
}

fn login_error(error: &str) -> TextKey {
    let message = error.to_ascii_lowercase();
    if message.contains("secret service") || message.contains("keyring") {
        TextKey::AuthKeyring
    } else if message.contains("access_denied") || message.contains("denied") {
        TextKey::AuthDenied
    } else if message.contains("timed out") || message.contains("timeout") {
        TextKey::AuthTimeout
    } else {
        TextKey::AuthFailed
    }
}

fn render_credential_guide(ui: &mut Ui, lang: Language, state: &mut AccountsViewState) {
    ui.collapsing(t(lang, TextKey::CloudGuide), |ui| {
        for key in [
            TextKey::CloudProject,
            TextKey::CloudAudience,
            TextKey::CloudScopes,
        ] {
            ui.label(t(lang, key));
        }
        if ui.link(t(lang, TextKey::CloudOpen)).clicked() {
            state.cloud_result = Some(open::that_detached("https://console.cloud.google.com/"));
        }
        if matches!(state.cloud_result, Some(Err(_))) {
            ui.label(t(lang, TextKey::CloudOpenFailed));
        }
    });
}

fn credential_field(
    ui: &mut Ui,
    lang: Language,
    value: &mut String,
    secret: bool,
) -> egui::Response {
    let hint = if secret {
        "••••••••••••••••"
    } else {
        "123456-abc.apps.googleusercontent.com"
    };
    let field = ui.add(
        TextEdit::singleline(value)
            .password(secret)
            .desired_width(f32::INFINITY)
            .margin(egui::Margin::symmetric(12, 11))
            .hint_text(hint),
    );
    field.context_menu(|ui| {
        if ui.button(t(lang, TextKey::Paste)).clicked() {
            ui.close();
            field.request_focus();
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::RequestPaste);
        }
    });
    field
}

pub(crate) fn render_login_form(
    ui: &mut Ui,
    palette: Palette,
    lang: Language,
    snapshot: &DaemonSnapshot,
    bridge: &DbusBridge,
    state: &mut AccountsViewState,
) {
    ui.label(
        RichText::new(t(lang, TextKey::AccountsConnectSubtitle))
            .size(15.0)
            .color(palette.text_secondary),
    );
    ui.add_space(6.0);
    render_credential_guide(ui, lang, state);
    ui.add_space(10.0);
    let mut enter = false;
    ui.add_enabled_ui(!snapshot.login_in_progress, |ui| {
        let id_label = ui.label(RichText::new(t(lang, TextKey::AccountsClientIdLabel)).strong());
        let id = credential_field(ui, lang, &mut state.client_id, false).labelled_by(id_label.id);
        if !state.client_id.is_empty() && !id.has_focus() && !valid_client_id(&state.client_id) {
            ui.colored_label(palette.error.fg, t(lang, TextKey::ClientIdInvalid));
        }
        ui.add_space(4.0);
        let secret_label =
            ui.label(RichText::new(t(lang, TextKey::AccountsClientSecretLabel)).strong());
        let secret =
            credential_field(ui, lang, &mut state.client_secret, true).labelled_by(secret_label.id);
        enter = secret.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        if !state.client_secret.is_empty()
            && !secret.has_focus()
            && !valid_secret(&state.client_secret)
        {
            ui.colored_label(palette.error.fg, t(lang, TextKey::SecretRequired));
        }
        ui.checkbox(&mut state.testing, t(lang, TextKey::AccountsModePersonal));
        if state.testing {
            ui.label(
                RichText::new(t(lang, TextKey::AccountsTestingCaveat))
                    .small()
                    .color(palette.text_secondary),
            );
        }
    });
    let ready = snapshot.connected
        && !snapshot.login_in_progress
        && valid_client_id(&state.client_id)
        && valid_secret(&state.client_secret);
    let label = if snapshot.login_in_progress {
        TextKey::AccountsSigningIn
    } else {
        TextKey::AccountsSignInButton
    };
    let button = egui::Button::new((
        egui::Atom::grow(),
        RichText::new(t(lang, label))
            .size(15.0)
            .strong()
            .color(palette.accent_on_fill),
        egui::Atom::grow(),
    ))
    .min_size(egui::vec2(ui.available_width(), 44.0))
    .corner_radius(22)
    .fill(palette.accent);
    if ui.add_enabled(ready, button).clicked() || (ready && enter) {
        let secret = std::mem::take(&mut state.client_secret);
        bridge.send(DaemonCommand::StartLogin {
            auth_mode: if state.testing {
                "personal_testing"
            } else {
                "byoc"
            }
            .to_owned(),
            client_id: state.client_id.trim().to_owned(),
            client_secret: SecretString::from(secret.trim().to_owned()),
        });
    }
    if let Some(Err(error)) = &snapshot.login_feedback {
        ui.colored_label(palette.error.fg, t(lang, login_error(error)));
    }
    ui.label(
        RichText::new(t(lang, TextKey::AccountsNoTokensNotice))
            .size(12.5)
            .color(palette.text_muted),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paste_targets_only_the_focused_credential() {
        let ctx = egui::Context::default();
        let mut state = AccountsViewState::new();
        let sample = "123-example.apps.googleusercontent.com";
        for (focus_secret, paste) in [
            (false, None),
            (true, Some(sample)),
            (true, Some("sample-value")),
        ] {
            let mut input = egui::RawInput::default();
            if let Some(text) = paste {
                input.events.push(egui::Event::Paste(text.to_owned()));
            }
            let mut output = ctx.run_ui(input, |ui| {
                let id = credential_field(ui, Language::PtBr, &mut state.client_id, false);
                let secret = credential_field(ui, Language::PtBr, &mut state.client_secret, true);
                if focus_secret {
                    secret.request_focus();
                } else {
                    id.request_focus();
                }
            });
            output.textures_delta.clear();
        }
        assert_eq!(state.client_id, sample);
        assert_eq!(state.client_secret.as_str(), "sample-value");
    }

    #[test]
    fn desktop_login_rejects_missing_or_misplaced_credentials() {
        for id in [
            "",
            "person@example.org",
            ".apps.googleusercontent.com",
            "foo bar.apps.googleusercontent.com",
            "id.apps.googleusercontent.com.example.org",
        ] {
            assert!(!valid_client_id(id));
        }
        assert!(valid_client_id(" 123-example.apps.googleusercontent.com\n"));
        assert!(!valid_secret("  "));
        assert!(!valid_secret("two words"));
        assert!(valid_secret(" sample-value "));
    }
}
