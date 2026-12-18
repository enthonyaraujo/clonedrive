//! First-run artwork and service recovery. All shapes are original native primitives.
use crate::dbus_bridge::{DaemonSnapshot, DbusBridge};
use crate::theme::Palette;
use clonedrive_core::{Language, TextKey, t};
use egui::{RichText, Ui};

pub(crate) fn service_help(
    ui: &mut Ui,
    lang: Language,
    snapshot: &DaemonSnapshot,
    bridge: &mut DbusBridge,
) {
    const START: &str = "systemctl --user start clonedrived.service";
    if snapshot.last_error.is_none() {
        ui.label(t(lang, TextKey::ServiceWaiting));
        return;
    }
    ui.heading(t(lang, TextKey::ServiceError));
    ui.label(t(lang, TextKey::ServiceHelp));
    ui.code(START);
    ui.horizontal_wrapped(|ui| {
        if ui.button(t(lang, TextKey::CopyCommand)).clicked() {
            ui.ctx().copy_text(START.to_owned());
        }
        if ui.button(t(lang, TextKey::ActionRetryConnection)).clicked() {
            bridge.reconnect(ui.ctx());
        }
    });
}

pub(crate) fn intro(ui: &mut Ui, palette: Palette, lang: Language) {
    crate::icons::welcome_art(ui, palette.bg_canvas);
    ui.add_space(14.0);
    ui.label(
        RichText::new(t(lang, TextKey::WelcomeTitle)).font(crate::components::heading(ui, 28.)),
    );
    ui.label(
        RichText::new(t(lang, TextKey::WelcomeIntro))
            .color(palette.text_secondary)
            .size(16.0),
    );
}
