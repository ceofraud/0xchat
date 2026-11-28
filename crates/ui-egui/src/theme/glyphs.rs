//! Painted icons: every glyph the nav shells, rail tiles and status chips
//! draw is a few painter strokes rather than a font character or an image
//! asset, so there is nothing to fail to load and no glyph-coverage risk.

use super::*;

/// Icons for the classic sidebar's pinned footer rows (Networks, Transfers,
/// XDCC Browser, Menu), the rows of every shell's hamburger menu (Identity,
/// Networks, Settings) and Studio's toolbar buttons — see
/// [`sidebar_row_icon`]/[`popup_menu_row`]. Distinct from [`RailGlyph`]:
/// the rail folds Identity/Networks/Settings into its hamburger menu
/// instead of giving each its own tile; `Transfers`/`Xdcc`/`Menu` reuse the
/// rail's own painted shapes so the nav shells agree on what each
/// destination looks like.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FooterGlyph {
    Identity,
    Networks,
    Transfers,
    Xdcc,
    Settings,
    /// Three stacked bars: the hamburger that opens the app menu.
    Menu,
}

pub(super) fn paint_footer_glyph(
    painter: &egui::Painter,
    glyph: FooterGlyph,
    rect: egui::Rect,
    fg: egui::Color32,
) {
    match glyph {
        FooterGlyph::Identity => paint_identity_glyph(painter, rect, fg),
        FooterGlyph::Networks => paint_networks_glyph(painter, rect, fg),
        FooterGlyph::Transfers => paint_download_glyph(painter, rect, fg),
        FooterGlyph::Xdcc => paint_xdcc_glyph(painter, rect, fg),
        FooterGlyph::Settings => paint_settings_glyph(painter, rect, fg),
        FooterGlyph::Menu => paint_menu_glyph(painter, rect, fg),
    }
}

/// Paint `glyph` so its visible strokes span `extent` points around
/// `center`. The row painters size a glyph by its padded [`glyph_box`]
/// cell; inline callers such as Studio's toolbar buttons size it against
/// their text instead.
pub fn paint_glyph_centered(
    painter: &egui::Painter,
    glyph: FooterGlyph,
    center: egui::Pos2,
    extent: f32,
    fg: egui::Color32,
) {
    let cell = extent / GLYPH_FILL;
    paint_footer_glyph(
        painter,
        glyph,
        egui::Rect::from_center_size(center, egui::vec2(cell, cell)),
        fg,
    );
}

/// What a rail tile draws inside its rounded square. Every variant is
/// *painted*, never a font glyph or an image asset — no asset to fail to
/// load and no glyph-coverage risk, the same reasoning as
/// [`dot`]/[`arrow`] (the bundled fonts don't reliably cover "≡"/"⤓"
/// either).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RailGlyph<'a> {
    /// One uppercase initial — an identity tile (a network).
    /// See `nav::modern::initials`'s doc comment for why this is always exactly
    /// one character.
    Initials(&'a str),
    /// A plug meeting a socket: "add a network/connection" — the rail's "+"
    /// tile. A literal "+" character read as a generic "add" button rather
    /// than what it actually does (open the Networks dialog to connect
    /// somewhere new), so this is a connection symbol instead, same painted
    /// style as every other rail glyph.
    AddServer,
    /// Three stacked bars: the hamburger tile, which opens the app menu.
    Menu,
    /// An arrow landing on a tray: Transfers.
    Download,
    /// A magnifier over a stack of offers: the XDCC Browser.
    Xdcc,
}

/// How much of its cell a painted glyph fills; see [`glyph_box`].
const GLYPH_FILL: f32 = 0.44;

/// The square a rail tile's painted glyph lives in: centered, and small
/// enough that a corner badge never crowds it.
fn glyph_box(rect: egui::Rect) -> egui::Rect {
    egui::Rect::from_center_size(
        rect.center(),
        egui::vec2(rect.width() * GLYPH_FILL, rect.height() * GLYPH_FILL),
    )
}

/// Two stacked server rack units, each with a status LED — "connect to a
/// new network", for the rail's "+" tile.
pub(super) fn paint_add_server_glyph(painter: &egui::Painter, rect: egui::Rect, fg: egui::Color32) {
    let g = glyph_box(rect);
    let stroke = egui::Stroke::new(1.4_f32, fg);
    let bar_h = g.height() * 0.34;
    let bar = egui::Rect::from_min_size(g.left_top(), egui::vec2(g.width(), bar_h));
    let gap = g.height() - bar_h * 2.0;
    let led_r = bar_h * 0.14;
    for bar in [bar, bar.translate(egui::vec2(0.0, bar_h + gap))] {
        painter.rect_stroke(
            bar,
            egui::CornerRadius::from(bar_h * 0.2),
            stroke,
            egui::StrokeKind::Inside,
        );
        let led = egui::pos2(bar.left() + bar.height() * 0.5, bar.center().y);
        painter.circle_filled(led, led_r, fg);
    }
}

