//! Reusable components built on the theme's palette and rounding: section
//! frames, nav rows, rail tiles, chips, pills and buttons. Screens call
//! these instead of re-deriving colors and spacing at each call site.

use super::glyphs::*;
use super::*;

/// A small muted caption used to divide a section (e.g. "Basic info" /
/// "Identity" inside the server editor). Takes `pal` rather than re-deriving
/// it via [`pal`] internally — every other per-row primitive
/// (`sidebar_row`/`rail_tile`/`primary_button`) already does, and this one
/// runs per visible row in some callers (a grouped transcript's day
/// dividers), where re-deriving costs two `Context`-locked data lookups
/// each time.
pub fn caption(ui: &mut egui::Ui, pal: Palette, text: &str) {
    ui.label(egui::RichText::new(text).small().color(pal.text_muted));
}

/// A 1px divider spanning the available width, with no vertical padding —
/// unlike `ui.separator()`, which reserves a full item-spacing gap above and
/// below itself. Takes `pal` for the same reason [`caption`] does.
pub fn hairline(ui: &mut egui::Ui, pal: Palette) {
    let rect = ui.available_rect_before_wrap();
    ui.painter().hline(
        rect.x_range(),
        rect.top(),
        egui::Stroke::new(1.0f32, pal.border),
    );
    ui.add_space(1.0);
}

/// Horizontal inner margin of [`header_box`] — exposed so a footer meant to
/// line up underneath one (e.g. the Transfers view's button row) can derive
/// its own horizontal margin from this instead of a second, independently
/// hardcoded `10.0` that could silently drift from it.
pub const HEADER_MARGIN_X: i8 = 10;

/// The one boxed surface in the chat view: a rounded, hairline-outlined
/// header strip above a transcript or nick list.
pub fn header_box(ui: &egui::Ui) -> egui::Frame {
    egui::Frame::new()
        .fill(ui.visuals().faint_bg_color)
        .stroke(ui.visuals().widgets.noninteractive.bg_stroke)
        .corner_radius(radius())
        .inner_margin(egui::Margin::symmetric(HEADER_MARGIN_X, 6))
}

/// A rounded, hairline-outlined section container for modal/full-page
/// content — the flat-surface twin of [`header_box`]: same radius and
/// hairline stroke, no fill, roomier padding for a form rather than a
/// one-line header strip. Used to frame each view of the Networks and
/// Identity dialogs.
pub fn card(ui: &egui::Ui) -> egui::Frame {
    egui::Frame::new()
        .stroke(ui.visuals().widgets.noninteractive.bg_stroke)
        .corner_radius(radius())
        .inner_margin(egui::Margin::same(12))
}

/// [`card`], already shown with `set_min_width(available_width())` applied
/// first — every dialogs.rs form frame did this by hand (`Frame` sizes
/// itself to its content by default, same as [`header_box`]'s callers), and
/// none of them needed to customize the frame itself first. A caller that
/// does (a popup tinting it with `.fill(pal.raised)`, as the command
/// palette and the Window/Connection menus do) still goes through
/// [`card`] directly.
pub fn card_filling_width<R>(ui: &mut egui::Ui, content: impl FnOnce(&mut egui::Ui) -> R) -> R {
    card(ui)
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            content(ui)
        })
        .inner
}

/// A small filled circle (connection status, unread markers, …), painted
/// directly rather than drawn from a font glyph — the bundled fonts don't
/// reliably cover "●", so this stays legible regardless of font fallback.
/// Call inline alongside labels, e.g. `theme::dot(ui, color); ui.label(...)`.
pub fn dot(ui: &mut egui::Ui, color: egui::Color32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
    ui.painter().circle_filled(rect.center(), 3.0, color);
}

/// One sidebar navigation row: full-width, flat, square. `depth` indents a
/// channel/DM under its network. The active row gets a neutral fill plus a
/// 2px accent bar down its left edge — the accent is a marker, never a wash.
/// `lead` paints a status dot before the label when given. `badge` is either
/// a small activity dot or a right-aligned numeric count.
/// Returns the `Response` so callers can attach `.context_menu(..)` and
/// check `.clicked()`/`.middle_clicked()`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SidebarBadge {
    None,
    Count(usize),
    Dot(egui::Color32),
    /// "There is unread activity here", with no count attached — for a
    /// caller that only ever renders presence/absence, never the number
    /// (`rail_tile`'s badge already collapsed any `Count(n > 0)` it was
    /// given down to a plain dot, discarding `n`; a rail tile constructing
    /// this instead of `Count` can stop at the first hit instead of
    /// summing every channel/DM's exact unread count just to throw the
    /// total away). `sidebar_row`'s list rows keep using `Count` — they
    /// print the real number.
    Any,
}

