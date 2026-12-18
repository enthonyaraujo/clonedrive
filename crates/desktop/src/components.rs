use crate::theme::{BadgeColors, Palette, Radius, Spacing};
use clonedrive_core::{Language, TextKey, t};
use egui::{CornerRadius, Frame, Margin, RichText, Stroke, Ui};

/// Renders a high-contrast semantic status badge (`WCAG AA >= 4.5:1`).
pub(crate) fn status_badge(ui: &mut Ui, label: &str, colors: BadgeColors) {
    let galley = ui.painter().layout_no_wrap(
        label.to_owned(),
        egui::FontId::proportional(13.0),
        colors.fg,
    );
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(galley.size().x + 34.0, 28.0),
        egui::Sense::hover(),
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, label));
    ui.painter().rect(
        rect,
        Radius::PILL,
        colors.bg,
        Stroke::new(1.0, colors.border),
        egui::StrokeKind::Inside,
    );
    ui.painter()
        .circle_filled(rect.left_center() + egui::vec2(13.0, 0.0), 3.5, colors.fg);
    ui.painter().galley(
        rect.left_center() + egui::vec2(23.0, -galley.size().y / 2.0),
        galley,
        colors.fg,
    );
}

/// Shared sections use the parent's surface. Only inset controls have their own fill.
pub(crate) fn surface_card<R>(
    ui: &mut Ui,
    _palette: Palette,
    add_contents: impl FnOnce(&mut Ui) -> R,
) -> R {
    ui.vertical(add_contents).inner
}

pub(crate) fn primary(ui: &mut Ui, palette: Palette, label: &str) -> egui::Response {
    ui.add(
        egui::Button::new(RichText::new(label).color(palette.accent_on_fill).strong())
            .fill(palette.accent)
            .corner_radius(20)
            .min_size(egui::vec2(0.0, 40.0)),
    )
}

pub(crate) fn tab(ui: &mut Ui, palette: Palette, active: bool, label: &str) -> egui::Response {
    let ink = if active {
        palette.accent
    } else {
        palette.text_secondary
    };
    let r = ui.add(
        egui::Button::new(RichText::new(label).color(ink).strong())
            .frame_when_inactive(false)
            .min_size(egui::vec2(0.0, 40.0)),
    );
    if active {
        let mut bar = r.rect.shrink2(egui::vec2(9.0, 0.0));
        bar.min.y = bar.max.y - 3.0;
        ui.painter().rect_filled(bar, 2, ink);
    }
    r
}

pub(crate) fn single_line(ui: &mut Ui, value: &str, size: f32, color: egui::Color32) {
    ui.add(egui::Label::new(RichText::new(value).size(size).color(color)).truncate())
        .on_hover_text(value);
}

/// Renders an honest empty-state panel for capabilities scheduled in Stages 02–07.
///
/// Follows the non-negotiable rule: never simulate unimplemented features as working.
#[allow(dead_code)]
pub(crate) fn scheduled_stage_panel(
    ui: &mut Ui,
    palette: Palette,
    lang: Language,
    stage_tag: &str,
    notice_key: TextKey,
) {
    surface_card(ui, palette, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            status_badge(ui, stage_tag, palette.syncing);
            ui.add_space(Spacing::SM);
            ui.label(
                RichText::new(t(lang, TextKey::StageScheduledTitle))
                    .size(15.5)
                    .strong()
                    .color(palette.text_primary),
            );
        });
        ui.add_space(Spacing::MD);
        ui.label(
            RichText::new(t(lang, notice_key))
                .size(13.5)
                .color(palette.text_secondary),
        );
    });
}

/// Interactive Design System gallery + 1,000-row virtualized list used both for visual inspection
/// and for the empirical Fedora 45 AccessKit (`H-03`) scroll benchmark.
pub(crate) fn design_system_gallery(
    ui: &mut Ui,
    palette: Palette,
    lang: Language,
    virtual_scroll_offset: Option<f32>,
) {
    surface_card(ui, palette, |ui| {
        ui.label(
            RichText::new(t(lang, TextKey::SettingsDesignGallery))
                .size(15.5)
                .strong()
                .color(palette.text_primary),
        );
        ui.add_space(Spacing::MD);

        // Status badge family
        ui.horizontal_wrapped(|ui| {
            status_badge(ui, t(lang, TextKey::BadgeSynced), palette.synced);
            status_badge(ui, t(lang, TextKey::BadgeSyncing), palette.syncing);
            status_badge(
                ui,
                t(lang, TextKey::BadgeOfflinePinned),
                palette.offline_pinned,
            );
            status_badge(ui, t(lang, TextKey::BadgeConflict), palette.conflict);
            status_badge(ui, t(lang, TextKey::BadgeError), palette.error);
            status_badge(ui, t(lang, TextKey::BadgePaused), palette.paused);
        });

        ui.add_space(Spacing::LG);

        // Color swatches
        ui.horizontal_wrapped(|ui| {
            for (name, color) in [
                ("Canvas", palette.bg_canvas),
                ("Sidebar", palette.bg_sidebar),
                ("Surface", palette.bg_surface),
                ("Elevated", palette.bg_surface_elevated),
                ("Accent", palette.accent),
                ("Border", palette.border_strong),
            ] {
                Frame::new()
                    .fill(palette.bg_surface_elevated)
                    .stroke(Stroke::new(1.0, palette.border_subtle))
                    .corner_radius(CornerRadius::same(Radius::SM))
                    .inner_margin(Margin::same(8))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let (swatch, _) = ui
                                .allocate_exact_size(egui::vec2(16.0, 16.0), egui::Sense::hover());
                            ui.painter()
                                .rect_filled(swatch, CornerRadius::same(4), color);
                            ui.label(RichText::new(name).size(13.0).color(palette.text_secondary));
                        });
                    });
            }
        });

        ui.add_space(Spacing::LG);

        // Virtualized 1,000-row table preview (used for H-03 AccessKit scroll audit)
        ui.label(
            RichText::new("Virtualized Row Stress Harness (1,000 synthetic rows — H-03 Audit)")
                .size(12.5)
                .strong()
                .color(palette.text_secondary),
        );
        ui.add_space(Spacing::SM);

        let mut scroll_area = egui::ScrollArea::vertical()
            .id_salt("design_system_virtual_rows")
            .max_height(220.0)
            .auto_shrink([false, false]);

        if let Some(offset) = virtual_scroll_offset {
            scroll_area = scroll_area.vertical_scroll_offset(offset);
        }

        scroll_area.show_rows(ui, 26.0, 1_000, |ui, row_range| {
            for idx in row_range {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!("#{idx:04}"))
                            .monospace()
                            .size(13.0)
                            .color(palette.text_muted),
                    );
                    ui.label(
                        RichText::new(format!("synthetic-dataset-item-{idx:04}.bin"))
                            .size(12.5)
                            .color(palette.text_primary),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let size_kib = (idx % 512) + 4;
                        ui.label(
                            RichText::new(format!("{size_kib} KiB"))
                                .monospace()
                                .size(11.5)
                                .color(palette.text_secondary),
                        );
                    });
                });
            }
        });
    });
}
