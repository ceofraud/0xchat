//! The DCC views: the transfers/offers status table and a DCC chat window.

use eframe::egui;
use oxchat_core::app::{IrcApp, OfferAction};
use oxchat_core::dcc::{DccChatState, DccDirection, DccOfferKind, DccTransfer, DccTransferStatus};
use oxchat_core::ids::DccTransferId;
use oxchat_core::model::Tab;

use crate::theme::{self, Palette, StatusGlyph};

use super::{channel_transcript_menu, TabPanels};

/// Which of the three status groups a transfer belongs to. This is the one
/// classification the whole view is built on: it picks the section a row is
/// filed under, the summary chip it is counted in, and the single color
/// every part of that row is painted in (badge tint, progress fill, status
/// pill). Deriving all four from one enum is what keeps them from drifting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    /// Waiting, connecting or moving bytes.
    Active,
    /// Finished successfully.
    Done,
    /// Failed — or canceled. Canceled isn't a failure, but it is the same
    /// thing to the reader ("this did not arrive"), and giving it a fourth
    /// section of its own for what is usually a single row would cost more
    /// than it explains. The row still says "Canceled", not "Failed".
    Failed,
}

impl Phase {
    fn of(status: &DccTransferStatus) -> Self {
        match status {
            DccTransferStatus::Waiting
            | DccTransferStatus::Connecting
            | DccTransferStatus::Active => Self::Active,
            DccTransferStatus::Done => Self::Done,
            DccTransferStatus::Canceled | DccTransferStatus::Failed(_) => Self::Failed,
        }
    }

    /// Index into the three per-phase buckets `ui_transfers_view` sorts
    /// rows into — and, through `ALL`, the order the sections and chips are
    /// laid out in.
    fn idx(self) -> usize {
        match self {
            Self::Active => 0,
            Self::Done => 1,
            Self::Failed => 2,
        }
    }

    const ALL: [Self; 3] = [Self::Active, Self::Done, Self::Failed];

    /// The status color: the app's accent (brand copper, i.e. orange, unless
    /// the user opted into `AccentMode::System`) for a running transfer, and
    /// the palette's own mode-mapped success/danger for the two finished
    /// states. Taken from the palette rather than the mockup's fixed hexes
    /// so the Light and Darcula variants stay legible — those two carry
    /// darkened/brightened twins of the same three hues for exactly this.
    fn color(self, pal: Palette) -> egui::Color32 {
        match self {
            Self::Active => pal.accent,
            Self::Done => pal.success,
            Self::Failed => pal.danger,
        }
    }

    /// The section heading above this phase's rows.
    fn section(self) -> &'static str {
        match self {
            Self::Active => "In progress",
            Self::Done => "Received",
            Self::Failed => "Failed",
        }
    }

    /// The (shorter) label on this phase's summary chip in the header.
    fn chip(self) -> &'static str {
        match self {
            Self::Active => "Active",
            Self::Done => "Done",
            Self::Failed => "Failed",
        }
    }
}

/// What the user asked of a row, returned rather than acted on inside the
/// row painter because applying it needs `&mut self.dcc` while the row is
/// still holding a `&DccTransfer` borrowed out of it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum RowAction {
    None,
    Cancel,
    Retry,
    Remove,
}

/// The uppercase file-type shown in a row's badge: at most four characters
/// so it fits the 34px square, and "FILE" for a name with no usable
/// extension at all (the badge is never blank).
fn file_type(name: &str) -> String {
    let ext: String = name
        .rsplit_once('.')
        .map(|(_, e)| e)
        .unwrap_or_default()
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .take(4)
        .collect();
    if ext.is_empty() {
        "FILE".to_string()
    } else {
        ext.to_uppercase()
    }
}

/// Height of one transfer row: the 34px file-type badge plus the mockup's
/// 11px of padding above and below it.
const ROW_H: f32 = 56.0;
/// Horizontal padding inside a row, and the gap between its columns.
const ROW_PAD_X: f32 = 12.0;
const ICON: f32 = 34.0;
const GAP: f32 = 12.0;
/// The ghost "×" remove button at the far right of every row.
const REMOVE: f32 = 26.0;
/// Preferred width of the progress column. Shrinks on a narrow window (see
/// `MIN_NAME`), never grows.
const BAR_W: f32 = 180.0;
/// The name column never gives up more than this to the status column —
/// past that point the progress bar shrinks instead, since a row whose
/// filename has been elided to nothing tells the reader less than a
/// slightly shorter bar does.
const MIN_NAME: f32 = 90.0;
/// A failed row's error pill is capped here so one long `io::Error` can't
/// push the filename off its own row; the full text stays in the tooltip.
const ERROR_MAX: f32 = 280.0;