impl SidebarBadge {
    fn visible(self) -> bool {
        !matches!(self, Self::None | Self::Count(0))
    }
}

pub fn sidebar_row(
    ui: &mut egui::Ui,
    pal: Palette,
    depth: u8,
    lead: Option<egui::Color32>,
    label: &str,
    badge: SidebarBadge,
    active: bool,
) -> egui::Response {
    sidebar_row_impl(ui, pal, depth, lead, None, label, badge, active)
}

/// Like [`sidebar_row`], but with a small painted [`FooterGlyph`] before the
/// label. Always unindented with no `lead` dot — the only rows that want an
/// icon (the classic sidebar's pinned footer) are also the only rows that
/// never have either.
pub fn sidebar_row_icon(
    ui: &mut egui::Ui,
    pal: Palette,
    icon: FooterGlyph,
    label: &str,
    badge: SidebarBadge,
    active: bool,
) -> egui::Response {
    sidebar_row_impl(ui, pal, 0, None, Some(icon), label, badge, active)
}

#[allow(clippy::too_many_arguments)] // one argument per independent axis of a nav row
fn sidebar_row_impl(
    ui: &mut egui::Ui,
    pal: Palette,
    depth: u8,
    lead: Option<egui::Color32>,
    icon: Option<FooterGlyph>,
    label: &str,
    badge: SidebarBadge,
    active: bool,
) -> egui::Response {
    let (rect, resp) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 20.0), egui::Sense::click());
    // Clips the label to the row instead of letting a long name bleed into
    // whatever comes after it.
    let p = ui.painter_at(rect);
    if active {
        p.rect_filled(rect, 0.0, pal.sel);
        p.rect_filled(
            egui::Rect::from_min_size(rect.left_top(), egui::vec2(2.0, rect.height())),
            0.0,
            pal.accent,
        );
    } else if resp.hovered() {
        p.rect_filled(rect, 0.0, pal.raised);
    }
    let mut x = rect.left() + 8.0 + 10.0 * depth as f32;
    if let Some(c) = lead {
        p.circle_filled(egui::pos2(x + 3.0, rect.center().y), 3.0, c);
        x += 12.0;
    }
    let fg = if active || badge.visible() {
        pal.text
    } else {
        pal.text_muted
    };
    if let Some(glyph) = icon {
        const ICON: f32 = 16.0;
        let icon_rect = egui::Rect::from_min_size(
            egui::pos2(x, rect.center().y - ICON / 2.0),
            egui::vec2(ICON, ICON),
        );
        paint_footer_glyph(&p, glyph, icon_rect, fg);
        x += ICON + 8.0;
    }
    p.text(
        egui::pos2(x, rect.center().y),
        egui::Align2::LEFT_CENTER,
        label,
        egui::TextStyle::Body.resolve(ui.style()),
        fg,
    );
    match badge {
        SidebarBadge::Count(count) if count > 0 => {
            p.text(
                egui::pos2(rect.right() - 8.0, rect.center().y),
                egui::Align2::RIGHT_CENTER,
                count.to_string(),
                egui::TextStyle::Small.resolve(ui.style()),
                pal.text_muted,
            );
        }
        SidebarBadge::Dot(color) => {
            p.circle_filled(egui::pos2(rect.right() - 10.0, rect.center().y), 4.0, color);
        }
        // Not constructed by any `sidebar_row` caller today (only rail
        // tiles use `Any`) — painted as a plain muted dot rather than left
        // silently blank, so a future list-row caller isn't surprised by
        // an invisible badge.
        SidebarBadge::Any => {
            p.circle_filled(
                egui::pos2(rect.right() - 10.0, rect.center().y),
                4.0,
                pal.text_muted,
            );
        }
        SidebarBadge::None | SidebarBadge::Count(_) => {}
    }
    resp
}

