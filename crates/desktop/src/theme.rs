use clonedrive_core::ThemePreference;
use egui::{Color32, Context, CornerRadius, FontId, Margin, Stroke, Style, TextStyle, Visuals};

/// Resolved concrete color mode applied to `egui::Visuals`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ResolvedTheme {
    Light,
    Dark,
}

impl ResolvedTheme {
    /// Resolves a user preference against the detected desktop environment preference.
    pub(crate) const fn resolve(pref: ThemePreference, system_is_dark: bool) -> Self {
        match pref {
            ThemePreference::Light => Self::Light,
            ThemePreference::Dark => Self::Dark,
            ThemePreference::Auto => {
                if system_is_dark {
                    Self::Dark
                } else {
                    Self::Light
                }
            }
        }
    }
}

/// Spacing tokens on a strict 4px spatial grid (`docs/architecture/DESIGN_SYSTEM.md`).
pub(crate) struct Spacing;

impl Spacing {
    pub(crate) const XS: f32 = 4.0;
    pub(crate) const SM: f32 = 8.0;
    pub(crate) const MD: f32 = 12.0;
    pub(crate) const LG: f32 = 16.0;
    pub(crate) const XL: f32 = 24.0;
    pub(crate) const SIDEBAR_WIDTH: f32 = 232.0;
    pub(crate) const INTERACTIVE_MIN_HEIGHT: f32 = 38.0;
}

/// Corner radius tokens.
pub(crate) struct Radius;

impl Radius {
    pub(crate) const SM: u8 = 12;
    pub(crate) const MD: u8 = 16;
    pub(crate) const PILL: u8 = 255;
}

/// Semantic status token pair (foreground + subtle container fill) meeting WCAG AA contrast.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct BadgeColors {
    pub(crate) fg: Color32,
    pub(crate) bg: Color32,
    pub(crate) border: Color32,
}

/// Original `clonedrive` color token palette (Light & Dark, WCAG AA >= 4.5:1 text contrast).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Palette {
    pub(crate) bg_canvas: Color32,
    pub(crate) bg_sidebar: Color32,
    pub(crate) bg_surface: Color32,
    pub(crate) bg_surface_elevated: Color32,
    pub(crate) border_subtle: Color32,
    pub(crate) border_strong: Color32,
    pub(crate) text_primary: Color32,
    pub(crate) text_secondary: Color32,
    pub(crate) text_muted: Color32,
    pub(crate) accent: Color32,
    pub(crate) accent_hover: Color32,
    pub(crate) accent_tint: Color32,
    pub(crate) accent_on_fill: Color32,
    pub(crate) synced: BadgeColors,
    pub(crate) syncing: BadgeColors,
    pub(crate) offline_pinned: BadgeColors,
    pub(crate) conflict: BadgeColors,
    pub(crate) error: BadgeColors,
    pub(crate) paused: BadgeColors,
}

impl Palette {
    /// Returns the palette matching `theme`.
    pub(crate) const fn for_theme(theme: ResolvedTheme) -> Self {
        match theme {
            ResolvedTheme::Light => Self::light(),
            ResolvedTheme::Dark => Self::dark(),
        }
    }

    /// Crisp Nordic-slate Linux light palette.
    pub(crate) const fn light() -> Self {
        Self {
            bg_canvas: Color32::from_rgb(0xF6, 0xF8, 0xFC),
            bg_sidebar: Color32::from_rgb(0xF6, 0xF8, 0xFC),
            bg_surface: Color32::from_rgb(0xFF, 0xFF, 0xFF),
            bg_surface_elevated: Color32::from_rgb(0xF2, 0xF5, 0xF9),
            border_subtle: Color32::from_rgb(0xD8, 0xDE, 0xE9),
            border_strong: Color32::from_rgb(0xBC, 0xC6, 0xD6),
            text_primary: Color32::from_rgb(0x1F, 0x1F, 0x1F),
            text_secondary: Color32::from_rgb(0x4B, 0x55, 0x63),
            text_muted: Color32::from_rgb(0x5B, 0x67, 0x7A),
            accent: Color32::from_rgb(0x0B, 0x57, 0xD0),
            accent_hover: Color32::from_rgb(0x17, 0x4E, 0xB0),
            accent_tint: Color32::from_rgb(0xC2, 0xE7, 0xFF),
            accent_on_fill: Color32::WHITE,
            synced: BadgeColors {
                fg: Color32::from_rgb(0x15, 0x73, 0x47),
                bg: Color32::from_rgb(0xE6, 0xF4, 0xEC),
                border: Color32::from_rgb(0xB7, 0xE2, 0xC9),
            },
            syncing: BadgeColors {
                fg: Color32::from_rgb(0x0B, 0x57, 0xD0),
                bg: Color32::from_rgb(0xC2, 0xE7, 0xFF),
                border: Color32::from_rgb(0xBF, 0xD7, 0xFB),
            },
            offline_pinned: BadgeColors {
                fg: Color32::from_rgb(0x0F, 0x76, 0x6E),
                bg: Color32::from_rgb(0xE6, 0xF6, 0xF4),
                border: Color32::from_rgb(0xB3, 0xE3, 0xDD),
            },
            conflict: BadgeColors {
                fg: Color32::from_rgb(0x9A, 0x45, 0x06),
                bg: Color32::from_rgb(0xFE, 0xF3, 0xC7),
                border: Color32::from_rgb(0xF5, 0xD2, 0x7A),
            },
            error: BadgeColors {
                fg: Color32::from_rgb(0xB9, 0x1C, 0x1C),
                bg: Color32::from_rgb(0xFE, 0xE2, 0xE2),
                border: Color32::from_rgb(0xF7, 0xB9, 0xB9),
            },
            paused: BadgeColors {
                fg: Color32::from_rgb(0x47, 0x55, 0x69),
                bg: Color32::from_rgb(0xE2, 0xE8, 0xF0),
                border: Color32::from_rgb(0xCB, 0xD5, 0xE1),
            },
        }
    }

