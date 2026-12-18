use egui::{Color32, CornerRadius, Painter, Pos2, Rect, Stroke, StrokeKind, Ui, Vec2};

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
}

/// Paints a crisp `HiDPI` vector icon inside `ui`.
pub(crate) fn paint_icon(ui: &mut Ui, kind: IconKind, size: f32, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), egui::Sense::hover());
    paint_at(ui.painter(), kind, rect, color);
}

pub(crate) fn paint_at(painter: &Painter, kind: IconKind, rect: Rect, color: Color32) {
    let size = rect.width();
    let stroke = Stroke::new((size / 12.0).max(1.4), color);
    let center = rect.center();
    let radius = size * 0.36;

    match kind {
        IconKind::BrandMark => paint_brand_mark(painter, rect, center, radius, size, color),
        IconKind::Overview => paint_overview_grid(painter, center, size, stroke),
        IconKind::MyFiles => paint_folder(painter, center, size, stroke),
        IconKind::Shared => paint_shared(painter, center, radius, stroke),
        IconKind::Recents => paint_clock(painter, center, radius, stroke),
        IconKind::Starred => paint_star(painter, center, radius, stroke),
        IconKind::Trash => paint_trash(painter, center, radius, stroke),
        IconKind::Transfers => paint_transfers(painter, center, radius, stroke),
        IconKind::Sync => paint_sync(painter, center, radius, stroke),
        IconKind::Accounts => paint_accounts(painter, center, radius, stroke),
        IconKind::Settings => paint_settings(painter, center, radius, stroke),
    }
}

fn paint_brand_mark(
    painter: &Painter,
    rect: Rect,
    center: Pos2,
    radius: f32,
    size: f32,
    color: Color32,
) {
    let offset = size * 0.16;
    painter.circle_filled(center - Vec2::new(0.0, offset * 0.36), size * 0.35, color);
    for side in [-1.0, 1.0] {
        painter.circle_filled(
            center + Vec2::new(side * size * 0.24, size * 0.10),
            size * 0.25,
            color,
        );
    }
    painter.rect_filled(
        Rect::from_center_size(
            rect.center() + Vec2::new(0.0, size * 0.20),
            Vec2::new(size * 0.48, size * 0.30),
        ),
        0,
        color,
    );
    let inner = Stroke::new((size / 10.0).max(1.8), Color32::WHITE);
    let left_pt = Pos2::new(center.x - radius * 0.65, center.y + radius * 0.05);
    let mid_pt = Pos2::new(center.x - radius * 0.1, center.y + radius * 0.55);
    let right_pt = Pos2::new(center.x + radius * 0.72, center.y - radius * 0.45);
    painter.line_segment([left_pt, mid_pt], inner);
    painter.line_segment([mid_pt, right_pt], inner);
}

fn paint_overview_grid(painter: &Painter, center: Pos2, size: f32, stroke: Stroke) {
    let gap = size * 0.09;
    let cell = (size * 0.64 - gap) * 0.5;
    let origin = Pos2::new(center.x - cell - gap * 0.5, center.y - cell - gap * 0.5);
    for dx in [0.0, cell + gap] {
        for dy in [0.0, cell + gap] {
            let cell_rect =
                Rect::from_min_size(Pos2::new(origin.x + dx, origin.y + dy), Vec2::splat(cell));
            painter.rect_stroke(cell_rect, CornerRadius::same(2), stroke, StrokeKind::Inside);
        }
    }
}

fn paint_folder(painter: &Painter, center: Pos2, size: f32, stroke: Stroke) {
    let body = Rect::from_center_size(
        Pos2::new(center.x, center.y + size * 0.06),
        Vec2::new(size * 0.72, size * 0.50),
    );
    painter.rect_stroke(body, CornerRadius::same(2), stroke, StrokeKind::Inside);
    painter.line_segment(
        [
            Pos2::new(body.left() + 1.0, body.top()),
            Pos2::new(body.left() + size * 0.28, body.top() - size * 0.12),
        ],
        stroke,
    );
}

fn paint_shared(painter: &Painter, center: Pos2, radius: f32, stroke: Stroke) {
    painter.circle_stroke(
        Pos2::new(center.x - radius * 0.45, center.y - radius * 0.25),
        radius * 0.35,
        stroke,
    );
    painter.circle_stroke(
        Pos2::new(center.x + radius * 0.50, center.y - radius * 0.15),
        radius * 0.28,
        stroke,
    );
    painter.line_segment(
        [
            Pos2::new(center.x - radius * 0.95, center.y + radius * 0.65),
            Pos2::new(center.x + radius * 0.10, center.y + radius * 0.65),
        ],
        stroke,
    );
    painter.line_segment(
        [
            Pos2::new(center.x + radius * 0.20, center.y + radius * 0.65),
            Pos2::new(center.x + radius * 0.95, center.y + radius * 0.65),
        ],
        stroke,
    );
}

fn paint_clock(painter: &Painter, center: Pos2, radius: f32, stroke: Stroke) {
    painter.circle_stroke(center, radius, stroke);
    painter.line_segment(
        [center, Pos2::new(center.x, center.y - radius * 0.55)],
        stroke,
    );
    painter.line_segment(
        [
            center,
            Pos2::new(center.x + radius * 0.45, center.y + radius * 0.15),
        ],
        stroke,
    );
}

