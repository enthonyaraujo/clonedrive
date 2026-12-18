//! Original vector artwork. Coordinates are in logical points, scaled by egui.
use egui::{
    Align2, Color32, FontId, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, Ui, Vec2, pos2, vec2,
};

/// Original minimalist geometric icons for `clonedrive` (zero proprietary Google assets).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum IconKind {
    BrandMark,
    Overview,
    MyFiles,
    Shared,
    Recents,
    Starred,
    Trash,
    Transfers,
    Sync,
    Accounts,
    Settings,
    Disk,
    Filter,
    Search,
    More,
    List,
    Grid,
    Pause,
    Play,
    Close,
    Info,
    Up,
    Down,
    Check,
}

/// Paints a crisp `HiDPI` vector icon inside `ui`.
pub(crate) fn paint_icon(ui: &mut Ui, kind: IconKind, size: f32, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), egui::Sense::hover());
    paint_at(ui.painter(), kind, rect, color);
}

pub(crate) fn paint_at(painter: &Painter, kind: IconKind, rect: Rect, color: Color32) {
    Canvas {
        p: painter,
        dark: color.r() > 120,
        hero: Color32::TRANSPARENT,
    }
    .icon(kind, rect.center().x, rect.center().y, rect.width(), color);
}

pub(crate) fn action(ui: &mut Ui, kind: IconKind, label: &str, selected: bool) -> egui::Response {
    let response = ui.add(
        egui::Button::new("")
            .frame_when_inactive(false)
            .selected(selected)
            .min_size(Vec2::splat(36.)),
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), label));
    let ink = if selected {
        ui.visuals().hyperlink_color
    } else {
        ui.style().interact(&response).fg_stroke.color
    };
    paint_at(
        ui.painter(),
        kind,
        Rect::from_center_size(response.rect.center(), Vec2::splat(19.)),
        ink,
    );
    response.on_hover_text(label)
}

pub(crate) fn document(p: &Painter, rect: Rect, name: &str, folder: bool) {
    Canvas {
        p,
        dark: false,
        hero: Color32::TRANSPARENT,
    }
    .file(name, rect.center().x, rect.center().y, rect.width(), folder);
}

pub(crate) fn welcome_art(ui: &mut Ui, background: Color32) {
    let width = ui.available_width();
    let scale = (width / 278.).min(1.35);
    let (rect, _) = ui.allocate_exact_size(vec2(width, 168. * scale), egui::Sense::hover());
    Canvas {
        p: ui.painter(),
        dark: ui.visuals().dark_mode,
        hero: background,
    }
    .art(rect.center().x, rect.center().y, scale, true);
}

pub(crate) fn banner(ui: &mut Ui, hero: Color32, folder: bool, contents: impl FnOnce(&mut Ui)) {
    let roomy = ui.available_width() >= 715.;
    let width = ui.available_width();
    let margin = if width < 540. { 16 } else { 26 };
    let frame = egui::Frame::new()
        .corner_radius(18)
        .fill(hero)
        .inner_margin(egui::Margin::symmetric(margin, 18))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            if roomy {
                ui.set_min_height(128.);
            }
            ui.vertical(|ui| {
                ui.set_width(ui.available_width() - if roomy { 280. } else { 0. });
                contents(ui);
            });
        });
    if roomy && ui.is_rect_visible(frame.response.rect) {
        let rect = frame.response.rect;
        Canvas {
            p: ui.painter(),
            dark: ui.visuals().dark_mode,
            hero,
        }
        .art(rect.right() - 157., rect.center().y, 0.96, folder);
    }
}
fn c(n: u32) -> Color32 {
    Color32::from_rgb((n >> 16) as u8, (n >> 8) as u8, n as u8)
}
fn pt(x: f32, y: f32) -> Pos2 {
    pos2(x, y)
}
fn r(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect::from_min_size(pt(x, y), vec2(w, h))
}

struct Canvas<'a> {
    p: &'a Painter,
    dark: bool,
    hero: Color32,
}

