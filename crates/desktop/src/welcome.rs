//! First-run artwork and service recovery. All shapes are original native primitives.
use crate::dbus_bridge::{DaemonSnapshot, DbusBridge};
use crate::theme::Palette;
use clonedrive_core::{Language, TextKey, t};
use egui::{Color32, Rect, RichText, Stroke, Ui, vec2};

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
    folder_art(ui, palette, ui.available_width(), true);
    ui.add_space(14.0);
    ui.label(
        RichText::new(t(lang, TextKey::WelcomeTitle))
            .size(30.0)
            .strong(),
    );
    ui.label(
        RichText::new(t(lang, TextKey::WelcomeIntro))
            .color(palette.text_secondary)
            .size(16.0),
    );
}

pub(crate) fn folder_art(ui: &mut Ui, palette: Palette, width: f32, check: bool) {
    let scale = (width / 280.0).min(1.2);
    let (area, _) = ui.allocate_exact_size(vec2(width, 210.0 * scale), egui::Sense::hover());
    let p = ui.painter();
    let point = |x, y| area.center() + vec2(x, y) * scale;
    let block = |x, y, w, h, r, color| {
        p.rect_filled(
            Rect::from_min_size(point(x, y), vec2(w, h) * scale),
            r,
            color,
        );
    };
    let blue = Color32::from_rgb(43, 100, 220);
    let sky = Color32::from_rgb(110, 168, 255);
    let green = Color32::from_rgb(18, 157, 116);
    let paper = Color32::WHITE;
    p.circle_filled(point(0.0, 0.0), 101.0 * scale, palette.accent_tint);
    for (x, y, c) in [
        (-116.0, -22.0, sky),
        (103.0, -69.0, green),
        (-96.0, 66.0, green),
    ] {
        for dir in [vec2(5.0, 0.0), vec2(0.0, 5.0)] {
            p.line_segment(
                [point(x, y) - dir * scale, point(x, y) + dir * scale],
                Stroke::new(2.5, c),
            );
        }
    }
    block(-77.0, -39.0, 61.0, 34.0, 8, blue);
    block(-77.0, -27.0, 150.0, 92.0, 11, blue);
    block(-49.0, -63.0, 99.0, 106.0, 8, sky);
    block(-40.0, -70.0, 99.0, 106.0, 8, paper);
    for (y, w) in [(-53.0, 29.0), (-41.0, 65.0), (-29.0, 52.0)] {
        block(
            -24.0,
            y,
            w,
            5.0,
            3,
            if y < -50.0 {
                blue
            } else {
                Color32::from_rgb(194, 215, 250)
            },
        );
    }
    block(
        -77.0,
        -12.0,
        161.0,
        83.0,
        12,
        Color32::from_rgb(67, 134, 248),
    );
    block(-61.0, 4.0, 37.0, 5.0, 3, Color32::from_rgb(174, 208, 255));
    if !check {
        return;
    }
    for (r, c) in [(31.0, palette.bg_canvas), (27.0, green)] {
        p.circle_filled(point(73.0, 56.0), r * scale, c);
    }
    p.add(egui::Shape::line(
        vec![point(61.0, 56.0), point(70.0, 65.0), point(86.0, 47.0)],
        Stroke::new(4.0 * scale, paper),
    ));
}