/// One tile on the network rail: a painted [`RailGlyph`] on a filled
/// rounded square, with an optional
/// connection-state ring and an optional corner badge (unread count or a
/// mention dot) — the rail's own analog of [`sidebar_row`], square instead
/// of full-width since the rail has no room for a label next to it (the
/// tile's hover tooltip carries the name instead). Returns the `Response`
/// so callers attach `.on_hover_text(..)`/`.context_menu(..)` and check
/// `.clicked()`.
pub fn rail_tile(
    ui: &mut egui::Ui,
    pal: Palette,
    glyph: RailGlyph<'_>,
    tint: egui::Color32,
    ring: Option<egui::Color32>,
    badge: SidebarBadge,
    active: bool,
) -> egui::Response {
    const SIZE: f32 = 40.0;
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(SIZE, SIZE), egui::Sense::click());
    // Wide enough for everything painted outside the tile's own square: the
    // active marker bar in the rail's left gutter (8px out) and the corner
    // badge (a few px past the bottom-right). A tighter clip here is what
    // used to slice the badge in half.
    let painter = ui.painter_at(rect.expand(12.0));
    // The active tile gets a left accent bar in the rail's own gutter,
    // mirroring `sidebar_row`'s "a marker, never a wash" convention exactly
    // — never an accent fill on the tile itself, which is reserved for
    // `primary_button` alone.
    if active {
        painter.rect_filled(
            egui::Rect::from_min_size(
                egui::pos2(rect.left() - 8.0, rect.top()),
                egui::vec2(2.0, rect.height()),
            ),
            0.0,
            pal.accent,
        );
    }
    // The tile keeps its own `tint` in every state — it's the network's
    // identity color, and swapping it for a flat neutral on hover/active
    // (as this used to) meant the one tile you were looking at was the one
    // tile with no color on it. Hover and active read as a lift *of* the
    // tint instead: toward white on a dark theme, toward black on a light
    // one, which is the one rule that shows up on both an arbitrary
    // identity color and the flat `surface` the utility tiles use — mixing
    // toward `pal.raised` would have been invisible on the latter, since
    // that is roughly what they already are.
    let lift = if pal.dark {
        egui::Color32::WHITE
    } else {
        egui::Color32::BLACK
    };
    let bg = if active {
        mix(tint, lift, 0.22)
    } else if resp.hovered() {
        mix(tint, lift, 0.12)
    } else {
        tint
    };
    // Chosen FROM `bg` itself (see `readable_on`'s doc comment) rather than
    // a fixed `pal.text`/`pal.on_accent` — `tint` is an arbitrary per-tile
    // color (a hashed identity color, or a flat neutral for a utility
    // tile), so no single constant can be trusted to contrast with it.
    let fg = readable_on(bg);
    let rounding = egui::CornerRadius::from(SIZE * 0.32);
    painter.rect_filled(rect, rounding, bg);
    // A hairline border so the tile still reads as a distinct shape even
    // when `tint` happens to sit close to the rail's own background.
    painter.rect_stroke(
        rect,
        rounding,
        egui::Stroke::new(1.0_f32, pal.border),
        egui::StrokeKind::Inside,
    );
    match glyph {
        RailGlyph::Initials(initials) => {
            // Already exactly one uppercase character by the time it gets
            // here (see this variant's doc comment) — painted as-is rather
            // than re-collected/re-uppercased into two more `String`s per
            // tile per frame for no behavioral difference. `Painter::text`
            // takes `impl ToString` and does its own single, unavoidable
            // conversion internally.
            if !initials.is_empty() {
                painter.text(
                    rect.center(),
                    egui::Align2::CENTER_CENTER,
                    initials,
                    egui::FontId::proportional(SIZE * 0.55),
                    fg,
                );
            }
        }
        RailGlyph::AddServer => paint_add_server_glyph(&painter, rect, fg),
        RailGlyph::Menu => paint_menu_glyph(&painter, rect, fg),
        RailGlyph::Download => paint_download_glyph(&painter, rect, fg),
        RailGlyph::Xdcc => paint_xdcc_glyph(&painter, rect, fg),
    }
    if let Some(ring_color) = ring {
        painter.rect_stroke(
            rect,
            rounding,
            egui::Stroke::new(2.0_f32, ring_color),
            egui::StrokeKind::Inside,
        );
    }
    // Both badge kinds are the same small corner dot — no count inside.
    // The numeric version needed a bubble wide enough for "9+" at a legible
    // size, which no longer fit the tile's corner without being clipped;
    // the count itself is still spelled out per-conversation in the channel
    // column, so the tile only has to say "there is something here".
    let badge_color = match badge {
        SidebarBadge::Count(count) if count > 0 => Some(pal.danger),
        SidebarBadge::Any => Some(pal.danger),
        SidebarBadge::Dot(color) => Some(color),
        SidebarBadge::None | SidebarBadge::Count(_) => None,
    };
    if let Some(color) = badge_color {
        const BADGE_R: f32 = 5.0;
        let corner = rect.right_bottom() - egui::vec2(BADGE_R * 0.6, BADGE_R * 0.6);
        // A ring in the rail's own backdrop (`panel_fill` is `pal.bg` — see
        // `apply`) separates the dot from the tint underneath it, so it
        // reads as a badge sitting on the tile rather than a smudge in its
        // corner.
        painter.circle_filled(corner, BADGE_R + 1.5, pal.bg);
        painter.circle_filled(corner, BADGE_R, color);
    }
    resp
}