/// One transfer row, hand-laid-out: a tinted file-type badge, a two-line
/// name block, a phase-specific status column and a ghost remove button,
/// on a background that lifts under the pointer.
///
/// Painted directly rather than composed from egui widgets for the same
/// reason `theme::sidebar_row` is — the two stacked text lines on the left
/// and the right-aligned, fixed-width status column don't come out of a
/// `horizontal` layout aligned to each other, and the whole row needs one
/// hover highlight behind parts that are separately interactive.
///
/// `retry` puts a "Retry" button beside a failed row's status — only for a
/// download that can be asked for again (see `IrcApp::retry_request`).
fn transfer_row(
    ui: &mut egui::Ui,
    pal: Palette,
    t: &DccTransfer,
    phase: Phase,
    retry: bool,
) -> RowAction {
    let color = phase.color(pal);
    let small = egui::TextStyle::Small.resolve(ui.style());
    let body = egui::TextStyle::Body.resolve(ui.style());
    let (rect, resp) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), ROW_H),
        egui::Sense::hover(),
    );
    // `contains_pointer`, not `hovered`: the Cancel and remove buttons are
    // registered on top of this rect below, and would otherwise steal the
    // row's own hover the moment the pointer reached the controls the
    // highlight exists to reveal.
    let row_hot = resp.contains_pointer();
    let p = ui.painter_at(rect);
    if row_hot {
        p.rect_filled(rect, theme::rounding(), pal.raised);
    }

    // --- File-type badge ---------------------------------------------------
    let icon_rect = egui::Rect::from_center_size(
        egui::pos2(rect.left() + ROW_PAD_X + ICON / 2.0, rect.center().y),
        egui::vec2(ICON, ICON),
    );
    p.rect_filled(icon_rect, theme::rounding(), theme::tint(pal, color));
    let ext = theme::elided(ui, file_type(&t.filename), small.clone(), color, ICON - 6.0);
    let ext_size = ext.size();
    p.galley(icon_rect.center() - ext_size / 2.0, ext, color);

    // --- Right-hand controls and status, laid out from the right edge ---
    let mut action = RowAction::None;
    let mut right = rect.right() - ROW_PAD_X;

    let rm_rect = egui::Rect::from_center_size(
        egui::pos2(right - REMOVE / 2.0, rect.center().y),
        egui::vec2(REMOVE, REMOVE),
    );
    let rm = ui.interact(
        rm_rect,
        ui.scope_id().with(("transfer_remove", t.id)),
        egui::Sense::click(),
    );
    if rm.hovered() {
        p.rect_filled(rm_rect, theme::pill_rounding(), pal.sel);
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    // Always drawn, but faint until the row is hovered — a control that
    // only appears on hover is one a reader has to discover by accident.
    theme::paint_status_glyph(
        &p,
        StatusGlyph::Cross,
        egui::Rect::from_center_size(rm_rect.center(), egui::vec2(13.0, 13.0)),
        if rm.hovered() {
            pal.text
        } else if row_hot {
            pal.text_muted
        } else {
            pal.text_faint
        },
    );
    if rm.clicked() {
        action = RowAction::Remove;
    }
    right -= REMOVE + 6.0;

    // How much the status column may take before it starts eating the
    // filename instead of the other way round.
    let name_left = icon_rect.right() + GAP;
    let budget = (right - name_left - GAP - MIN_NAME).max(0.0);

    match phase {
        Phase::Active => {
            let (cancel, pill) = action_pill(ui, &p, pal, right, rect, "Cancel", color, t);
            if cancel.clicked() {
                action = RowAction::Cancel;
            }
            right = pill.left() - 14.0;

            let bar_w = BAR_W.min((budget - (pill.width() + 14.0)).max(0.0));
            if bar_w >= 48.0 {
                let frac = if t.size > 0 {
                    t.received as f32 / t.size as f32
                } else {
                    0.0
                };
                // Bar + caption stacked, centered as a block on the row.
                let bar = egui::Rect::from_min_size(
                    egui::pos2(right - bar_w, rect.center().y - 11.0),
                    egui::vec2(bar_w, 5.0),
                );
                theme::paint_progress(&p, pal, bar, frac, color);
                let rate = oxchat_core::dcc::format_rate(t.rate);
                let pct = format!("{:.0}%", frac.clamp(0.0, 1.0) * 100.0);
                let left_text = if rate.is_empty() {
                    pct
                } else {
                    format!("{pct} · {rate}")
                };
                let eta = oxchat_core::dcc::format_eta(t.size.saturating_sub(t.received), t.rate);
                let cap_y = bar.bottom() + 4.0;
                let eta_g = (!eta.is_empty()).then(|| {
                    theme::elided(
                        ui,
                        format!("{eta} left"),
                        small.clone(),
                        pal.text_muted,
                        bar_w * 0.55,
                    )
                });
                let eta_w = eta_g.as_ref().map_or(0.0, |g| g.size().x);
                let left_g = theme::elided(
                    ui,
                    left_text,
                    small.clone(),
                    pal.text_muted,
                    (bar_w - eta_w - 6.0).max(0.0),
                );
                p.galley(egui::pos2(bar.left(), cap_y), left_g, pal.text_muted);
                if let Some(g) = eta_g {
                    p.galley(egui::pos2(bar.right() - eta_w, cap_y), g, pal.text_muted);
                }
                right = bar.left() - GAP;
            }
        }
        Phase::Done => {
            // The section says "Received", but a row can be an upload —
            // the pill is the only place that distinguishes the two.
            let word = match t.direction {
                DccDirection::Receive => "Received",
                DccDirection::Send => "Sent",
            };
            right = status_pill(
                ui,
                &p,
                pal,
                right,
                rect,
                StatusGlyph::Check,
                color,
                word,
                budget,
                None,
            );
        }
        Phase::Failed => {
            let mut budget = budget;
            if retry {
                // the accent, not the row's red: this is the way forward
                let (button, pill) = action_pill(ui, &p, pal, right, rect, "Retry", pal.accent, t);
                if button.on_hover_text("Ask for this file again").clicked() {
                    action = RowAction::Retry;
                }
                right = pill.left() - 8.0;
                budget = (budget - pill.width() - 8.0).max(0.0);
            }
            let (word, full) = match &t.status {
                DccTransferStatus::Failed(e) => (e.as_str(), Some(e.as_str())),
                _ => ("Canceled", None),
            };
            right = status_pill(
                ui,
                &p,
                pal,
                right,
                rect,
                StatusGlyph::Cross,
                color,
                word,
                budget.min(ERROR_MAX),
                full,
            );
        }
    }

    // --- Name block --------------------------------------------------------
    let name_w = (right - GAP - name_left).max(0.0);
    let name = theme::elided(ui, &t.filename, body, pal.text, name_w);
    let sub = theme::elided(
        ui,
        format!("{} · {}", t.peer, oxchat_core::dcc::format_size(t.size)),
        small,
        pal.text_muted,
        name_w,
    );
    let (name_size, sub_size) = (name.size(), sub.size());
    let top = rect.center().y - (name_size.y + 2.0 + sub_size.y) / 2.0;
    let elided = name.elided;
    p.galley(egui::pos2(name_left, top), name, pal.text);
    p.galley(
        egui::pos2(name_left, top + name_size.y + 2.0),
        sub,
        pal.text_muted,
    );
    // Only when the name actually didn't fit — a tooltip on every row would
    // fire constantly while scanning the list and say nothing new.
    if elided {
        resp.on_hover_text(&t.filename);
    }
    action
}

