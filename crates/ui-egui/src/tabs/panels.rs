//! Shared layout primitives the tab bodies build from: the boxed header
//! strip and the virtualized transcript / nick-list panels.

use eframe::egui;
use oxchat_core::app::*;
use oxchat_core::config::TranscriptDensity;
use oxchat_core::format::RenderPrefs;
use oxchat_core::model::WhoisInfo;
use oxchat_core::transcript::rows::GroupOpts;
use oxchat_core::transcript::Transcript;

use crate::render::grouped::grouped_transcript_scroll;
use crate::render::transcript::*;
use crate::theme::{self};

use super::selectable_row_height;

pub trait TabPanels {
    #[allow(clippy::too_many_arguments)] // egui panel geometry + content, all independent
    fn channel_panel_virtual(
        ui: &mut egui::Ui,
        id_salt: &str,
        width: f32,
        height: f32,
        title: &str,
        stick_to_bottom: bool,
        rows: usize,
        row: impl FnMut(&mut egui::Ui, usize),
    ) -> egui::Rect;

    #[allow(clippy::too_many_arguments)] // egui panel geometry + content, all independent
    fn channel_panel_rows(
        ui: &mut egui::Ui,
        id_salt: &str,
        width: f32,
        height: f32,
        title: &str,
        stick_to_bottom: bool,
        transcript: &Transcript,
        bold_family: Option<&egui::FontFamily>,
        prefs: &RenderPrefs,
        group_opts: &GroupOpts,
        on_nick_click: impl FnMut(&str),
        on_nick_menu: impl FnMut(&mut egui::Ui, &str),
        on_channel_click: impl FnMut(&str),
        on_channel_menu: impl FnMut(&mut egui::Ui, &str),
    );

    #[allow(clippy::too_many_arguments)] // egui panel geometry + content, all independent
    fn channel_panel_with_header_rows(
        ui: &mut egui::Ui,
        id_salt: &str,
        width: f32,
        height: f32,
        stick_to_bottom: bool,
        header: impl FnOnce(&mut egui::Ui),
        transcript: &Transcript,
        bold_family: Option<&egui::FontFamily>,
        prefs: &RenderPrefs,
        group_opts: &GroupOpts,
        on_nick_click: impl FnMut(&str),
        on_nick_menu: impl FnMut(&mut egui::Ui, &str),
        on_channel_click: impl FnMut(&str),
        on_channel_menu: impl FnMut(&mut egui::Ui, &str),
    );

    fn channel_header(ui: &mut egui::Ui, header: impl FnOnce(&mut egui::Ui));

    #[allow(clippy::too_many_arguments)] // scroll geometry + content, all independent
    fn transcript_body(
        ui: &mut egui::Ui,
        id_salt: &str,
        transcript: &Transcript,
        bold_family: Option<&egui::FontFamily>,
        stick_to_bottom: bool,
        prefs: &RenderPrefs,
        group_opts: &GroupOpts,
        on_nick_click: impl FnMut(&str),
        on_nick_menu: impl FnMut(&mut egui::Ui, &str),
        on_channel_click: impl FnMut(&str),
        on_channel_menu: impl FnMut(&mut egui::Ui, &str),
    );
}

/// A clickable, sortable column header: the caption, plus a direction
/// marker when this column is the active sort. The marker is *painted*
/// ([`theme::arrow`]) rather than typed `▲`/`▼` — those aren't reliably
/// covered by the OS UI font behind `Proportional`
/// ([`crate::fonts::add_os_ui_font`]) or by egui's own bundled fallbacks, so
/// a typed arrow renders as a tofu box on at least one platform. The
/// caption and marker are laid out as plain, non-interactive widgets and
/// the whole cell is made clickable in one go, so clicking the marker
/// sorts just like clicking the word beside it.
///
/// `width`, if given, sizes the whole cell to it — for a fixed-width
/// monospace text table (the channel browser); `None` lets it size to
/// content, for a cell already width-constrained by its own column (an
/// `egui_extras::TableBuilder` header, as the XDCC Browser uses).
#[allow(clippy::too_many_arguments)] // one argument per independent axis of a sortable header cell
pub fn sort_header<S: PartialEq>(
    ui: &mut egui::Ui,
    pal: theme::Palette,
    text: &str,
    monospace: bool,
    sort: S,
    current: &S,
    asc: bool,
    width: Option<f32>,
) -> bool {
    let mut label = egui::RichText::new(text);
    label = if monospace {
        label.monospace()
    } else {
        label.strong()
    };
    let content = |ui: &mut egui::Ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.label(label);
            if *current == sort {
                theme::arrow(ui, !asc, pal.text_muted);
            }
        })
        .response
    };
    let resp = match width {
        Some(w) => {
            // `allocate_ui_with_layout` only keeps the space its contents
            // use: without the minimum the cell shrank to its caption and
            // every column after it slid left of the rows below
            ui.allocate_ui_with_layout(
                egui::vec2(w, 18.0),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    ui.set_min_width(w);
                    content(ui)
                },
            )
            .inner
        }
        None => content(ui),
    };
    ui.interact(resp.rect, resp.id.with(text), egui::Sense::click())
        .clicked()
}