/// One row in a nav shell's hamburger menu popup (Identity/Networks/
/// Settings): a full-width rounded highlight box with a small icon before
/// the label. Distinct from [`sidebar_row_icon`], which paints a flat,
/// square, edge-to-edge row meant to sit flush inside a panel — a popup
/// floats over the canvas instead, so its rows read as discrete buttons.
pub fn popup_menu_row(
    ui: &mut egui::Ui,
    pal: Palette,
    icon: FooterGlyph,
    label: &str,
) -> egui::Response {
    let (rect, resp) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 26.0), egui::Sense::click());
    let p = ui.painter_at(rect);
    if resp.hovered() {
        p.rect_filled(rect, radius(), pal.raised);
    }
    let fg = if resp.hovered() {
        pal.text
    } else {
        pal.text_muted
    };
    const ICON: f32 = 16.0;
    let icon_rect = egui::Rect::from_min_size(
        egui::pos2(rect.left() + 8.0, rect.center().y - ICON / 2.0),
        egui::vec2(ICON, ICON),
    );
    paint_footer_glyph(&p, icon, icon_rect, fg);
    p.text(
        egui::pos2(rect.left() + 8.0 + ICON + 8.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        label,
        egui::TextStyle::Body.resolve(ui.style()),
        fg,
    );
    resp
}

/// A small filled triangle pointing up or down — the direction-arrow analog
/// of [`dot`], painted for the same reason: `↓`/`↑` aren't reliably covered
/// by the bundled fonts.
pub fn arrow(ui: &mut egui::Ui, down: bool, color: egui::Color32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
    let c = rect.center();
    let (top, bottom) = if down {
        (c.y - 3.0, c.y + 3.0)
    } else {
        (c.y + 3.0, c.y - 3.0)
    };
    let points = vec![
        egui::pos2(c.x - 3.5, top),
        egui::pos2(c.x + 3.5, top),
        egui::pos2(c.x, bottom),
    ];
    ui.painter().add(egui::Shape::convex_polygon(
        points,
        color,
        egui::Stroke::NONE,
    ));
}

/// A short colored status word. `color` is mapped through [`for_mode`], so
/// callers can keep passing `theme::WARNING`/`SUCCESS`/`DANGER` (or any
/// other color) as-is. Takes `pal` for the same reason [`caption`] does.
pub fn status_text(ui: &mut egui::Ui, pal: Palette, text: &str, color: egui::Color32) {
    ui.label(
        egui::RichText::new(text)
            .small()
            .color(for_mode(pal.variant, color)),
    );
}

// Status-tinted components: the Transfers view paints every part of a row
// in one color chosen by that transfer's state (accent/success/danger),
// repeated across chips, badges and pills — decided once here rather than
// re-derived at each tabs::transfers call site. Split by layout: helpers
// taking &mut Ui sit in ordinary layouts; helpers taking a Painter+Rect are
// for a hand-laid-out row (sidebar_row_impl-style) that egui's horizontal
// layout can't express.

/// The corner radius of a *pill*: a chip, a status badge, a pill button.
/// Its own value rather than [`radius`] because these shapes are only
/// ~22-26px tall, where the window/button radius reads nearly square.
const PILL_R: u8 = 7;