/// A clickable pill button ending at `right`, centered on `row`: the
/// active row's "Cancel" and a failed one's "Retry". The identical shape
/// to `theme::pill_button`, positioned by hand. Returns its response and
/// rect, for the next column to lay out against.
#[allow(clippy::too_many_arguments)] // one per independent axis of the pill
fn action_pill(
    ui: &mut egui::Ui,
    p: &egui::Painter,
    pal: Palette,
    right: f32,
    row: egui::Rect,
    text: &str,
    color: egui::Color32,
    t: &DccTransfer,
) -> (egui::Response, egui::Rect) {
    let small = egui::TextStyle::Small.resolve(ui.style());
    let label = theme::elided(ui, text, small, color, f32::INFINITY);
    let label_size = label.size();
    let pill = egui::Rect::from_center_size(
        egui::pos2(right - (label_size.x + 28.0) / 2.0, row.center().y),
        egui::vec2(label_size.x + 28.0, label_size.y + 12.0),
    );
    let resp = ui.interact(
        pill,
        ui.scope_id().with(("transfer_action", text, t.id)),
        egui::Sense::click(),
    );
    // Lifted the same way `theme::pill_button` lifts its own fill.
    let base = theme::tint(pal, color);
    p.rect_filled(
        pill,
        theme::pill_rounding(),
        if resp.is_pointer_button_down_on() {
            theme::lift(pal, base, 0.18)
        } else if resp.hovered() {
            theme::lift(pal, base, 0.09)
        } else {
            base
        },
    );
    p.galley(pill.center() - label_size / 2.0, label, color);
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    (resp, pill)
}