#[allow(
    clippy::many_single_char_names,
    clippy::too_many_lines,
    clippy::too_many_arguments,
    clippy::unreadable_literal
)]
impl Canvas<'_> {
    fn fill(&self, rect: Rect, rad: u8, color: Color32) {
        self.p.rect_filled(rect, rad, color);
    }
    fn edge(&self, rect: Rect, rad: u8, color: Color32) {
        self.p
            .rect_stroke(rect, rad, Stroke::new(1., color), StrokeKind::Inside);
    }
    fn circle(&self, x: f32, y: f32, a: f32, k: Color32) {
        self.p.circle_filled(pt(x, y), a, k);
    }
    fn path(&self, a: &[(f32, f32)], width: f32, color: Color32) {
        self.p.add(Shape::line(
            a.iter().map(|&(x, y)| pt(x, y)).collect(),
            Stroke::new(width, color),
        ));
    }
    fn poly(&self, a: &[(f32, f32)], color: Color32) {
        self.p.add(Shape::convex_polygon(
            a.iter().map(|&(x, y)| pt(x, y)).collect(),
            color,
            Stroke::NONE,
        ));
    }
    fn arc(&self, x: f32, y: f32, rad: f32, start: f32, end: f32, width: f32, ink: Color32) {
        self.p.add(Shape::line(
            (0..=32)
                .map(|i| {
                    let a = start + (end - start) * i as f32 / 32.;
                    pt(x + rad * a.cos(), y + rad * a.sin())
                })
                .collect(),
            Stroke::new(width, ink),
        ));
    }
    fn cloud(&self, x: f32, y: f32, s: f32, k: Color32) {
        self.circle(x - s * 0.24, y + s * 0.08, s * 0.23, k);
        self.circle(x + s * 0.25, y + s * 0.08, s * 0.23, k);
        self.circle(x, y - s * 0.055, s * 0.315, k);
        self.fill(r(x - s * 0.23, y, s * 0.48, s * 0.31), 0, k);
    }
    fn icon(&self, key: IconKind, x: f32, y: f32, s: f32, k: Color32) {
        let v = s / 24.;
        let a = x - s / 2.;
        let b = y - s / 2.;
        let u = 1.8 * v;
        let line = |coords: &[(f32, f32)]| {
            self.path(
                &coords
                    .iter()
                    .map(|(x, y)| (a + x * v, b + y * v))
                    .collect::<Vec<_>>(),
                u,
                k,
            );
        };
        let dot = |i: f32, j: f32, z: f32| self.circle(a + i * v, b + j * v, z * v, k);
        let ring = |i: f32, j: f32, z: f32| {
            self.p
                .circle_stroke(pt(a + i * v, b + j * v), z * v, Stroke::new(u, k));
        };
        let boxx = |i: f32, j: f32, w: f32, h: f32, m: u8| {
            self.p.rect_stroke(
                r(a + i * v, b + j * v, w * v, h * v),
                m,
                Stroke::new(u, k),
                StrokeKind::Middle,
            );
        };
        match key {
            IconKind::Overview => {
                line(&[
                    (3., 10.),
                    (12., 2.8),
                    (21., 10.),
                    (21., 20.),
                    (20., 21.),
                    (14.7, 21.),
                    (14.7, 14.),
                    (9.3, 14.),
                    (9.3, 21.),
                    (4., 21.),
                    (3., 20.),
                    (3., 10.),
                ]);
            }
            IconKind::MyFiles => {
                line(&[
                    (2., 7.),
                    (2., 5.),
                    (3., 4.),
                    (9., 4.),
                    (12., 7.),
                    (20., 7.),
                    (22., 9.),
                    (22., 18.5),
                    (20., 20.),
                    (4., 20.),
                    (2., 18.5),
                    (2., 7.),
                ]);
            }
            IconKind::Shared | IconKind::Accounts => {
                ring(9., 8., 3.6);
                self.arc(a + 9. * v, b + 20. * v, 6.6 * v, 3.17, 6.25, u, k);
                self.arc(a + 15. * v, b + 8. * v, 3.2 * v, -1.48, 1.48, u, k);
                self.arc(a + 15. * v, b + 20. * v, 6.5 * v, 4.95, 6.20, u, k);
            }
            IconKind::Recents => {
                ring(12., 12., 9.2);
                line(&[(12., 6.), (12., 12.), (16., 14.5)]);
            }
            IconKind::Starred => {
                line(&[
                    (12., 2.2),
                    (15.1, 8.6),
                    (22., 9.6),
                    (17., 14.5),
                    (18.2, 21.),
                    (12., 17.9),
                    (5.8, 21.),
                    (7., 14.5),
                    (2., 9.6),
                    (8.9, 8.6),
                    (12., 2.2),
                ]);
            }
            IconKind::Trash => {
                line(&[(3., 6.), (21., 6.)]);
                line(&[(9., 6.), (9., 3.), (15., 3.), (15., 6.)]);
                line(&[
                    (5., 6.),
                    (6.4, 20.),
                    (7.4, 21.),
                    (16.6, 21.),
                    (17.6, 20.),
                    (19., 6.),
                ]);
                line(&[(10., 9.), (10., 17.)]);
                line(&[(14., 9.), (14., 17.)]);
            }
            IconKind::Sync => {
                self.arc(x, y, 8.5 * v, 3.4, 5.99, u, k);
                self.arc(x, y, 8.5 * v, 0.26, 2.85, u, k);
                line(&[(20.6, 4.), (20.6, 10.), (14.7, 10.)]);
                line(&[(3.4, 20.), (3.4, 14.), (9.3, 14.)]);
            }
            IconKind::Settings => {
                ring(12., 12., 3.);
                let points = (0..=32)
                    .map(|i| {
                        let angle = i as f32 * std::f32::consts::TAU / 32. + 0.1;
                        let l = if i % 4 < 2 { 9.9 } else { 7.8 };
                        (12. + l * angle.cos(), 12. + l * angle.sin())
                    })
                    .collect::<Vec<_>>();
                line(&points);
            }
            IconKind::Search => {
                ring(10., 10., 6.9);
                line(&[(15., 15.), (21., 21.)]);
            }
            IconKind::More => {
                for j in [5., 12., 19.] {
                    dot(12., j, 1.65);
                }
            }
            IconKind::Down => line(&[(6., 9.), (12., 15.), (18., 9.)]),
            IconKind::Check => line(&[(4., 12.), (9.5, 17.5), (20., 6.5)]),
            IconKind::Filter => {
                for (j, i) in [(7., 15.), (17., 9.)] {
                    line(&[(3., j), (i - 2.6, j)]);
                    line(&[(i + 2.6, j), (21., j)]);
                    ring(i, j, 2.6);
                }
            }
            IconKind::Transfers => {
                line(&[(12., 3.), (12., 15.)]);
                line(&[(6., 10.), (12., 16.), (18., 10.)]);
                line(&[(4., 17.), (4., 21.), (20., 21.), (20., 17.)]);
            }
            IconKind::Up => {
                line(&[(12., 21.), (12., 4.)]);
                line(&[(5., 11.), (12., 4.), (19., 11.)]);
            }
            IconKind::Info => {
                ring(12., 12., 9.);
                dot(12., 7.5, 1.25);
                line(&[(12., 11.), (12., 17.)]);
            }
            IconKind::List => {
                for j in [5.5, 12., 18.5] {
                    dot(4., j, 1.45);
                    line(&[(8., j), (21., j)]);
                }
            }
            IconKind::Grid => {
                for i in [3., 14.] {
                    for j in [3., 14.] {
                        boxx(i, j, 7., 7., 1);
                    }
                }
            }
            IconKind::Pause => {
                for i in [7., 14.] {
                    self.fill(r(a + i * v, b + 5. * v, 3. * v, 14. * v), 1, k);
                }
            }
            IconKind::Play => self.poly(
                &[
                    (x - 4. * v, y - 7. * v),
                    (x + 7. * v, y),
                    (x - 4. * v, y + 7. * v),
                ],
                k,
            ),
            IconKind::Close => {
                line(&[(5., 5.), (19., 19.)]);
                line(&[(19., 5.), (5., 19.)]);
            }
            IconKind::Disk => {
                line(&[(2., 14.), (5., 5.), (19., 5.), (22., 14.)]);
                boxx(2., 13., 20., 7., 2);
                dot(17., 16.5, 1.1);
            }
            IconKind::BrandMark => {
                self.cloud(x, y, s, k);
                self.path(
                    &[
                        (x - s * 0.19, y),
                        (x - s * 0.05, y + s * 0.13),
                        (x + s * 0.205, y - s * 0.14),
                    ],
                    s * 0.077,
                    if self.dark {
                        c(0x152d52)
                    } else {
                        Color32::WHITE
                    },
                );
            }
        }
    }
    fn file(&self, name: &str, x: f32, y: f32, size: f32, folder: bool) {
        let v = size / 28.;
        let white = Color32::WHITE;
        if folder {
            self.fill(
                r(x - 13. * v, y - 10. * v, 12. * v, 12. * v),
                3,
                c(0x507bc1),
            );
            self.fill(r(x - 13. * v, y - 7. * v, 26. * v, 17. * v), 3, c(0x729fe8));
            self.fill(r(x - 13. * v, y - 5. * v, 26. * v, 15. * v), 3, c(0x6695df));
            return;
        }
        let extension = name
            .rsplit_once('.')
            .map_or("", |(_, ext)| ext)
            .to_ascii_lowercase();
        let ext = extension.as_str();
        let ink = c(match ext {
            "pdf" => 0xe55047,
            "xlsx" => 0x199864,
            "zip" => 0xb38039,
            "png" | "jpg" => 0x9460d6,
            "pptx" => 0xe68131,
            _ => 0x387bea,
        });
        self.fill(r(x - 10. * v, y - 13. * v, 20. * v, 26. * v), 3, ink);
        self.poly(
            &[
                (x + 3. * v, y - 13. * v),
                (x + 3. * v, y - 6. * v),
                (x + 10. * v, y - 6. * v),
            ],
            Color32::from_white_alpha(150),
        );
        match ext {
            "pdf" => {
                self.p.text(
                    pt(x, y + 3. * v),
                    Align2::CENTER_CENTER,
                    "PDF",
                    FontId::proportional(8.3 * v),
                    white,
                );
            }
            "xlsx" => {
                self.edge(r(x - 6. * v, y - 3. * v, 12. * v, 11. * v), 1, white);
                self.path(
                    &[(x - 6. * v, y + 2. * v), (x + 6. * v, y + 2. * v)],
                    v,
                    white,
                );
                self.path(&[(x, y - 3. * v), (x, y + 7. * v)], v, white);
            }
            "jpg" | "png" => {
                self.circle(x - 3. * v, y - 2. * v, 1.9 * v, white);
                self.poly(
                    &[
                        (x - 7. * v, y + 7. * v),
                        (x + 1. * v, y - 1. * v),
                        (x + 7. * v, y + 7. * v),
                    ],
                    white,
                );
            }
            "zip" => {
                for i in 0..5 {
                    self.fill(
                        r(
                            x - 3. * v + 3. * v * (i % 2) as f32,
                            y - 12. * v + i as f32 * 3. * v,
                            3. * v,
                            3. * v,
                        ),
                        0,
                        white,
                    );
                }
                self.edge(r(x - 2. * v, y + 4. * v, 4. * v, 4. * v), 1, white);
            }
            _ => {
                for i in 0..3 {
                    self.fill(
                        r(
                            x - 5.4 * v,
                            y - 3. * v + i as f32 * 4.5 * v,
                            if i == 2 { 7. * v } else { 11. * v },
                            1.7 * v,
                        ),
                        1,
                        white,
                    );
                }
            }
        }
    }
    fn art(&self, x: f32, y: f32, s: f32, sync: bool) {
        let tone = |l, b| c(if self.dark { b } else { l });
        let local = |i: f32, j: f32| (x + i * s, y + j * s);
        let t = |i: f32, j: f32, w: f32, h: f32| r(x + i * s, y + j * s, w * s, h * s);
        let orbit = tone(0xb3cefb, 0x436897);
        self.circle(x + 5. * s, y, 70. * s, tone(0xdceaff, 0x273e60));
        for i in 0..52 {
            let a = i as f32 * 0.122;
            let px = a.cos() * 128.;
            let py = a.sin() * 36. - px * 0.23;
            self.circle(x + px * s, y + py * s, 1.25 * s, orbit);
        }
        for (i, j, z) in [
            (-111., -37., 6.),
            (113., 14., 7.),
            (-81., 47., 4.),
            (74., -56., 4.),
        ] {
            let points = [
                (i - z, j),
                (i - z * 0.25, j - z * 0.25),
                (i, j - z),
                (i + z * 0.25, j - z * 0.25),
                (i + z, j),
                (i + z * 0.25, j + z * 0.25),
                (i, j + z),
                (i - z * 0.25, j + z * 0.25),
            ];
            self.p.add(Shape::convex_polygon(
                points
                    .iter()
                    .map(|(a, b)| pt(x + a * s, y + b * s))
                    .collect(),
                tone(0x74a8f7, 0x6796e4),
                Stroke::NONE,
            ));
        }
        if !sync {
            self.fill(t(-82., -40., 125., 82.), 8, tone(0x2f569f, 0x719ae0));
            self.fill(t(-76., -34., 113., 69.), 5, tone(0xf9fcff, 0xd8e8ff));
            self.fill(t(-70., -28., 101., 57.), 3, c(0xbbd6ff));
            self.fill(t(-98., 40., 155., 9.), 5, tone(0x6087c0, 0x89ade7));
            self.fill(t(-35., 40., 32., 4.), 2, tone(0xb2cff6, 0xc1daff));
            self.cloud(x + 54. * s, y - 17. * s, 111. * s, tone(0x8fb8f2, 0x486ca9));
            self.cloud(x + 54. * s, y - 22. * s, 111. * s, tone(0xfefeff, 0xe0efff));
            self.icon(
                IconKind::Sync,
                x + 55. * s,
                y - 23. * s,
                35. * s,
                c(0x1561c6),
            );
            self.fill(t(-56., -13., 27., 16.), 3, c(0x3473d2));
            self.fill(t(-56., -7., 54., 31.), 4, c(0x3473d2));
            self.fill(t(-56., -2., 54., 26.), 3, c(0x528ff5));
            self.fill(t(-50., 5., 16., 2.), 1, c(0xd9eaff));
            self.circle(x + 46. * s, y + 33. * s, 19. * s, self.hero);
            self.circle(x + 46. * s, y + 33. * s, 16. * s, c(0x12835e));
            self.icon(
                IconKind::Check,
                x + 46. * s,
                y + 33. * s,
                22. * s,
                Color32::WHITE,
            );
            return;
        }
        self.cloud(x + 40. * s, y - 16. * s, 110. * s, tone(0xb2cdf8, 0x496a9a));
        self.cloud(x + 40. * s, y - 21. * s, 110. * s, tone(0xffffff, 0xb7d2ff));
        self.fill(t(-77., -23., 48., 44.), 8, c(0x255ed0));
        self.fill(t(-77., -12., 115., 59.), 8, c(0x255ed0));
        self.fill(t(-57., -47., 69., 81.), 6, tone(0xaecbff, 0x93b8f5));
        self.fill(t(-50., -40., 72., 82.), 6, c(0xf9fbff));
        for (j, w) in [(-30., 27.), (-21., 50.), (-13., 41.)] {
            self.fill(
                t(-40., j, w, 3.4),
                2,
                if j < -25. { c(0x497de4) } else { c(0xbcd2fb) },
            );
        }
        self.fill(t(-77., -5., 116., 53.), 9, c(0x649eff));
        self.fill(t(-77., -1., 116., 51.), 9, c(0x387cea));
        self.fill(t(-65., 10., 30., 3.), 2, c(0x9dc6ff));
        let (mx, my) = local(41., 28.);
        self.circle(mx, my, 27. * s, self.hero);
        self.circle(
            mx,
            my,
            23. * s,
            if sync { c(0x1261dc) } else { c(0x16875b) },
        );
        self.icon(
            if sync {
                IconKind::Sync
            } else {
                IconKind::Check
            },
            mx,
            my,
            31. * s,
            Color32::WHITE,
        );
    }
}