/// [`PILL_R`] as a [`egui::CornerRadius`], for a caller painting its own pill
/// (a hand-laid-out row's status badge or remove button).
pub fn pill_rounding() -> egui::CornerRadius {
    egui::CornerRadius::same(PILL_R)
}

/// A single-line galley for `text`, elided with "…" at `max_width` rather
/// than wrapped. `Painter::layout` only wraps, so every fixed-width slot in
/// a hand-painted row — a filename, a peer name, an error message — needs
/// this instead. Pass `f32::INFINITY` to measure text that must not be cut.
pub fn elided(
    ui: &egui::Ui,
    text: impl Into<String>,
    font: egui::FontId,
    color: egui::Color32,
    max_width: f32,
) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple_singleline(text.into(), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(max_width.max(0.0));
    ui.fonts_mut(|f| f.layout_job(job))
}

/// A small uppercase group heading with a hairline running from the end of
/// its text to the right edge — what separates the Transfers view's status
/// groups. Uppercased rather than bolded: the proportional UI family is
/// registered with no separate bold face (see [`crate::fonts::install`]),
/// so `RichText::strong` would only change the color.
pub fn section_divider(ui: &mut egui::Ui, pal: Palette, title: &str) {
    let font = egui::TextStyle::Small.resolve(ui.style());
    let galley = elided(
        ui,
        title.to_uppercase(),
        font,
        pal.text_muted,
        f32::INFINITY,
    );
    let size = galley.size();
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), size.y),
        egui::Sense::hover(),
    );
    let p = ui.painter_at(rect);
    let left = rect.left() + 8.0;
    p.galley(
        egui::pos2(left, rect.center().y - size.y / 2.0),
        galley,
        pal.text_muted,
    );
    let line = left + size.x + 8.0;
    if line < rect.right() {
        p.hline(
            line..=rect.right(),
            rect.center().y,
            egui::Stroke::new(1.0f32, pal.border),
        );
    }
}

/// One status summary chip: a small dot in `color`, a label, and a dimmed
/// count, on a [`tint`]ed pill. Senses hover only — it is a readout, not a
/// control, so it gets a hover lift (to signal that a tooltip is attached)
/// but never a click cursor. Returns the `Response` so callers can hang
/// `.on_hover_text(..)` on it.
pub fn status_chip(
    ui: &mut egui::Ui,
    pal: Palette,
    color: egui::Color32,
    label: &str,
    count: usize,
) -> egui::Response {
    const DOT: f32 = 6.0;
    const PAD_X: f32 = 10.0;
    const GAP: f32 = 6.0;
    let font = egui::TextStyle::Small.resolve(ui.style());
    // The count is the same hue as the label, just quieter — the mockup's
    // `opacity:.65` — which a single galley couldn't express.
    let dim = translucent(color, 170);
    let label_g = elided(ui, label, font.clone(), color, f32::INFINITY);
    let count_g = elided(ui, count.to_string(), font, dim, f32::INFINITY);
    let (ls, cs) = (label_g.size(), count_g.size());
    let (rect, resp) = ui.allocate_exact_size(
        egui::vec2(
            PAD_X * 2.0 + DOT + GAP + ls.x + GAP + cs.x,
            ls.y.max(DOT) + 10.0,
        ),
        egui::Sense::hover(),
    );
    let p = ui.painter_at(rect);
    let base = tint(pal, color);
    p.rect_filled(
        rect,
        pill_rounding(),
        if resp.hovered() {
            lift(pal, base, 0.1)
        } else {
            base
        },
    );
    let mut x = rect.left() + PAD_X;
    p.circle_filled(egui::pos2(x + DOT / 2.0, rect.center().y), DOT / 2.0, color);
    x += DOT + GAP;
    p.galley(egui::pos2(x, rect.center().y - ls.y / 2.0), label_g, color);
    x += ls.x + GAP;
    p.galley(egui::pos2(x, rect.center().y - cs.y / 2.0), count_g, dim);
    resp
}