/// The right-aligned status pill shared by the finished phases: a
/// [`StatusGlyph`] and a label on a [`theme::tint`]ed background, capped at
/// `max_w` and elided inside it. `tooltip` carries the untruncated text
/// (a failed row's full error). Returns the new right edge for whatever is
/// laid out to its left.
#[allow(clippy::too_many_arguments)] // one per independent axis of the pill
fn status_pill(
    ui: &mut egui::Ui,
    p: &egui::Painter,
    pal: Palette,
    right: f32,
    row: egui::Rect,
    glyph: StatusGlyph,
    color: egui::Color32,
    text: &str,
    max_w: f32,
    tooltip: Option<&str>,
) -> f32 {
    const PAD_X: f32 = 10.0;
    const ICON_W: f32 = 13.0;
    const ICON_GAP: f32 = 6.0;
    let small = egui::TextStyle::Small.resolve(ui.style());
    let text_max = (max_w - PAD_X * 2.0 - ICON_W - ICON_GAP).max(0.0);
    let label = theme::elided(ui, text, small, color, text_max);
    let size = label.size();
    let w = PAD_X * 2.0 + ICON_W + ICON_GAP + size.x;
    let pill = egui::Rect::from_center_size(
        egui::pos2(right - w / 2.0, row.center().y),
        egui::vec2(w, size.y + 10.0),
    );
    p.rect_filled(pill, theme::pill_rounding(), theme::tint(pal, color));
    theme::paint_status_glyph(
        p,
        glyph,
        egui::Rect::from_center_size(
            egui::pos2(pill.left() + PAD_X + ICON_W / 2.0, pill.center().y),
            egui::vec2(ICON_W, ICON_W),
        ),
        color,
    );
    p.galley(
        egui::pos2(
            pill.left() + PAD_X + ICON_W + ICON_GAP,
            pill.center().y - size.y / 2.0,
        ),
        label,
        color,
    );
    if let Some(full) = tooltip {
        ui.interact(
            pill,
            ui.scope_id()
                .with(("transfer_error", pill.left() as i32, row.top() as i32)),
            egui::Sense::hover(),
        )
        .on_hover_text(full);
    }
    pill.left()
}

pub trait TransfersTab {
    fn ui_transfers_view(&mut self, ui: &mut egui::Ui);

    fn ui_dcc_chat_tab(&mut self, ui: &mut egui::Ui, idx: usize);
}

impl TransfersTab for IrcApp {
    /// The Transfers view: pending offers first (always visible, never
    /// scrolled away), then every transfer grouped into three status
    /// sections — In progress / Received / Failed, newest first inside
    /// each — over a pinned footer. Each section's rows, the header chip
    /// counting them and every colored element inside a row all come from
    /// the same [`Phase`].
    fn ui_transfers_view(&mut self, ui: &mut egui::Ui) {
        let pal = theme::pal(ui);

        // One pass over the list fills the three buckets; nothing below
        // re-tests a status. `rev` gives newest first within each section,
        // since `DccManager` appends new transfers to the end.
        let mut groups: [Vec<usize>; 3] = Default::default();
        for (i, t) in self.dcc.transfers.iter().enumerate().rev() {
            groups[Phase::of(&t.status).idx()].push(i);
        }
        let total = self.dcc.transfers.len();

        Self::channel_header(ui, |ui| {
            ui.strong("Transfers");
            ui.label(
                egui::RichText::new(format!("{total} total"))
                    .small()
                    .color(pal.text_muted),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                // `right_to_left` places the first item furthest right, so
                // the chips are added in reverse to read Active/Done/Failed
                // left-to-right.
                if total > 0 {
                    for phase in Phase::ALL.into_iter().rev() {
                        let n = groups[phase.idx()].len();
                        theme::status_chip(ui, pal, phase.color(pal), phase.chip(), n)
                            .on_hover_text(format!("{n} {}", phase.section().to_lowercase()));
                    }
                }
            });
        });