    /// Carbon-graphite native Linux dark palette.
    pub(crate) const fn dark() -> Self {
        Self {
            bg_canvas: Color32::from_rgb(0x1B, 0x1B, 0x1F),
            bg_sidebar: Color32::from_rgb(0x1B, 0x1B, 0x1F),
            bg_surface: Color32::from_rgb(0x12, 0x13, 0x16),
            bg_surface_elevated: Color32::from_rgb(0x24, 0x26, 0x2B),
            border_subtle: Color32::from_rgb(0x33, 0x35, 0x3B),
            border_strong: Color32::from_rgb(0x3B, 0x45, 0x59),
            text_primary: Color32::from_rgb(0xED, 0xF1, 0xF7),
            text_secondary: Color32::from_rgb(0xB4, 0xBE, 0xCA),
            text_muted: Color32::from_rgb(0x8B, 0x97, 0xA8),
            accent: Color32::from_rgb(0xA8, 0xC7, 0xFA),
            accent_hover: Color32::from_rgb(0x7D, 0xB1, 0xFF),
            accent_tint: Color32::from_rgb(0x06, 0x46, 0x5D),
            accent_on_fill: Color32::from_rgb(0x0D, 0x14, 0x22),
            synced: BadgeColors {
                fg: Color32::from_rgb(0x6E, 0xE7, 0xB7),
                bg: Color32::from_rgb(0x13, 0x2E, 0x24),
                border: Color32::from_rgb(0x1F, 0x51, 0x3F),
            },
            syncing: BadgeColors {
                fg: Color32::from_rgb(0x7D, 0xB1, 0xFF),
                bg: Color32::from_rgb(0x06, 0x46, 0x5D),
                border: Color32::from_rgb(0x2D, 0x4B, 0x7A),
            },
            offline_pinned: BadgeColors {
                fg: Color32::from_rgb(0x5E, 0xEA, 0xD4),
                bg: Color32::from_rgb(0x12, 0x32, 0x36),
                border: Color32::from_rgb(0x1D, 0x52, 0x57),
            },
            conflict: BadgeColors {
                fg: Color32::from_rgb(0xFB, 0xBF, 0x24),
                bg: Color32::from_rgb(0x3A, 0x2B, 0x12),
                border: Color32::from_rgb(0x61, 0x47, 0x1B),
            },
            error: BadgeColors {
                fg: Color32::from_rgb(0xF8, 0x71, 0x71),
                bg: Color32::from_rgb(0x3B, 0x18, 0x1B),
                border: Color32::from_rgb(0x6B, 0x28, 0x2E),
            },
            paused: BadgeColors {
                fg: Color32::from_rgb(0xCB, 0xD5, 0xE1),
                bg: Color32::from_rgb(0x28, 0x30, 0x3E),
                border: Color32::from_rgb(0x3D, 0x48, 0x5C),
            },
        }
    }
}