/// A rounded pill button. `accent` colors the label and, through [`tint`],
/// the fill — the Transfers row's orange "Cancel". `None` is the neutral
/// variant (a `raised` fill and plain text) used by that view's footer
/// actions, which are chrome rather than status.
///
/// Distinct from [`primary_button`]/[`quiet_danger_button`], which are
/// `egui::Button`s styled through the shared `Visuals`: this one paints
/// itself, because a pill's radius and its tinted, status-colored fill are
/// exactly the two things `Visuals` applies uniformly to every button.
pub fn pill_button(
    ui: &mut egui::Ui,
    pal: Palette,
    label: &str,
    accent: Option<egui::Color32>,
) -> egui::Response {
    const PAD_X: f32 = 12.0;
    let font = egui::TextStyle::Small.resolve(ui.style());
    let fg = accent.unwrap_or(pal.text);
    let galley = elided(ui, label, font, fg, f32::INFINITY);
    let size = galley.size();
    let (rect, resp) = ui.allocate_exact_size(
        egui::vec2(size.x + PAD_X * 2.0, size.y + 12.0),
        egui::Sense::click(),
    );
    let base = match accent {
        Some(c) => tint(pal, c),
        None => pal.raised,
    };
    let fill = if resp.is_pointer_button_down_on() {
        lift(pal, base, 0.18)
    } else if resp.hovered() {
        lift(pal, base, 0.09)
    } else {
        base
    };
    let p = ui.painter_at(rect);
    p.rect_filled(rect, pill_rounding(), fill);
    p.galley(
        egui::pos2(
            rect.center().x - size.x / 2.0,
            rect.center().y - size.y / 2.0,
        ),
        galley,
        fg,
    );
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

/// A small non-interactive status pill: `text` on a [`tint`]ed background in
/// `color` — the Quick Connect panel's live TLS/plaintext badge. The
/// unfilled twin of [`status_chip`]: no dot, no count, just a label, for a
/// caller whose color already carries the whole message.
pub fn status_badge(ui: &mut egui::Ui, pal: Palette, color: egui::Color32, text: &str) {
    const PAD_X: f32 = 10.0;
    let font = egui::TextStyle::Small.resolve(ui.style());
    let galley = elided(ui, text, font, color, f32::INFINITY);
    let size = galley.size();
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(size.x + PAD_X * 2.0, size.y + 8.0),
        egui::Sense::hover(),
    );
    let p = ui.painter_at(rect);
    p.rect_filled(rect, pill_rounding(), tint(pal, color));
    p.galley(
        egui::pos2(
            rect.center().x - size.x / 2.0,
            rect.center().y - size.y / 2.0,
        ),
        galley,
        color,
    );
}

/// One server-status chip in the Networks dialog's status strip: a
/// connection dot plus the server's name. `selected` tints it with the
/// accent, like [`sidebar_row`]'s active bar. A real clickable widget
/// (`Sense::click`, like [`pill_button`]), not a static readout like
/// [`status_chip`]. Its own smaller corner radius: at this compact height,
/// [`radius`]/[`pill_rounding`] would make the leading dot read as one
/// round blob instead of a subtly-rounded rectangle.
pub fn server_chip(
    ui: &mut egui::Ui,
    pal: Palette,
    label: &str,
    dot_color: egui::Color32,
    selected: bool,
) -> egui::Response {
    const DOT: f32 = 8.0;
    const PAD_X: f32 = 10.0;
    const GAP: f32 = 6.0;
    // Deliberately smaller than both `radius()` and `PILL_R` — see the
    // doc comment above.
    const CHIP_R: u8 = 5;
    let font = egui::TextStyle::Small.resolve(ui.style());
    let fg = if selected { pal.accent } else { pal.text };
    let galley = elided(ui, label, font, fg, 180.0);
    let size = galley.size();
    let (rect, resp) = ui.allocate_exact_size(
        egui::vec2(PAD_X * 2.0 + DOT + GAP + size.x, size.y.max(DOT) + 10.0),
        egui::Sense::click(),
    );
    let p = ui.painter_at(rect);
    // Chips after the first start at fractional x (they follow text widths),
    // and an unaligned rect smears its edges across two pixel columns —
    // snap the painted rect so every edge lands crisply on the pixel grid.
    let rect = rect.round_to_pixels(p.pixels_per_point());
    let base = if selected {
        tint(pal, pal.accent)
    } else {
        pal.raised
    };
    let fill = if resp.is_pointer_button_down_on() {
        lift(pal, base, 0.18)
    } else if resp.hovered() {
        lift(pal, base, 0.09)
    } else {
        base
    };
    let chip_rounding = egui::CornerRadius::same(CHIP_R);
    if selected {
        // The border is an accent fill with the chip fill inset over it by
        // a whole number of physical pixels, not a `rect_stroke`: a 1pt
        // stroke centered on the edge straddles pixel boundaries at
        // fractional scale factors and comes out blurred on some sides and
        // sharp on others.
        let bw = 1.0_f32
            .round_to_pixels(p.pixels_per_point())
            .max(1.0 / p.pixels_per_point());
        p.rect_filled(rect, chip_rounding, pal.accent);
        let inner_r = egui::CornerRadius::from(f32::from(CHIP_R) - bw);
        p.rect_filled(rect.shrink(bw), inner_r, fill);
    } else {
        p.rect_filled(rect, chip_rounding, fill);
    }
    let mut x = rect.left() + PAD_X;
    p.circle_filled(
        egui::pos2(x + DOT / 2.0, rect.center().y),
        DOT / 2.0,
        dot_color,
    );
    x += DOT + GAP;
    p.galley(egui::pos2(x, rect.center().y - size.y / 2.0), galley, fg);
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, selected, label));
    resp
}