impl TabPanels for IrcApp {
    /// Like a plain scrolling panel but virtualized: `row` is called only for
    /// the rows actually visible in the viewport, so per-frame cost stays
    /// bounded however long the list grows.
    ///
    /// This is the same technique [`transcript_scroll`] uses, and it needs the
    /// same thing from callers: every row must be exactly one
    /// `selectable_label` tall, since `show_rows` computes the visible range
    /// from a fixed pitch rather than by laying rows out (see
    /// [`selectable_row_height`]).
    fn channel_panel_virtual(
        ui: &mut egui::Ui,
        id_salt: &str,
        width: f32,
        height: f32,
        title: &str,
        stick_to_bottom: bool,
        rows: usize,
        mut row: impl FnMut(&mut egui::Ui, usize),
    ) -> egui::Rect {
        // `allocate_ui_with_layout` only reserves the space its contents end
        // up using, which would collapse a short list to its rows instead of
        // reaching the input bar. Reserve this panel's rectangle first, then
        // give its scroll area the exact height left below the header.
        let (rect, _) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
            |ui| {
                Self::channel_header(ui, |ui| {
                    ui.strong(title);
                });
                let scroll_height = ui.available_height().max(0.0);
                let row_height = selectable_row_height(ui);
                let mut scroll = egui::ScrollArea::vertical()
                    .id_salt(id_salt)
                    .auto_shrink([false, false])
                    .max_height(scroll_height)
                    .min_scrolled_height(scroll_height);
                if stick_to_bottom {
                    scroll = scroll.stick_to_bottom(true);
                }
                scroll.show_rows(ui, row_height, rows, |ui, range| {
                    for i in range {
                        row(ui, i);
                    }
                });
            },
        );
        rect
    }

    /// Like [`channel_panel`] but for a transcript: renders `lines` as a
    /// virtualized [`transcript_scroll`] instead of taking an arbitrary
    /// content closure.
    fn channel_panel_rows(
        ui: &mut egui::Ui,
        id_salt: &str,
        width: f32,
        height: f32,
        title: &str,
        stick_to_bottom: bool,
        transcript: &Transcript,
        bold_family: Option<&egui::FontFamily>,
        prefs: &RenderPrefs,
        group_opts: &GroupOpts,
        on_nick_click: impl FnMut(&str),
        on_nick_menu: impl FnMut(&mut egui::Ui, &str),
        on_channel_click: impl FnMut(&str),
        on_channel_menu: impl FnMut(&mut egui::Ui, &str),
    ) {
        Self::channel_panel_with_header_rows(
            ui,
            id_salt,
            width,
            height,
            stick_to_bottom,
            |ui| {
                ui.strong(title);
            },
            transcript,
            bold_family,
            prefs,
            group_opts,
            on_nick_click,
            on_nick_menu,
            on_channel_click,
            on_channel_menu,
        );
    }

    /// Like [`channel_panel_with_header`] but for a transcript: renders it
    /// as a virtualized [`transcript_scroll`] (Classic density) or
    /// [`grouped_transcript_scroll`] (Modern — the default), chosen by
    /// `group_opts.density`. Both are fully virtualized and share this same
    /// panel/header shell; which one runs is the only difference, so a
    /// Classic transcript's rendering is untouched by Modern's existence.
    fn channel_panel_with_header_rows(
        ui: &mut egui::Ui,
        id_salt: &str,
        width: f32,
        height: f32,
        stick_to_bottom: bool,
        header: impl FnOnce(&mut egui::Ui),
        transcript: &Transcript,
        bold_family: Option<&egui::FontFamily>,
        prefs: &RenderPrefs,
        group_opts: &GroupOpts,
        on_nick_click: impl FnMut(&str),
        on_nick_menu: impl FnMut(&mut egui::Ui, &str),
        on_channel_click: impl FnMut(&str),
        on_channel_menu: impl FnMut(&mut egui::Ui, &str),
    ) {
        ui.allocate_ui_with_layout(
            egui::vec2(width, height),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                Self::channel_header(ui, header);
                Self::transcript_body(
                    ui,
                    id_salt,
                    transcript,
                    bold_family,
                    stick_to_bottom,
                    prefs,
                    group_opts,
                    on_nick_click,
                    on_nick_menu,
                    on_channel_click,
                    on_channel_menu,
                );
            },
        );
    }

    /// The rounded [`theme::header_box`] strip alone: a boxed title/topic
    /// bar sized to whatever width the caller's `ui` currently has (e.g. one
    /// column of [`channel_panel_with_header`]'s split, or the whole nick
    /// list column via [`channel_panel`]).
    fn channel_header(ui: &mut egui::Ui, header: impl FnOnce(&mut egui::Ui)) {
        theme::header_box(ui).show(ui, |ui| {
            // `Frame` sizes itself to its content by default (see
            // `theme::card`'s callers, which do the same) — without this the
            // box would shrink-wrap to the header text instead of filling
            // whatever width the caller gave it.
            ui.set_min_width(ui.available_width());
            // A horizontal layout doesn't wrap, so a long channel name or
            // "Users (n)" in a narrow column would otherwise widen the box
            // past its column and push the nick list off the window.
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
            ui.horizontal(header);
        });
        ui.add_space(4.0);
    }

    /// A transcript, virtualized, as [`transcript_scroll`] (Classic
    /// density) or [`grouped_transcript_scroll`] (Modern — the default),
    /// chosen by `group_opts.density`. Both are fully virtualized; which
    /// one runs is the only difference, so a Classic transcript's
    /// rendering is untouched by Modern's existence. Shared by
    /// [`channel_panel_with_header_rows`] (a channel/DM tab, boxed inside
    /// its own header) and the server log (no box — it fills the tab
    /// below whatever else is showing above it), so this branch exists in
    /// exactly one place regardless of how many views need it.
    fn transcript_body(
        ui: &mut egui::Ui,
        id_salt: &str,
        transcript: &Transcript,
        bold_family: Option<&egui::FontFamily>,
        stick_to_bottom: bool,
        prefs: &RenderPrefs,
        group_opts: &GroupOpts,
        on_nick_click: impl FnMut(&str),
        on_nick_menu: impl FnMut(&mut egui::Ui, &str),
        on_channel_click: impl FnMut(&str),
        on_channel_menu: impl FnMut(&mut egui::Ui, &str),
    ) {
        if group_opts.density == TranscriptDensity::Classic {
            transcript_scroll(
                ui,
                id_salt,
                transcript,
                bold_family,
                stick_to_bottom,
                prefs,
                on_nick_click,
                on_nick_menu,
                on_channel_click,
                on_channel_menu,
            );
        } else {
            grouped_transcript_scroll(
                ui,
                id_salt,
                transcript,
                bold_family,
                stick_to_bottom,
                prefs,
                group_opts,
                on_nick_click,
                on_nick_menu,
                on_channel_click,
                on_channel_menu,
            );
        }
    }
}

