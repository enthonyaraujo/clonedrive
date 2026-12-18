use crate::components::{status_badge, surface_card};
use crate::dbus_bridge::{DaemonCommand, DaemonSnapshot, DbusBridge, RemovalState};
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
    revoke_remote: bool,
    purge_local: bool,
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
    render_removal_feedback(ui, palette, lang, snapshot.removal);
    render_linked_accounts_card(ui, palette, lang, snapshot, state);
    render_removal_dialog(ui.ctx(), palette, lang, snapshot, bridge, state);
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
    state: &mut AccountsViewState,
) {
    surface_card(ui, palette, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_wrapped(|ui| {
            paint_icon(ui, IconKind::Accounts, 18.0, palette.accent);
            ui.label(
                RichText::new(t(lang, TextKey::AccountsLinkedTitle))
                    .font(crate::components::heading(ui, 18.))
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
            ui.push_id(&acct.account_id, |ui| {
                ui.add_enabled_ui(snapshot.removal != RemovalState::Pending, |ui| {
                    render_account_row(ui, palette, lang, acct, state);
                });
            });
            ui.add_space(Spacing::SM);
        }
    });
}

fn render_account_row(
    ui: &mut Ui,
    palette: Palette,
    lang: Language,
    acct: &AccountSummary,
    state: &mut AccountsViewState,
) {
    egui::Frame::new()
        .fill(palette.hero)
        .corner_radius(16)
        .inner_margin(16)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let wide = ui.available_width() > 605.;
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
                    if wide {
                        ui.set_width(ui.available_width() - 225.);
                    }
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
                if wide {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        render_account_row_actions(ui, palette, lang, acct, state);
                    });
                }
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

            if !wide {
                render_account_row_actions(ui, palette, lang, acct, state);
            }
        });
}

fn render_account_row_actions(
    ui: &mut Ui,
    palette: Palette,
    lang: Language,
    acct: &AccountSummary,
    state: &mut AccountsViewState,
) {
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
        ui.ctx().request_repaint();
    }
}

pub(crate) fn render_removal_feedback(
    ui: &mut Ui,
    palette: Palette,
    lang: Language,
    removal: RemovalState,
) {
    let (key, color) = match removal {
        RemovalState::Idle => return,
        RemovalState::Pending => (TextKey::AccountsRemoving, palette.text_secondary),
        RemovalState::Removed => (TextKey::AccountsRemoved, palette.synced.fg),
        RemovalState::Failed => (TextKey::AccountsRemoveFailed, palette.error.fg),
    };
    ui.colored_label(color, t(lang, key));
}

fn render_removal_dialog(
    ctx: &egui::Context,
    palette: Palette,
    lang: Language,
    snapshot: &DaemonSnapshot,
    bridge: &DbusBridge,
    state: &mut AccountsViewState,
) {
    let Some(id) = state.confirming_remove_id.as_deref() else {
        return;
    };
    let Some(account) = snapshot.accounts.iter().find(|a| a.account_id == id) else {
        state.confirming_remove_id = None;
        return;
    };
    let mut confirm = false;
    let mut cancel = false;
    let bounds = ctx.content_rect();
    let dialog = egui::Modal::new(egui::Id::unique(("remove-account", id)))
        .frame(
            egui::Frame::window(&ctx.global_style())
                .inner_margin(22)
                .corner_radius(20),
        )
        .show(ctx, |ui| {
            ui.set_width((bounds.width() - 76.0).clamp(160.0, 430.0));
            ui.spacing_mut().item_spacing.y = 10.0;
            ui.label(
                RichText::new(t(lang, TextKey::AccountsRemoveTitle))
                    .size(21.0)
                    .strong(),
            );
            egui::ScrollArea::vertical()
                .max_height((bounds.height() - 200.0).max(70.0))
                .show(ui, |ui| {
                    ui.label(RichText::new(&account.email).strong().color(palette.accent));
                    ui.label(t(lang, TextKey::AccountsRemoveHint));
                    ui.checkbox(
                        &mut state.revoke_remote,
                        t(lang, TextKey::AccountsRevokeRemote),
                    );
                    ui.checkbox(&mut state.purge_local, t(lang, TextKey::AccountsPurgeLocal));
                    if state.purge_local {
                        ui.colored_label(palette.error.fg, t(lang, TextKey::AccountsPurgeWarning));
                    }
                });
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                cancel = ui.button(t(lang, TextKey::AccountsCancelButton)).clicked();
                confirm = ui
                    .add(
                        egui::Button::new(
                            RichText::new(t(lang, TextKey::AccountsConfirmRemove))
                                .color(palette.error.fg),
                        )
                        .fill(palette.error.bg)
                        .stroke(egui::Stroke::new(1.0, palette.error.border)),
                    )
                    .clicked();
            });
        });
    let dismiss = cancel || dialog.should_close();
    if confirm && !dismiss && snapshot.connected && snapshot.removal != RemovalState::Pending {
        bridge.send(DaemonCommand::RemoveAccount {
            account_id: account.account_id.clone(),
            revoke_remote: state.revoke_remote,
            delete_local_state: state.purge_local,
        });
    }
    if confirm || dismiss {
        state.confirming_remove_id = None;
        state.purge_local = false;
        ctx.request_repaint();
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
    fn disconnect_requires_a_separate_modal_confirmation() {
        let ctx = egui::Context::default();
        let palette = crate::theme::apply_theme(&ctx, crate::theme::ResolvedTheme::Dark);
        let lang = Language::PtBr;
        let mut state = AccountsViewState::new();
        let (bridge, mut commands) = DbusBridge::test_channel();
        let snapshot = DaemonSnapshot {
            connected: true,
            accounts: vec![AccountSummary {
                account_id: "test-id".into(),
                email: "test@example.org".into(),
                display_name: "Test".into(),
                auth_mode: "byoc".into(),
                auth_state: "authenticated".into(),
                testing_mode_hint: false,
                last_auth_error: String::new(),
                state_dir: String::new(),
                cache_dir: String::new(),
                mount_dir: String::new(),
            }],
            ..Default::default()
        };
        let mut frame = |events| {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(520.0, 420.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| render_accounts_view(ui, palette, lang, &snapshot, &bridge, &mut state),
            );
            out.textures_delta.clear();
            out
        };
        let mut click = |key| {
            frame(vec![]);
            let output = frame(vec![]);
            let pos = output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.galley.text() == t(lang, key) => {
                        Some(text.pos + text.galley.size() * 0.5)
                    }
                    _ => None,
                })
                .expect("visible button");
            assert!((0.0..520.0).contains(&pos.x) && (0.0..420.0).contains(&pos.y));
            for pressed in [true, false] {
                frame(vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ]);
            }
            frame(vec![]);
        };
        click(TextKey::AccountsRemoveButton);
        assert!(
            ctx.memory(|m| m.top_modal_layer().is_some()),
            "the first click must open a modal"
        );
        assert!(commands.try_recv().is_err());
        click(TextKey::AccountsCancelButton);
        assert!(ctx.memory(|m| m.top_modal_layer().is_none()));
        assert!(commands.try_recv().is_err());
        click(TextKey::AccountsRemoveButton);
        click(TextKey::AccountsConfirmRemove);
        assert!(
            matches!(commands.try_recv(), Ok(DaemonCommand::RemoveAccount {
            account_id, revoke_remote: true, delete_local_state: false,
        }) if account_id == "test-id")
        );
        assert!(commands.try_recv().is_err());
    }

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