        if !self.dcc.pending_offers.is_empty() {
            let mut action: Option<OfferAction> = None;
            for i in 0..self.dcc.pending_offers.len() {
                let (id, peer, what, inward) = {
                    let o = &self.dcc.pending_offers[i];
                    let mut what = match &o.kind {
                        DccOfferKind::Chat => "wants a DCC chat".to_string(),
                        DccOfferKind::Send { filename, size } => format!(
                            "wants to send you {filename} ({})",
                            oxchat_core::dcc::format_size(*size)
                        ),
                    };
                    match o.address() {
                        Some((ip, port)) => what.push_str(&format!(" from {ip}:{port}")),
                        // the sender connects to us instead
                        None if o.is_passive() => what.push_str(" (passive)"),
                        None => {}
                    }
                    (o.id, o.peer.clone(), what, o.targets_local_network())
                };
                ui.horizontal(|ui| {
                    ui.strong(&peer);
                    ui.label(egui::RichText::new(&what).color(pal.text_muted));
                    // the address is the peer's claim: accepting connects
                    // to it, so one pointing inward makes the client reach
                    // a service on this computer or network for them
                    if inward {
                        ui.label(egui::RichText::new("⚠ local address").color(pal.warning))
                            .on_hover_text(
                                "This offer points at this computer or your local network, \
                                 not at the sender's internet address. Accepting connects \
                                 there. Only accept if you expected it.",
                            );
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.add(theme::quiet_danger_button(pal, "Decline")).clicked() {
                            action = Some(OfferAction::Decline(id));
                        }
                        if ui.add(theme::primary_button(pal, "Accept")).clicked() {
                            action = Some(OfferAction::Accept(id));
                        }
                    });
                });
                ui.add_space(2.0);
            }
            if let Some(a) = action {
                match a {
                    OfferAction::Accept(i) => self.accept_dcc_offer(i),
                    OfferAction::Decline(i) => self.decline_dcc_offer(i),
                }
            }
            theme::hairline(ui, pal);
            ui.add_space(4.0);
        }

        // Reserve the footer strip FIRST so the scroll area below can never
        // claim its space — the same pinned-footer pattern as the sidebar
        // (see `ui_sidebar`'s "sidebar_footer" panel). "Clear finished" is
        // applied only after the list is drawn: `groups` holds indices
        // into `transfers`, and clearing now would leave them pointing
        // past its end.
        let mut clear_finished = false;
        egui::Panel::bottom("transfers_footer")
            // Horizontal margin derived from `theme::HEADER_MARGIN_X` (not
            // just numerically equal to it — see that constant's doc), so
            // this row's buttons line up with the rounded "Transfers"
            // header strip above instead of sitting flush against the
            // window edge.
            .frame(
                egui::Frame::new()
                    .fill(pal.surface)
                    .inner_margin(egui::Margin::symmetric(theme::HEADER_MARGIN_X, 8)),
            )
            // egui draws a bottom panel's separator along its *top* edge,
            // using `widgets.noninteractive.bg_stroke` — exactly the
            // hairline this strip wants between itself and the list.
            .show_separator_line(true)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    clear_finished = theme::pill_button(ui, pal, "Clear finished", None).clicked();
                    if theme::pill_button(ui, pal, "Open Download Location", None).clicked() {
                        crate::desktop::open_folder(&self.dcc.download_dir);
                    }
                    // Elided rather than allowed to overflow: a deep
                    // download path could otherwise run past the window
                    // edge and push the whole row out of view.
                    let path = self.dcc.download_dir.display().to_string();
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(format!("Saved to {path}"))
                                .small()
                                .color(pal.text_faint),
                        )
                        .truncate(),
                    )
                    .on_hover_text(path);
                });
            });

        if total == 0 {
            // No list to scroll: center the empty state in the remaining
            // space instead of pinning it to the top-left like a list row.
            ui.centered_and_justified(|ui| {
                ui.label(egui::RichText::new("No transfers yet.").color(pal.text_muted));
            });
            return;
        }

        let mut cancel: Option<DccTransferId> = None;
        let mut retry: Option<DccTransferId> = None;
        let mut remove: Option<DccTransferId> = None;
        egui::ScrollArea::vertical()
            .id_salt("transfers_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                // Rows paint their own hover fill and padding edge to edge,
                // so the list needs no spacing of its own between them.
                ui.spacing_mut().item_spacing.y = 2.0;
                // Every row is ROW_H tall, so only the rows in view are
                // painted and the rest are skipped as blank space of the
                // same height: a long session's finished transfers laid out
                // two galleys and a pill each, every frame, all off-screen.
                let pitch = ROW_H + ui.spacing().item_spacing.y;
                let visible = ui.clip_rect().y_range();
                for phase in Phase::ALL {
                    let rows = &groups[phase.idx()];
                    if rows.is_empty() {
                        continue;
                    }
                    ui.add_space(10.0);
                    theme::section_divider(ui, pal, phase.section());
                    ui.add_space(4.0);
                    let top = ui.cursor().top();
                    let row_at = |y: f32| ((y - top) / pitch).max(0.0) as usize;
                    let first = row_at(visible.min).min(rows.len());
                    let end = (row_at(visible.max) + 1).clamp(first, rows.len());
                    ui.add_space(first as f32 * pitch);
                    for &i in &rows[first..end] {
                        let t = &self.dcc.transfers[i];
                        let can_retry = phase == Phase::Failed && self.retry_request(t).is_some();
                        match transfer_row(ui, pal, t, phase, can_retry) {
                            RowAction::Cancel => cancel = Some(t.id),
                            RowAction::Retry => retry = Some(t.id),
                            RowAction::Remove => remove = Some(t.id),
                            RowAction::None => {}
                        }
                    }
                    ui.add_space((rows.len() - end) as f32 * pitch);
                }
                ui.add_space(6.0);
            });
        if let Some(i) = cancel {
            self.dcc.cancel_transfer(i);
        }
        if let Some(i) = retry {
            self.retry_transfer(i);
        }
        if let Some(i) = remove {
            self.dcc.remove_transfer(i);
        }
        if clear_finished {
            self.dcc.clear_finished();
        }
    }

    /// One DCC chat window: a transcript panel like a DM, with the chat
    /// state (waiting / connected / closed) above it.
    fn ui_dcc_chat_tab(&mut self, ui: &mut egui::Ui, idx: usize) {
        let Some(chat) = self.dcc.chats.get(idx) else {
            return;
        };
        let peer = chat.peer.clone();
        let state = chat.state.clone();
        let full_h = ui.available_height();
        let prefs = crate::render::render_prefs(self, ui);
        let tab = Tab::DccChat(self.dcc.chats[idx].id);
        let group_opts = crate::render::group_opts(self, &tab);
        let mut join_channel: Option<String> = None;
        let mut join_channel_dbl: Option<String> = None;
        let channel_click = |chan: &str| join_channel_dbl = Some(chan.to_string());
        let channel_menu =
            |ui: &mut egui::Ui, chan: &str| channel_transcript_menu(ui, chan, &mut join_channel);
        Self::channel_panel_with_header_rows(
            ui,
            // keyed by the chat's stable id, not its list position: closing
            // an earlier chat shifts positions, and the scroll area's layout
            // cache would then show the closed chat's rows here
            &format!("dcc_chat_scroll_{}", self.dcc.chats[idx].id.get()),
            ui.available_width(),
            full_h,
            true,
            |ui| {
                ui.strong(format!("{peer} (DCC Chat)"));
                ui.separator();
                let state_text = match state {
                    DccChatState::Waiting => "waiting for connection…",
                    DccChatState::Open => "connected",
                    DccChatState::Closed => "closed",
                };
                ui.weak(state_text);
            },
            &self.dcc.chats[idx].transcript,
            crate::fonts::resolved_bold_family(ui).as_ref(),
            &prefs,
            &group_opts,
            |_| {},
            |_, _| {},
            channel_click,
            channel_menu,
        );
        if let Some(chan) = join_channel.or(join_channel_dbl) {
            self.join_channel(&chan);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_type_badge_is_short_uppercase_and_never_blank() {
        assert_eq!(file_type("project-backup-2026.tar"), "TAR");
        assert_eq!(file_type("meeting-notes-q3.mp4"), "MP4");
        // Longer than the 34px square holds, so it's cut to four.
        assert_eq!(file_type("archive.tar.gzip2"), "GZIP");
        // Punctuation inside the extension is dropped, not painted.
        assert_eq!(file_type("dump.r-a-r"), "RAR");
        // No extension at all, a trailing dot, and a dotfile all still get
        // a legible badge rather than an empty tinted square.
        assert_eq!(file_type("README"), "FILE");
        assert_eq!(file_type("weird."), "FILE");
        assert_eq!(file_type(".gitignore"), "GITI");
    }

    #[test]
    fn every_status_lands_in_exactly_one_section() {
        use DccTransferStatus as S;
        let phase = |s: S| Phase::of(&s);
        assert_eq!(phase(S::Waiting), Phase::Active);
        assert_eq!(phase(S::Connecting), Phase::Active);
        assert_eq!(phase(S::Active), Phase::Active);
        assert_eq!(phase(S::Done), Phase::Done);
        // Canceled is filed under Failed on purpose — see `Phase::Failed`.
        assert_eq!(phase(S::Canceled), Phase::Failed);
        assert_eq!(phase(S::Failed("nope".into())), Phase::Failed);
    }

    /// `Phase::idx` indexes the three buckets `ui_transfers_view` sorts rows
    /// into, so the indices must be distinct and cover 0..3 exactly — a
    /// collision would silently merge two sections into one.
    #[test]
    fn phase_indices_cover_every_bucket_exactly_once() {
        let mut seen = [false; 3];
        for phase in Phase::ALL {
            assert!(!seen[phase.idx()], "two phases share a bucket");
            seen[phase.idx()] = true;
        }
        assert!(seen.iter().all(|&s| s));
    }

    use crate::test_support::*;

    #[test]
    #[ignore = "offline headless frame workload; run in release mode"]
    fn performance_transfers_frames() {
        let mut app = IrcApp::for_test();
        // a long session's worth of finished downloads under a few running ones
        for i in 0..5_000u64 {
            let status = match i % 50 {
                0 => DccTransferStatus::Failed("connection reset by peer".into()),
                1 => DccTransferStatus::Canceled,
                _ if i >= 4_995 => DccTransferStatus::Active,
                _ => DccTransferStatus::Done,
            };
            app.dcc.transfers.push(oxchat_core::dcc::DccTransfer {
                id: oxchat_core::ids::DccTransferId::new(i),
                peer: format!("bot{}", i % 20),
                session: app.sessions[0].id,
                filename: format!("Some.Show.S01E{i:04}.1080p.mkv"),
                path: format!("Some.Show.S01E{i:04}.1080p.mkv"),
                size: 1_200_000_000,
                received: if i >= 4_995 {
                    600_000_000
                } else {
                    1_200_000_000
                },
                status,
                direction: DccDirection::Receive,
                cmd_tx: None,
                cmd_rx: None,
                listener_stop: None,
                started_at: None,
                last_sample: None,
                rate: 2_500_000.0,
            });
        }
        report_table_frames("Transfers, 5,000 rows", |ui| app.ui_transfers_view(ui));
    }

    /// Must lay out headlessly without panicking for every `DccTransferStatus`
    /// variant, including a `size == 0` transfer (the div-by-zero guard on the
    /// progress fraction) and a pending offer above the list.
    #[test]
    fn transfers_view_renders_without_panic_for_every_status() {
        eframe::egui::__run_test_ui(|ui| {
            let mut app = IrcApp::for_test();
            let statuses = [
                DccTransferStatus::Waiting,
                DccTransferStatus::Connecting,
                DccTransferStatus::Active,
                DccTransferStatus::Done,
                DccTransferStatus::Canceled,
                DccTransferStatus::Failed("connection reset".into()),
            ];
            for (i, status) in statuses.into_iter().enumerate() {
                let (tx, rx) = std::sync::mpsc::channel();
                app.dcc.transfers.push(oxchat_core::dcc::DccTransfer {
                    id: oxchat_core::ids::DccTransferId::new(i as u64),
                    peer: "bob".into(),
                    session: app.sessions[0].id,
                    filename: format!("file{i}.bin"),
                    path: format!("file{i}.bin"),
                    size: if i == 0 { 0 } else { 1000 },
                    received: 200,
                    status,
                    direction: if i % 2 == 0 {
                        DccDirection::Receive
                    } else {
                        DccDirection::Send
                    },
                    cmd_tx: Some(tx),
                    cmd_rx: Some(rx),
                    listener_stop: None,
                    started_at: None,
                    last_sample: None,
                    rate: 12_345.0,
                });
            }
            app.dcc.pending_offers.push(oxchat_core::dcc::DccOffer {
                id: oxchat_core::ids::DccOfferId::new(0),
                session: app.sessions[0].id,
                peer: "carl".into(),
                kind: DccOfferKind::Send {
                    filename: "movie.mkv".into(),
                    size: 700_000_000,
                },
                ip: std::net::Ipv4Addr::LOCALHOST,
                port: 4321,
                token: None,
            });
            app.ui_transfers_view(ui);
        });
    }

    /// Every width-dependent slot in a row is derived by subtracting the columns
    /// to its right from the row's width, so a window narrow enough to drive
    /// those budgets negative would panic in `elided`/`Rect` construction if a
    /// `.max(0.0)` were ever dropped. 120px is narrower than the badge, remove
    /// button and a "Cancel" pill put together.
    #[test]
    fn transfers_view_survives_a_window_too_narrow_for_its_columns() {
        eframe::egui::__run_test_ui(|ui| {
            let mut app = IrcApp::for_test();
            let statuses = [
                DccTransferStatus::Active,
                DccTransferStatus::Done,
                DccTransferStatus::Failed(
                    "Could not connect: Connection refused (os error 61)".into(),
                ),
            ];
            for (i, status) in statuses.into_iter().enumerate() {
                let (tx, rx) = std::sync::mpsc::channel();
                app.dcc.transfers.push(oxchat_core::dcc::DccTransfer {
                    id: oxchat_core::ids::DccTransferId::new(i as u64),
                    peer: "render-farm-01".into(),
                    session: app.sessions[0].id,
                    filename: "a-really-quite-long-nightly-render-final.mkv".into(),
                    path: "nightly.mkv".into(),
                    size: 4_100_000_000,
                    received: 900_000_000,
                    status,
                    direction: DccDirection::Receive,
                    cmd_tx: Some(tx),
                    cmd_rx: Some(rx),
                    listener_stop: None,
                    started_at: None,
                    last_sample: None,
                    rate: 30_600_000.0,
                });
            }
            ui.set_max_width(120.0);
            app.ui_transfers_view(ui);
        });
    }

    /// A finished download named `filename`, for filling the Transfers view.
    fn done_transfer(app: &IrcApp, id: u64, filename: String) -> oxchat_core::dcc::DccTransfer {
        oxchat_core::dcc::DccTransfer {
            id: oxchat_core::ids::DccTransferId::new(id),
            peer: "bot".into(),
            session: app.sessions[0].id,
            path: filename.clone(),
            filename,
            size: 1000,
            received: 1000,
            status: DccTransferStatus::Done,
            direction: DccDirection::Receive,
            cmd_tx: None,
            cmd_rx: None,
            listener_stop: None,
            started_at: None,
            last_sample: None,
            rate: 0.0,
        }
    }

    /// The Transfers view paints only the rows in view, but still sizes the
    /// list for all of them: scrolling to the end reaches the last row.
    #[test]
    fn transfers_view_paints_only_rows_in_view_and_scrolls_to_the_last() {
        let mut app = IrcApp::for_test();
        for i in 0..1_000 {
            let t = done_transfer(&app, i, format!("file{i:04}.bin"));
            app.dcc.transfers.push(t);
        }
        let ctx = test_ctx();
        central_frame(&ctx, Vec::new(), |ui| app.ui_transfers_view(ui));
        let out = central_frame(&ctx, Vec::new(), |ui| app.ui_transfers_view(ui));
        let painted = all_painted(&out, ".bin");
        assert!(
            (4..30).contains(&painted.len()),
            "painted {} rows of 1,000",
            painted.len()
        );
        // newest first
        let shown = painted_lines(&out, ".bin");
        assert_eq!(shown[0].1, "file0999.bin");

        let over_list = eframe::egui::pos2(500.0, 350.0);
        for _ in 0..10 {
            central_frame(&ctx, wheel_at(over_list, -1.0e6), |ui| {
                app.ui_transfers_view(ui)
            });
        }
        let mut previous = Vec::new();
        for _ in 0..60 {
            let out = central_frame(&ctx, Vec::new(), |ui| app.ui_transfers_view(ui));
            let shown = painted_lines(&out, ".bin");
            if shown == previous {
                break;
            }
            previous = shown;
        }
        assert_eq!(
            previous.last().map(|(_, text)| text.as_str()),
            Some("file0000.bin"),
            "the end of the list is out of reach"
        );
    }

    /// "Clear finished" empties the list the same frame the list is drawn
    /// from it: it used to index the cleared list and crash.
    #[test]
    fn clear_finished_does_not_crash_the_list_it_clears() {
        let mut app = IrcApp::for_test();
        for i in 0..3 {
            let t = done_transfer(&app, i, format!("file{i}.bin"));
            app.dcc.transfers.push(t);
        }
        let ctx = test_ctx();
        let out = central_frame(&ctx, Vec::new(), |ui| app.ui_transfers_view(ui));
        let (button, _) = painted_text(&out, |t| t == "Clear finished").expect("the button");
        central_frame(&ctx, click_at(button.center()), |ui| {
            app.ui_transfers_view(ui)
        });
        assert!(app.dcc.transfers.is_empty(), "the click cleared the list");
        central_frame(&ctx, Vec::new(), |ui| app.ui_transfers_view(ui));
    }

    /// A failed download this session asked a bot for shows "Retry", and
    /// clicking it asks again, replacing the failed row; a failed plain DCC
    /// offer, which nothing can ask for again, shows none.
    #[test]
    fn retry_shows_only_on_a_retryable_download_and_asks_again() {
        let mut app = IrcApp::for_test();
        let failed = |id, peer: &str| {
            let mut t = done_transfer(&app, id, "Some.Movie.mkv".into());
            t.peer = peer.into();
            t.status = DccTransferStatus::Failed("connection reset".into());
            t
        };
        let (offer, xdcc) = (failed(0, "carol"), failed(1, "Bot-A"));
        app.dcc.transfers.push(offer);
        let ctx = test_ctx();
        let out = central_frame(&ctx, Vec::new(), |ui| app.ui_transfers_view(ui));
        assert!(painted_text(&out, |t| t == "Retry").is_none());

        app.xdcc_requests.push(oxchat_core::xdcc::Pack {
            server: app.sessions[0].server_key().into(),
            network: "net".into(),
            channel: "#chan".into(),
            bot: "Bot-A".into(),
            pack: 42,
            filename: "Some.Movie.mkv".into(),
            size: "1G".into(),
            size_bytes: 0,
            gets: 0,
            first_seen: 0,
            last_seen: 0,
        });
        app.dcc.transfers.push(xdcc);
        let out = central_frame(&ctx, Vec::new(), |ui| app.ui_transfers_view(ui));
        assert_eq!(all_painted(&out, "Retry").len(), 1, "one retryable row");
        let (button, _) = painted_text(&out, |t| t == "Retry").expect("the button");
        central_frame(&ctx, click_at(button.center()), |ui| {
            app.ui_transfers_view(ui)
        });
        let left: Vec<u64> = app.dcc.transfers.iter().map(|t| t.id.get()).collect();
        assert_eq!(left, [0], "the retried row gave way to the new request");
    }
}