/// A dismissible titled section: [`dismiss_header`]
/// (a bold title + "×" button) above a bounded, vertically scrolling
/// area — the MOTD panel's; the WHO result table and a channel's mask
/// lists use [`dismissible_table`]. Returns whether "×" was
/// clicked, so callers decide what "dismiss" means for their own data.
/// `whois_info_panel` doesn't go through this — its content isn't bounded
/// or scrolling — but shares the same header via `dismiss_header` directly.
pub fn dismissible_section(
    ui: &mut egui::Ui,
    title: impl Into<egui::RichText>,
    id_salt: impl egui::AsIdSalt,
    max_height: f32,
    content: impl FnOnce(&mut egui::Ui),
) -> bool {
    let dismiss = dismiss_header(ui, title);
    egui::ScrollArea::vertical()
        .id_salt(id_salt)
        .auto_shrink([false, false])
        .max_height(max_height)
        .show(ui, content);
    ui.separator();
    dismiss
}

/// A [`dismissible_table`] column that starts `initial` wide and can be
/// dragged down to `at_least`, clipping what doesn't fit.
pub fn table_column(initial: f32, at_least: f32) -> egui_extras::Column {
    egui_extras::Column::initial(initial)
        .at_least(at_least)
        .resizable(true)
        .clip(true)
}