/// Three stacked bars — the universal "this opens a menu" mark, for the
/// hamburger in every nav shell (it opens a menu rather than switching to
/// a view, so a monogram there read as just another network tile).
pub(super) fn paint_menu_glyph(painter: &egui::Painter, rect: egui::Rect, fg: egui::Color32) {
    let g = glyph_box(rect);
    let stroke = egui::Stroke::new(2.0_f32, fg);
    for t in [0.0_f32, 0.5, 1.0] {
        let y = g.top() + g.height() * t;
        painter.line_segment([egui::pos2(g.left(), y), egui::pos2(g.right(), y)], stroke);
    }
}

/// An arrow landing in a tray: Transfers.
pub(super) fn paint_download_glyph(painter: &egui::Painter, rect: egui::Rect, fg: egui::Color32) {
    let g = glyph_box(rect);
    let stroke = egui::Stroke::new(2.0_f32, fg);
    let cx = g.center().x;
    let tip_y = g.top() + g.height() * 0.62;
    painter.line_segment(
        [egui::pos2(cx, g.top()), egui::pos2(cx, tip_y - 1.0)],
        stroke,
    );
    let head = g.width() * 0.22;
    painter.add(egui::Shape::convex_polygon(
        vec![
            egui::pos2(cx - head, tip_y - head),
            egui::pos2(cx + head, tip_y - head),
            egui::pos2(cx, tip_y + head * 0.6),
        ],
        fg,
        egui::Stroke::NONE,
    ));
    // The tray: a shallow open-topped box under the arrow.
    let lip = g.bottom() - g.height() * 0.22;
    painter.line_segment(
        [egui::pos2(g.left(), lip), egui::pos2(g.left(), g.bottom())],
        stroke,
    );
    painter.line_segment(
        [
            egui::pos2(g.right(), lip),
            egui::pos2(g.right(), g.bottom()),
        ],
        stroke,
    );
    painter.line_segment(
        [
            egui::pos2(g.left(), g.bottom()),
            egui::pos2(g.right(), g.bottom()),
        ],
        stroke,
    );
}

/// A magnifier over a short list — searching a list of offers, which is
/// what the XDCC Browser is. Deliberately unlike [`paint_download_glyph`]:
/// the two tiles sit next to each other on the rail.
pub(super) fn paint_xdcc_glyph(painter: &egui::Painter, rect: egui::Rect, fg: egui::Color32) {
    let g = glyph_box(rect);
    let stroke = egui::Stroke::new(1.6_f32, fg);
    // Two full-width rows plus a short one, leaving the bottom-right
    // corner clear for the magnifier.
    for (t, w) in [(0.0_f32, 1.0_f32), (0.3, 1.0), (0.6, 0.45)] {
        let y = g.top() + g.height() * t;
        painter.line_segment(
            [
                egui::pos2(g.left(), y),
                egui::pos2(g.left() + g.width() * w, y),
            ],
            stroke,
        );
    }
    let r = g.width() * 0.26;
    let c = egui::pos2(g.right() - r * 0.8, g.bottom() - r * 0.8);
    painter.circle_stroke(c, r, stroke);
    let d = r * std::f32::consts::FRAC_1_SQRT_2;
    painter.line_segment(
        [
            egui::pos2(c.x + d, c.y + d),
            egui::pos2(c.x + d + r * 0.7, c.y + d + r * 0.7),
        ],
        stroke,
    );
}

/// A head-and-shoulders silhouette — Identity.
fn paint_identity_glyph(painter: &egui::Painter, rect: egui::Rect, fg: egui::Color32) {
    let g = glyph_box(rect);
    let head_r = g.width() * 0.24;
    let head_c = egui::pos2(g.center().x, g.top() + head_r);
    painter.circle_filled(head_c, head_r, fg);
    let top_y = head_c.y + head_r * 1.35;
    let half_w = g.width() * 0.32;
    painter.add(egui::Shape::convex_polygon(
        vec![
            egui::pos2(g.center().x - half_w, g.bottom()),
            egui::pos2(g.center().x + half_w, g.bottom()),
            egui::pos2(g.center().x + half_w * 0.55, top_y),
            egui::pos2(g.center().x - half_w * 0.55, top_y),
        ],
        fg,
        egui::Stroke::NONE,
    ));
}

/// Three connected nodes — Networks.
fn paint_networks_glyph(painter: &egui::Painter, rect: egui::Rect, fg: egui::Color32) {
    let g = glyph_box(rect);
    let r = g.width() * 0.14;
    let top = egui::pos2(g.center().x, g.top() + r);
    let bl = egui::pos2(g.left() + r, g.bottom() - r);
    let br = egui::pos2(g.right() - r, g.bottom() - r);
    let stroke = egui::Stroke::new(1.4_f32, fg);
    painter.line_segment([top, bl], stroke);
    painter.line_segment([top, br], stroke);
    painter.line_segment([bl, br], stroke);
    for p in [top, bl, br] {
        painter.circle_filled(p, r, fg);
    }
}