fn paint_star(painter: &Painter, center: Pos2, radius: f32, stroke: Stroke) {
    let mut pts = Vec::with_capacity(10);
    for idx in 0..10 {
        let angle = -std::f32::consts::FRAC_PI_2 + (idx as f32) * std::f32::consts::PI / 5.0;
        let step_radius = if idx % 2 == 0 { radius } else { radius * 0.46 };
        pts.push(Pos2::new(
            center.x + step_radius * angle.cos(),
            center.y + step_radius * angle.sin(),
        ));
    }
    painter.add(egui::Shape::closed_line(pts, stroke));
}

fn paint_trash(painter: &Painter, center: Pos2, radius: f32, stroke: Stroke) {
    painter.line_segment(
        [
            Pos2::new(center.x - radius, center.y - radius * 0.55),
            Pos2::new(center.x + radius, center.y - radius * 0.55),
        ],
        stroke,
    );
    let bin = Rect::from_min_max(
        Pos2::new(center.x - radius * 0.72, center.y - radius * 0.50),
        Pos2::new(center.x + radius * 0.72, center.y + radius * 0.85),
    );
    painter.rect_stroke(bin, CornerRadius::same(2), stroke, StrokeKind::Inside);
}

fn paint_transfers(painter: &Painter, center: Pos2, radius: f32, stroke: Stroke) {
    painter.line_segment(
        [
            Pos2::new(center.x, center.y - radius * 0.9),
            Pos2::new(center.x, center.y + radius * 0.4),
        ],
        stroke,
    );
    painter.line_segment(
        [
            Pos2::new(center.x - radius * 0.5, center.y - radius * 0.05),
            Pos2::new(center.x, center.y + radius * 0.45),
        ],
        stroke,
    );
    painter.line_segment(
        [
            Pos2::new(center.x + radius * 0.5, center.y - radius * 0.05),
            Pos2::new(center.x, center.y + radius * 0.45),
        ],
        stroke,
    );
    painter.line_segment(
        [
            Pos2::new(center.x - radius * 0.85, center.y + radius * 0.85),
            Pos2::new(center.x + radius * 0.85, center.y + radius * 0.85),
        ],
        stroke,
    );
}

fn paint_sync(painter: &Painter, center: Pos2, radius: f32, stroke: Stroke) {
    painter.circle_stroke(center, radius * 0.78, stroke);
    painter.line_segment(
        [
            Pos2::new(center.x - radius * 0.35, center.y - radius * 0.15),
            Pos2::new(center.x + radius * 0.35, center.y - radius * 0.15),
        ],
        stroke,
    );
    painter.line_segment(
        [
            Pos2::new(center.x - radius * 0.35, center.y + radius * 0.25),
            Pos2::new(center.x + radius * 0.35, center.y + radius * 0.25),
        ],
        stroke,
    );
}

fn paint_accounts(painter: &Painter, center: Pos2, radius: f32, stroke: Stroke) {
    painter.circle_stroke(
        Pos2::new(center.x, center.y - radius * 0.35),
        radius * 0.40,
        stroke,
    );
    let shoulders = Rect::from_min_max(
        Pos2::new(center.x - radius * 0.80, center.y + radius * 0.25),
        Pos2::new(center.x + radius * 0.80, center.y + radius * 0.88),
    );
    painter.rect_stroke(shoulders, CornerRadius::same(4), stroke, StrokeKind::Inside);
}

fn paint_settings(painter: &Painter, center: Pos2, radius: f32, stroke: Stroke) {
    painter.circle_stroke(center, radius * 0.45, stroke);
    for idx in 0..6 {
        let angle = (idx as f32) * std::f32::consts::FRAC_PI_3;
        painter.line_segment(
            [
                Pos2::new(
                    center.x + radius * 0.65 * angle.cos(),
                    center.y + radius * 0.65 * angle.sin(),
                ),
                Pos2::new(
                    center.x + radius * angle.cos(),
                    center.y + radius * angle.sin(),
                ),
            ],
            stroke,
        );
    }
}

/// File silhouettes share shape and type colors between activity, grid and list.
pub(crate) fn document(p: &Painter, rect: Rect, name: &str) {
    let extension = name
        .rsplit('.')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    let color = match extension.as_str() {
        "pdf" | "odp" | "ppt" | "pptx" => Color32::from_rgb(222, 77, 65),
        "xls" | "xlsx" | "ods" | "csv" => Color32::from_rgb(28, 152, 100),
        "zip" | "gz" | "tar" | "7z" => Color32::from_rgb(195, 127, 28),
        "png" | "svg" | "jpg" | "jpeg" | "mp4" | "webp" => Color32::from_rgb(146, 101, 219),
        _ => Color32::from_rgb(61, 122, 230),
    };
    let k = rect.width() / 24.0;
    let at = |x, y| rect.min + Vec2::new(x, y) * k;
    p.add(egui::Shape::convex_polygon(
        vec![
            at(4., 2.),
            at(14., 2.),
            at(20., 8.),
            at(20., 22.),
            at(4., 22.),
        ],
        color,
        Stroke::NONE,
    ));
    p.add(egui::Shape::convex_polygon(
        vec![at(14., 2.), at(14., 8.), at(20., 8.)],
        Color32::from_white_alpha(140),
        Stroke::NONE,
    ));
    for (y, x) in [(12., 17.), (15., 15.), (18., 13.)] {
        p.line_segment([at(7., y), at(x, y)], Stroke::new(k * 1.35, Color32::WHITE));
    }
}