/// [`dismissible_section`] for a table of `rows` single-line rows: a header
/// of `columns` titles over a body that builds only the rows in view. The
/// WHO result and a channel's mask lists drew every row through a `Grid`
/// on every frame, and a `/who *` on a large network is thousands of rows.
/// `row` fills row `index`, one `col` per column; cell text should
/// `truncate()`, since a row can't grow to fit it.
pub fn dismissible_table(
    ui: &mut egui::Ui,
    title: impl Into<egui::RichText>,
    id_salt: impl egui::AsIdSalt,
    max_height: f32,
    columns: &[(&str, egui_extras::Column)],
    rows: usize,
    mut row: impl FnMut(usize, &mut egui_extras::TableRow<'_, '_>),
) -> bool {
    let dismiss = dismiss_header(ui, title);
    let header_h = ui.text_style_height(&egui::TextStyle::Body);
    // cells are Body labels or Monospace ones
    let row_h = header_h.max(ui.text_style_height(&egui::TextStyle::Monospace));
    let mut table = egui_extras::TableBuilder::new(ui)
        .id_salt(id_salt)
        .striped(true)
        .auto_shrink([false, false])
        // the header sits above the scrolled body, not inside it as the
        // Grid's did: keep the whole section `max_height` tall
        .max_scroll_height((max_height - header_h).max(row_h))
        .cell_layout(egui::Layout::left_to_right(egui::Align::Center));
    for &(_, column) in columns {
        table = table.column(column);
    }
    table
        .header(header_h, |mut header| {
            for &(name, _) in columns {
                header.col(|ui| {
                    ui.strong(name);
                });
            }
        })
        .body(|body| {
            body.rows(row_h, rows, |mut r| row(r.index(), &mut r));
        });
    ui.separator();
    dismiss
}