/// An icon-only toggle button: a real `egui::Button` (keeps focus ring,
/// hover/press visuals, Space/Enter) with a hand-painted glyph instead of
/// text. `size` is square, left to the caller to match a neighboring
/// control. `label` doubles as accessible name and hover tooltip.
pub fn icon_toggle_button(
    ui: &mut egui::Ui,
    size: f32,
    paint: impl FnOnce(&egui::Painter, egui::Rect, egui::Color32),
    label: &str,
    active: bool,
) -> egui::Response {
    let resp = ui
        .add(
            egui::Button::new("")
                .min_size(egui::vec2(size, size))
                .corner_radius(radius())
                .selected(active),
        )
        .on_hover_text(label);
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, active, label));
    let fg = if active {
        ui.visuals().selection.stroke.color
    } else {
        ui.visuals().text_color()
    };
    paint(&ui.painter_at(resp.rect), resp.rect, fg);
    resp
}

/// A square `size`×`size` button showing only a painted icon. Allocated
/// at exactly that size, so a layout can't stretch it the way it can an
/// empty-text [`egui::Button`]. `label` doubles as accessible name and
/// hover tooltip.
pub fn icon_button(
    ui: &mut egui::Ui,
    size: f32,
    paint: impl FnOnce(&egui::Painter, egui::Rect, egui::Color32),
    label: &str,
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
    let visuals = ui.style().interact(&resp);
    if ui.is_rect_visible(rect) {
        ui.painter().rect(
            rect,
            radius(),
            visuals.weak_bg_fill,
            visuals.bg_stroke,
            egui::StrokeKind::Inside,
        );
        paint(&ui.painter_at(rect), rect, visuals.text_color());
    }
    resp.on_hover_text(label)
}

/// A slim progress bar with fully rounded ends and a two-stop horizontal
/// gradient, painted into `rect`. epaint has no rounded-gradient primitive,
/// so the fill is a 4-vertex gradient mesh between two round caps carrying
/// the gradient's own end colors, so the seam is invisible.
pub fn paint_progress(
    painter: &egui::Painter,
    pal: Palette,
    rect: egui::Rect,
    frac: f32,
    color: egui::Color32,
) {
    let r = rect.height() / 2.0;
    painter.rect_filled(rect, egui::CornerRadius::from(r), pal.sel);
    let frac = frac.clamp(0.0, 1.0);
    if frac <= 0.0 {
        return;
    }
    // a nearly-empty bar shows a dot, not a sliver too thin to see
    let w = (rect.width() * frac).max(rect.height()).min(rect.width());
    let fill = egui::Rect::from_min_size(rect.min, egui::vec2(w, rect.height()));
    // far stop is where the fill ends, not the track — a 10% bar shows the
    // first tenth of the ramp, not the whole ramp squeezed into a sliver
    let end = mix(color, lift(pal, color, 0.34), frac);
    let cy = fill.center().y;
    painter.circle_filled(egui::pos2(fill.left() + r, cy), r, color);
    painter.circle_filled(egui::pos2(fill.right() - r, cy), r, end);
    let body = egui::Rect::from_min_max(
        egui::pos2(fill.left() + r, fill.top()),
        egui::pos2(fill.right() - r, fill.bottom()),
    );
    if body.width() > 0.0 {
        let mut mesh = egui::Mesh::default();
        mesh.colored_vertex(body.left_top(), color);
        mesh.colored_vertex(body.left_bottom(), color);
        mesh.colored_vertex(body.right_top(), end);
        mesh.colored_vertex(body.right_bottom(), end);
        mesh.add_triangle(0, 1, 2);
        mesh.add_triangle(2, 1, 3);
        painter.add(egui::Shape::mesh(mesh));
    }
}