/// Applies the `clonedrive` Design System typography, spacing, and color tokens to `egui`.
pub(crate) fn apply_theme(ctx: &Context, theme: ResolvedTheme) -> Palette {
    let palette = Palette::for_theme(theme);

    let mut visuals = match theme {
        ResolvedTheme::Light => Visuals::light(),
        ResolvedTheme::Dark => Visuals::dark(),
    };

    visuals.panel_fill = palette.bg_canvas;
    visuals.window_fill = palette.bg_surface;
    visuals.extreme_bg_color = palette.bg_surface_elevated;
    visuals.faint_bg_color = palette.bg_surface_elevated;
    visuals.override_text_color = Some(palette.text_primary);
    visuals.selection.bg_fill = palette.accent_tint;
    visuals.selection.stroke = Stroke::new(1.5, palette.accent);

    visuals.widgets.noninteractive.bg_fill = palette.bg_surface;
    visuals.widgets.noninteractive.weak_bg_fill = palette.bg_surface_elevated;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, palette.border_subtle);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, palette.text_primary);
    visuals.widgets.noninteractive.corner_radius = CornerRadius::same(Radius::SM);

    visuals.widgets.inactive.bg_fill = palette.bg_surface_elevated;
    visuals.widgets.inactive.weak_bg_fill = palette.bg_surface_elevated;
    visuals.widgets.inactive.bg_stroke = Stroke::NONE;
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, palette.text_primary);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(Radius::SM);

    visuals.widgets.hovered.bg_fill = palette.accent_tint;
    visuals.widgets.hovered.weak_bg_fill = palette.accent_tint;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, palette.accent);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, palette.text_primary);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(Radius::SM);

    visuals.widgets.active.bg_fill = palette.accent_tint;
    visuals.widgets.active.weak_bg_fill = palette.accent_tint;
    visuals.widgets.active.bg_stroke = Stroke::new(1.5, palette.accent_hover);
    // egui also uses the active foreground for every strong label.
    visuals.widgets.active.fg_stroke = Stroke::new(1.0, palette.text_primary);
    visuals.widgets.active.corner_radius = CornerRadius::same(Radius::SM);

    visuals.window_corner_radius = CornerRadius::same(Radius::MD);
    visuals.window_stroke = Stroke::new(1.0, palette.border_subtle);

    let mut style = Style {
        visuals,
        ..Style::default()
    };

    style.spacing.item_spacing = egui::vec2(Spacing::SM, Spacing::SM);
    style.spacing.icon_width = 18.0;
    style.spacing.button_padding = egui::vec2(Spacing::MD, Spacing::SM);
    style.spacing.window_margin = Margin::same(Spacing::LG as i8);
    style.spacing.interact_size = egui::vec2(40.0, Spacing::INTERACTIVE_MIN_HEIGHT);

    style
        .text_styles
        .insert(TextStyle::Heading, FontId::proportional(21.0));
    style
        .text_styles
        .insert(TextStyle::Body, FontId::proportional(15.0));
    style
        .text_styles
        .insert(TextStyle::Button, FontId::proportional(14.5));
    style
        .text_styles
        .insert(TextStyle::Small, FontId::proportional(13.0));
    style
        .text_styles
        .insert(TextStyle::Monospace, FontId::monospace(12.5));

    // Disable unnecessary continuous animations so reactive 0-idle repaint holds strictly.
    style.animation_time = 0.0;

    let egui_theme = match theme {
        ResolvedTheme::Light => egui::Theme::Light,
        ResolvedTheme::Dark => egui::Theme::Dark,
    };
    ctx.set_style_of(egui_theme, style);
    ctx.set_theme(egui_theme);
    palette
}

#[cfg(test)]
mod tests {
    use super::*;

    fn relative_luminance(c: Color32) -> f64 {
        let to_linear = |v: u8| {
            let s = f64::from(v) / 255.0;
            if s <= 0.03928 {
                s / 12.92
            } else {
                ((s + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * to_linear(c.r()) + 0.7152 * to_linear(c.g()) + 0.0722 * to_linear(c.b())
    }

    fn contrast_ratio(a: Color32, b: Color32) -> f64 {
        let la = relative_luminance(a);
        let lb = relative_luminance(b);
        let (hi, lo) = if la > lb { (la, lb) } else { (lb, la) };
        (hi + 0.05) / (lo + 0.05)
    }

    #[test]
    fn strong_labels_stay_readable_after_applying_either_theme() {
        for theme in [ResolvedTheme::Dark, ResolvedTheme::Light] {
            let ctx = Context::default();
            let palette = apply_theme(&ctx, theme);
            let foreground = ctx
                .style_of(match theme {
                    ResolvedTheme::Dark => egui::Theme::Dark,
                    ResolvedTheme::Light => egui::Theme::Light,
                })
                .visuals
                .strong_text_color();
            assert!(contrast_ratio(foreground, palette.bg_surface) >= 4.5);
            assert!(contrast_ratio(foreground, palette.bg_canvas) >= 4.5);
        }
    }

    #[test]
    fn palettes_meet_wcag_aa_text_contrast() {
        for palette in [Palette::light(), Palette::dark()] {
            assert!(contrast_ratio(palette.text_primary, palette.bg_surface) >= 7.0);
            assert!(contrast_ratio(palette.text_secondary, palette.bg_surface) >= 4.5);
            assert!(contrast_ratio(palette.text_muted, palette.bg_surface) >= 4.5);
            assert!(contrast_ratio(palette.accent, palette.bg_surface) >= 4.5);

            for badge in [
                palette.synced,
                palette.syncing,
                palette.offline_pinned,
                palette.conflict,
                palette.error,
                palette.paused,
            ] {
                assert!(
                    contrast_ratio(badge.fg, badge.bg) >= 4.5,
                    "badge failed WCAG AA 4.5:1 contrast: {badge:?}"
                );
            }
        }
    }
}