/// A bold title with a trailing "×" (dismiss) button — the common header
/// row of every dismissible section (the MOTD panel, WHOIS/WHOWAS, the WHO
/// result table, a channel's mask lists). Returns whether "×" was clicked,
/// so callers decide what "dismiss" means for their own data.
pub fn dismiss_header(ui: &mut egui::Ui, title: impl Into<egui::RichText>) -> bool {
    let mut dismiss = false;
    ui.horizontal(|ui| {
        ui.strong(title);
        if ui.small_button("×").on_hover_text("Dismiss").clicked() {
            dismiss = true;
        }
    });
    dismiss
}
/// Render one WHOIS/WHOWAS info block (nick, user@host, realname, …).
/// Returns true when the user dismissed it.
pub fn whois_info_panel(
    ui: &mut egui::Ui,
    title: &str,
    w: &WhoisInfo,
    bold_family: Option<&egui::FontFamily>,
) -> bool {
    let dismiss = dismiss_header(ui, format!("{title}: {}", w.nick));
    ui.horizontal(|ui| {
        ui.label(format!("{}!{}@{}", w.nick, w.user, w.host));
    });
    if !w.realname.is_empty() {
        let mut job = egui::text::LayoutJob::default();
        let font_id = egui::TextStyle::Body.resolve(ui.style());
        let dark = ui.visuals().dark_mode;
        let base = ui.visuals().text_color();
        job_seg(&mut job, "Real name: ", &font_id, base, false);
        append_mirc_formatted(
            &mut job,
            &w.realname,
            &font_id,
            bold_family,
            base,
            dark,
            false,
        );
        ui.label(job);
    }
    if !w.channels.is_empty() {
        ui.label(format!("Channels: {}", w.channels));
    }
    if !w.server.is_empty() {
        ui.label(format!(
            "Server: {}{}",
            w.server,
            if w.server_info.is_empty() {
                String::new()
            } else {
                format!(" ({})", w.server_info)
            }
        ));
    }
    if let Some(idle) = w.idle_secs {
        ui.label(format!("Idle: {idle} seconds"));
    }
    if let Some(away) = &w.away {
        ui.label(format!("Away: {away}"));
    }
    if w.operator {
        ui.label("IRC operator: yes");
    }
    dismiss
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scroll_area_max_height_leaves_room_for_following_widgets() {
        use std::cell::Cell;
        let cursor_top = Cell::new(f32::NAN);
        eframe::egui::__run_test_ui(|ui| {
            ui.set_min_height(600.0);
            eframe::egui::ScrollArea::vertical()
                .id_salt("regression_scroll")
                .auto_shrink([false, true])
                .max_height(100.0)
                .show(ui, |ui| {
                    ui.label("one row");
                });
            cursor_top.set(ui.cursor().top());
        });
        let top = cursor_top.get();
        assert!(
            top < 300.0,
            "widget after a max_height(100) scroll area landed at y={top} \
         (the scroll area swallowed the panel height)"
        );
    }

    #[test]
    fn virtual_user_panel_reserves_its_full_requested_height() {
        use std::cell::Cell;

        const HEIGHT: f32 = 280.0;
        for rows in [0, 1, 200] {
            let panel_height = Cell::new(f32::NAN);
            eframe::egui::__run_test_ui(|ui| {
                let rect = IrcApp::channel_panel_virtual(
                    ui,
                    "users_height_regression",
                    160.0,
                    HEIGHT,
                    "Users",
                    false,
                    rows,
                    |ui, row| {
                        let _ = crate::theme::selectable(ui, false, format!("nick_{row}"));
                    },
                );
                panel_height.set(rect.height());
            });
            assert!(
                (panel_height.get() - HEIGHT).abs() < 0.5,
                "{rows} rows reserved {}px instead of the requested {HEIGHT}px",
                panel_height.get()
            );
        }
    }

    /// The outer rect `channel_panel_virtual` reserves was already correct even
    /// while a double-counted pitch left its *content* short of the bottom,
    /// which is why that bug was invisible to the test above. `show_rows`
    /// renders one extra row past what the viewport strictly needs, so with
    /// more rows than fit on screen, the last row drawn must reach AT or PAST
    /// the panel's bottom edge whenever the pitch matches the rows' real
    /// height — a double-counted pitch makes it believe fewer rows are needed
    /// and draws too few. Asserts the sign of the gap, not its magnitude, since
    /// the double-count's size depends on font metrics headless tests don't
    /// reproduce exactly.
    #[test]
    fn virtual_user_panel_rows_fill_to_the_bottom_when_overflowing() {
        use std::cell::Cell;

        const HEIGHT: f32 = 280.0;
        let last_bottom = Cell::new(f32::NEG_INFINITY);
        let rect_bottom = Cell::new(f32::NAN);
        eframe::egui::__run_test_ui(|ui| {
            crate::theme::apply(
                ui.ctx(),
                crate::theme::Variant::Dark,
                crate::theme::AccentMode::Brand,
                13.0,
                12.0,
            );
            ui.style_mut().spacing = ui.ctx().global_style().spacing.clone();
            let rect = IrcApp::channel_panel_virtual(
                ui,
                "users_fill_regression",
                160.0,
                HEIGHT,
                "Users",
                false,
                200,
                |ui, row| {
                    let resp = crate::theme::selectable(ui, false, format!("nick_{row}"));
                    if resp.rect.bottom() > last_bottom.get() {
                        last_bottom.set(resp.rect.bottom());
                    }
                },
            );
            rect_bottom.set(rect.bottom());
        });
        let gap = rect_bottom.get() - last_bottom.get();
        assert!(
            gap < 1.0,
            "last drawn row ended {gap}px short of the panel's bottom edge — \
         content fell short of the viewport it was sized to fill",
        );
    }
}