/// An accent-filled "primary" action button (Connect / Save / Accept) — the
/// only accent fill in the app.
pub fn primary_button(pal: Palette, text: impl Into<String>) -> impl egui::Widget {
    egui::Button::new(
        egui::RichText::new(text.into())
            .color(pal.on_accent)
            .strong(),
    )
    .fill(pal.accent)
    .corner_radius(radius())
}

/// A frameless "danger" action button (Delete / Decline / Cancel) — just a
/// colored label with a hover fill, not an outlined pill.
pub fn quiet_danger_button(pal: Palette, text: impl Into<String>) -> impl egui::Widget {
    let v = pal.variant;
    egui::Button::new(egui::RichText::new(text.into()).color(for_mode(v, DANGER)))
        .frame(true)
        .corner_radius(radius())
}

/// `ui.selectable_label` whose size doesn't change with hover or selection.
///
/// egui 0.36 lays out an idle, unselected `Button::selectable` without its
/// frame, and that margin leaves out the stroke and hover expansion the
/// framed (hovered or selected) button counts — so it is a stroke-width
/// smaller per side, and every widget after it in a row shifts as the
/// pointer crosses it. Always framing it, with the idle unselected stroke
/// made transparent, keeps one size and the same look.
pub fn selectable(
    ui: &mut egui::Ui,
    selected: bool,
    text: impl Into<egui::WidgetText>,
) -> egui::Response {
    ui.scope(|ui| {
        if !selected {
            ui.visuals_mut().widgets.inactive.bg_stroke.color = egui::Color32::TRANSPARENT;
        }
        ui.add(egui::Button::selectable(selected, text).frame_when_inactive(true))
    })
    .inner
}

#[cfg(test)]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::helpers::TestFrame as _;

    /// The icon button stays square even in a right-to-left row, where an
    /// empty-text `Button` came out stretched.
    #[test]
    fn icon_button_is_exactly_square() {
        egui::__run_test_ui(|ui| {
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let r = icon_button(ui, 20.0, |_, _, _| {}, "x");
                    assert_eq!(r.rect.size(), egui::vec2(20.0, 20.0));
                });
            });
        });
    }

    /// A strip of `selectable`s must not reflow as the pointer crosses one:
    /// the hovered and the selected label take the idle label's size.
    #[test]
    fn selectable_keeps_its_size_when_hovered_or_selected() {
        let ctx = egui::Context::default();
        crate::theme::apply(
            &ctx,
            crate::theme::Variant::Light,
            crate::theme::AccentMode::Brand,
            13.0,
            12.0,
        );
        let mut rects = Vec::new();
        let frame = |pointer: Option<egui::Pos2>, rects: &mut Vec<egui::Rect>| {
            let mut input = egui::RawInput::default();
            if let Some(pos) = pointer {
                input.events.push(egui::Event::PointerMoved(pos));
            }
            rects.clear();
            let _ = ctx.test_frame(input, |ui| {
                ui.horizontal(|ui| {
                    rects.push(selectable(ui, false, "#one").rect);
                    rects.push(selectable(ui, false, "#two").rect);
                    rects.push(selectable(ui, true, "#two").rect);
                });
            });
        };
        frame(None, &mut rects);
        frame(None, &mut rects);
        let idle = rects.clone();
        assert_eq!(idle[1].size(), idle[2].size(), "selected differs from idle");
        // Hover "#one" (the widget state is read back a pass later).
        let over = idle[0].center();
        frame(Some(over), &mut rects);
        frame(Some(over), &mut rects);
        assert_eq!(rects, idle, "hovering a label moved the strip");
    }
}