/// A ring with radial teeth — Settings.
fn paint_settings_glyph(painter: &egui::Painter, rect: egui::Rect, fg: egui::Color32) {
    let g = glyph_box(rect);
    let c = g.center();
    let r_outer = g.width() * 0.5;
    let r_inner = r_outer * 0.6;
    let stroke = egui::Stroke::new(1.4_f32, fg);
    painter.circle_stroke(c, r_inner, stroke);
    const TEETH: usize = 8;
    for i in 0..TEETH {
        let a = i as f32 / TEETH as f32 * std::f32::consts::TAU;
        let (sin, cos) = a.sin_cos();
        let p1 = egui::pos2(c.x + cos * r_inner, c.y + sin * r_inner);
        let p2 = egui::pos2(c.x + cos * r_outer, c.y + sin * r_outer);
        painter.line_segment([p1, p2], stroke);
    }
}

/// A dot with concentric broadcast arcs above it — Quick Connect's signal
/// mark (a bolt reads as "fast", not "connect").
pub fn paint_signal_glyph(painter: &egui::Painter, rect: egui::Rect, fg: egui::Color32) {
    let pad = rect.width() * 0.16;
    let origin = egui::pos2(rect.center().x, rect.bottom() - pad);
    let max_r = rect.height() * 0.5 - pad * 0.3;
    let dot_r = rect.width() * 0.07;
    painter.circle_filled(origin, dot_r, fg);
    let stroke = egui::Stroke::new(1.6_f32, fg);
    const SPAN: f32 = std::f32::consts::FRAC_PI_4;
    const SEGMENTS: usize = 10;
    for frac in [0.42_f32, 0.7, 1.0] {
        let r = max_r * frac;
        let start = -std::f32::consts::FRAC_PI_2 - SPAN;
        let end = -std::f32::consts::FRAC_PI_2 + SPAN;
        let pts: Vec<egui::Pos2> = (0..=SEGMENTS)
            .map(|s| {
                let t = start + (end - start) * (s as f32 / SEGMENTS as f32);
                egui::pos2(origin.x + r * t.cos(), origin.y + r * t.sin())
            })
            .collect();
        painter.add(egui::Shape::line(pts, stroke));
    }
}

/// Three list rows with a "+" in the corner — "fill the server list", for
/// the Networks dialog's XDCC presets button.
pub fn paint_list_add_glyph(painter: &egui::Painter, rect: egui::Rect, fg: egui::Color32) {
    let g = glyph_box(rect);
    let stroke = egui::Stroke::new(1.5_f32, fg);
    // full rows, then a short one leaving the bottom-right for the "+"
    for (t, w) in [(0.0_f32, 1.0_f32), (0.35, 1.0), (0.7, 0.4)] {
        let y = g.top() + g.height() * t;
        painter.line_segment(
            [
                egui::pos2(g.left(), y),
                egui::pos2(g.left() + g.width() * w, y),
            ],
            stroke,
        );
    }
    let arm = g.width() * 0.22;
    let c = egui::pos2(g.right() - arm, g.bottom() - arm);
    painter.line_segment(
        [egui::pos2(c.x - arm, c.y), egui::pos2(c.x + arm, c.y)],
        stroke,
    );
    painter.line_segment(
        [egui::pos2(c.x, c.y - arm), egui::pos2(c.x, c.y + arm)],
        stroke,
    );
}

/// The mark inside a status pill or a ghost close button. Painted rather
/// than drawn from a font glyph, for the same reason as [`dot`]/[`arrow`]:
/// the bundled fonts don't reliably cover "✓"/"✕".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatusGlyph {
    /// A checkmark — a transfer that landed.
    Check,
    /// An X — a transfer that failed, and a row's own remove button.
    Cross,
}

/// Paint a [`StatusGlyph`] centered in `rect`, stroked proportionally to
/// its size so the same call works for a 13px pill icon and a larger one.
pub fn paint_status_glyph(
    painter: &egui::Painter,
    glyph: StatusGlyph,
    rect: egui::Rect,
    color: egui::Color32,
) {
    // check carries a heavier weight; a cross at that weight reads as a blot at 13px
    let weight = match glyph {
        StatusGlyph::Check => 0.15,
        StatusGlyph::Cross => 0.115,
    };
    let stroke = egui::Stroke::new((rect.width() * weight).max(1.2), color);
    let r = rect.shrink(rect.width() * 0.2);
    match glyph {
        StatusGlyph::Check => painter.add(egui::Shape::line(
            vec![
                egui::pos2(r.left(), r.center().y),
                egui::pos2(r.left() + r.width() * 0.36, r.bottom()),
                egui::pos2(r.right(), r.top()),
            ],
            stroke,
        )),
        StatusGlyph::Cross => painter.add(egui::Shape::Vec(vec![
            egui::Shape::line_segment([r.left_top(), r.right_bottom()], stroke),
            egui::Shape::line_segment([r.right_top(), r.left_bottom()], stroke),
        ])),
    };
}
