use crate::theme::{BadgeColors, Palette, Radius, Spacing};
use clonedrive_core::{Language, TextKey, t};
use egui::{CornerRadius, Frame, Margin, RichText, Stroke, Ui};

/// Renders a high-contrast semantic status badge (`WCAG AA >= 4.5:1`).
pub(crate) fn status_badge(ui: &mut Ui, label: &str, colors: BadgeColors) {
    Frame::new()
        .fill(colors.bg)
        .stroke(Stroke::new(1.0, colors.border))
        .corner_radius(CornerRadius::same(Radius::PILL))
        .inner_margin(Margin::symmetric(10, 4))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let (dot_rect, _) =
                    ui.allocate_exact_size(egui::vec2(7.0, 7.0), egui::Sense::hover());
                ui.painter()
                    .circle_filled(dot_rect.center(), 3.5, colors.fg);
                ui.label(RichText::new(label).size(12.0).strong().color(colors.fg));
            });
        });
}

/// Renders an elevated surface card container with consistent padding and border tokens.
pub(crate) fn surface_card<R>(
    ui: &mut Ui,
    palette: Palette,
    add_contents: impl FnOnce(&mut Ui) -> R,
) -> R {
    Frame::new()
        .fill(palette.bg_surface)
        .stroke(Stroke::new(1.0, palette.border_subtle))
        .corner_radius(CornerRadius::same(Radius::MD))
        .inner_margin(Margin::same(Spacing::LG as i8))
        .show(ui, add_contents)
        .inner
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
                            ui.label(RichText::new(name).size(12.0).color(palette.text_secondary));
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
                            .size(12.0)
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
