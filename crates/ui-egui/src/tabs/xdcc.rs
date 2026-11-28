//! The XDCC Browser: a sortable, filterable table of every pack seen
//! across joined channels.

use eframe::egui;
use oxchat_core::app::IrcApp;
use oxchat_core::transcript::now_secs;
use oxchat_core::xdcc::{compute_view, humanize_age, PackSort};

use crate::theme::{self, StatusGlyph};

/// How often the store's own changes (a re-announced pack's download count
/// or last-seen time, a new pack) may recompute the Browser's rows.
const XDCC_REFRESH: std::time::Duration = std::time::Duration::from_millis(500);

pub trait XdccTab {
    fn ui_xdcc_browser_view(&mut self, ui: &mut egui::Ui, view: &mut crate::view::XdccView);
}

impl XdccTab for IrcApp {
    /// The XDCC Browser: a sortable/filterable table of every pack seen
    /// across every joined channel (`self.xdcc`, populated live as
    /// `ServerSession::route_line` feeds channel traffic to
    /// `PackStore::observe`). Browse-only — clicking a row does nothing
    /// yet; the payoff (requesting a pack) is a follow-up.
    fn ui_xdcc_browser_view(&mut self, ui: &mut egui::Ui, view: &mut crate::view::XdccView) {
        let pal = theme::pal(ui);

        // Recompute the filtered + sorted view only when the filter, the
        // network selection, the sort, or the store itself (`revision`)
        // has changed — never every frame. Same idea as
        // `Channel::sorted_users_cache`/`_gen` for the nick list.
        // Compared field by field rather than by building a tuple: the tuple
        // cloned the filter string and the network name every frame purely to
        // throw them away on the (overwhelmingly common) cache hit.
        let revision = self.xdcc.view_revision(view.sort);
        let gen = &view.gen;
        let chosen = gen.1 != view.filter
            || gen.2 != view.network
            || gen.3 != view.sort
            || gen.4 != view.asc;
        // Eviction moved packs around, so `rows` can't be drawn from.
        let moved = view.evictions != self.xdcc.eviction_revision;
        // A bot re-announcing its catalogue moves `revision` on nearly
        // every frame under the default last-seen sort, and a 200,000-pack
        // recompute costs milliseconds: that alone waits its turn.
        let stale =
            chosen || moved || (gen.0 != revision && view.refresh.ready(ui.ctx(), XDCC_REFRESH));
        if stale {
            view.rows = compute_view(
                &self.xdcc.packs,
                &view.filter,
                view.network.as_deref(),
                view.sort,
                view.asc,
            );
            view.gen = (
                revision,
                view.filter.clone(),
                view.network.clone(),
                view.sort,
                view.asc,
            );
            view.evictions = self.xdcc.eviction_revision;
            view.refresh.mark();
        }

        // The dropdown reads `self.xdcc` while it draws, so the selection it
        // makes is collected here and applied after the borrow ends.
        let mut picked_network: Option<Option<String>> = None;
        theme::header_box(ui).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            // Sizing this band isn't enough on its own: `ComboBox` wraps
            // itself in a sub-band exactly `interact_size.y` tall and
            // centers *that* in the row, so its button frame (often taller
            // than the sub-band) hangs off the bottom instead of centering
            // in the full row. `TextEdit` ignores `interact_size` entirely
            // and sizes to its text plus a 2px margin. Fix: size the band to
            // whichever of the two is taller and raise `interact_size.y` to
            // match for this row only, so the combo's sub-band *is* the
            // band and the filter box is grown to match (`min_size`, with
            // its text re-centered since `TextEdit` draws from its top
            // edge). Rounded up so the band lands on whole pixels.
            let icon_w = ui.spacing().icon_width;
            let pad_y = ui.spacing().button_padding.y;
            let min_h = ui.spacing().interact_size.y;
            let combo_h = ui.text_style_height(&egui::TextStyle::Button).max(icon_w) + 2.0 * pad_y;
            let text_edit_h = ui.text_style_height(&egui::TextStyle::Body) + 4.0;
            let row_h = combo_h.max(text_edit_h).max(min_h).ceil();
            ui.spacing_mut().interact_size.y = row_h;
            egui::Sides::new().height(row_h).show(
                ui,
                |ui| {
                    ui.strong("XDCC Browser");
                    // A vertical rule: `separator` follows the layout it is
                    // in, so inside this row it draws the divider between
                    // the title and the filter controls (same as the server
                    // header strip).
                    ui.separator();
                    ui.label("Filter:");
                    ui.add(
                        egui::TextEdit::singleline(&mut view.filter)
                            .desired_width(220.0)
                            .min_size(egui::vec2(0.0, row_h))
                            .align(egui::Align2::LEFT_CENTER)
                            .hint_text("filename, bot, channel…"),
                    );
                    let current = view
                        .network
                        .clone()
                        .unwrap_or_else(|| "All networks".to_string());
                    egui::ComboBox::from_id_salt("xdcc_network_filter")
                        .selected_text(current)
                        .show_ui(ui, |ui| {
                            if crate::theme::selectable(ui, view.network.is_none(), "All networks")
                                .clicked()
                            {
                                picked_network = Some(None);
                            }
                            // `networks()` is maintained as packs arrive, so
                            // the dropdown costs nothing per frame — deriving
                            // it here meant one string clone per pack, every
                            // frame.
                            for n in self.xdcc.networks() {
                                let selected = view.network.as_deref() == Some(&**n);
                                if crate::theme::selectable(ui, selected, &**n).clicked() {
                                    picked_network = Some(Some(n.to_string()));
                                }
                            }
                        });
                },
                |ui| {
                    ui.label(
                        egui::RichText::new(format!(
                            "{} / {} packs",
                            view.rows.len(),
                            self.xdcc.packs.len()
                        ))
                        .color(pal.text_muted),
                    );
                },
            );
        });
        ui.add_space(4.0);
        if let Some(n) = picked_network {
            view.network = n;
        }

        if self.xdcc.packs.is_empty() {
            // No list to scroll: center the empty state, same as
            // `ui_transfers_view`'s "No transfers yet."
            ui.centered_and_justified(|ui| {
                ui.label(
                    egui::RichText::new(
                        "No XDCC packs seen yet — join an XDCC channel and packs will appear here.",
                    )
                    .color(pal.text_muted),
                );
            });
            return;
        }

        ui.label(
            egui::RichText::new("Double-click a pack, or right-click for Download, to request it.")
                .small()
                .color(pal.text_muted),
        );

        // Resizable, virtualized table: `Column::resizable(true)` gives
        // every header a drag handle on its trailing edge; `body.rows`
        // only builds the rows actually visible in the viewport, so
        // per-frame cost stays bounded no matter how large the store
        // grows (the same reason `render::transcript::transcript_scroll`
        // uses `show_rows` for long scrollback).
        use egui_extras::{Column, TableBuilder};

        let mut sort_clicked: Option<PackSort> = None;
        let mut requested: Option<usize> = None;
        let now = now_secs() as u64;
        // the cells are plain `Label`s, drawn in the Body style at the UI
        // font size (13–24): measuring anything else clips them
        let row_height = ui.text_style_height(&egui::TextStyle::Body);

        // Settings > Files "Keep a record of downloaded files": only then
        // does `self.dcc.download_history` hold anything to check against
        // (`DownloadHistoryStore::load` skips reading the file entirely
        // when the setting is off), so the column that surfaces it is
        // likewise only worth showing while it's on.
        let show_downloaded_col = self.dcc.track_downloads;

        // One click target per header: `super::sort_header` paints the
        // active column's direction marker rather than typing `▲`/`▼` —
        // those aren't covered by the OS UI font behind `Proportional` nor
        // by egui's own bundled fallbacks, so they came out as tofu boxes.
        let header_cell =
            |ui: &mut egui::Ui, sort: PackSort, text: &str, current: PackSort, asc: bool| {
                super::sort_header(ui, pal, text, false, sort, &current, asc, None)
            };

        let mut table = TableBuilder::new(ui)
            .striped(true)
            .sense(egui::Sense::click())
            // `TableBuilder` otherwise inherits the surrounding `ui`'s
            // top-down, left-aligned layout, which places cell content
            // flush against the row's top instead of centered.
            // `left_to_right(Center)` is the one layout direction egui
            // actually centers on the cross axis.
            .cell_layout(egui::Layout::left_to_right(egui::Align::Center));
        if show_downloaded_col {
            // Narrow, fixed: it holds nothing but a centered glyph, so
            // there's no content that would ever need a drag handle.
            table = table.column(Column::initial(24.0).at_least(24.0).resizable(false));
        }
        table = table
            .column(
                Column::initial(340.0)
                    .at_least(120.0)
                    .resizable(true)
                    .clip(true),
            )
            .column(Column::initial(70.0).at_least(50.0).resizable(true))
            .column(Column::initial(70.0).at_least(50.0).resizable(true))
            .column(Column::initial(50.0).at_least(40.0).resizable(true))
            .column(Column::initial(80.0).at_least(50.0).resizable(true))
            .column(Column::initial(110.0).at_least(60.0).resizable(true))
            .column(
                Column::initial(110.0)
                    .at_least(60.0)
                    .resizable(true)
                    .clip(true),
            )
            .column(
                Column::initial(130.0)
                    .at_least(60.0)
                    .resizable(true)
                    .clip(true),
            )
            .column(
                Column::initial(130.0)
                    .at_least(60.0)
                    .resizable(true)
                    .clip(true),
            );

        table
            .header(20.0, |mut header| {
                if show_downloaded_col {
                    // No caption: the column is self-explanatory once a
                    // checkmark shows up in it, and there's no sort order
                    // ("already downloaded" isn't a `PackSort` variant) to
                    // hang a header label on.
                    header.col(|_ui| {});
                }
                header.col(|ui| {
                    if header_cell(ui, PackSort::Filename, "Filename", view.sort, view.asc) {
                        sort_clicked = Some(PackSort::Filename);
                    }
                });
                header.col(|ui| {
                    if header_cell(ui, PackSort::Pack, "Pack#", view.sort, view.asc) {
                        sort_clicked = Some(PackSort::Pack);
                    }
                });
                header.col(|ui| {
                    if header_cell(ui, PackSort::Size, "Size", view.sort, view.asc) {
                        sort_clicked = Some(PackSort::Size);
                    }
                });
                header.col(|ui| {
                    if header_cell(ui, PackSort::Gets, "DLs", view.sort, view.asc) {
                        sort_clicked = Some(PackSort::Gets);
                    }
                });
                header.col(|ui| {
                    if header_cell(ui, PackSort::Age, "Age", view.sort, view.asc) {
                        sort_clicked = Some(PackSort::Age);
                    }
                });
                header.col(|ui| {
                    if header_cell(ui, PackSort::LastSeen, "Last Seen", view.sort, view.asc) {
                        sort_clicked = Some(PackSort::LastSeen);
                    }
                });
                header.col(|ui| {
                    if header_cell(ui, PackSort::Server, "Server", view.sort, view.asc) {
                        sort_clicked = Some(PackSort::Server);
                    }
                });
                header.col(|ui| {
                    if header_cell(ui, PackSort::Channel, "Channel", view.sort, view.asc) {
                        sort_clicked = Some(PackSort::Channel);
                    }
                });
                header.col(|ui| {
                    if header_cell(ui, PackSort::Bot, "Bot", view.sort, view.asc) {
                        sort_clicked = Some(PackSort::Bot);
                    }
                });
            })
            .body(|body| {
                body.rows(row_height, view.rows.len(), |mut row| {
                    let idx = view.rows[row.index()];
                    let p = &self.xdcc.packs[idx];
                    let is_selected = view.selected.as_ref().is_some_and(|(server, bot, pack)| {
                        *server == p.server && *bot == p.bot && *pack == p.pack
                    });
                    row.set_selected(is_selected);
                    if show_downloaded_col {
                        let downloaded = self.dcc.download_history.contains(&p.filename);
                        row.col(|ui| {
                            if downloaded {
                                let size = row_height.min(16.0);
                                let (rect, resp) = ui.allocate_exact_size(
                                    egui::vec2(size, size),
                                    egui::Sense::hover(),
                                );
                                theme::paint_status_glyph(
                                    ui.painter(),
                                    StatusGlyph::Check,
                                    rect,
                                    pal.success,
                                );
                                resp.on_hover_text("Already downloaded");
                            }
                        });
                    }
                    // Plain, non-selectable labels: they only sense hover
                    // (for the elided-text tooltip), so the table's own
                    // click sense owns the whole row — no text selection
                    // dragging across rows, and the gaps between cells
                    // respond too.
                    let cell = |ui: &mut egui::Ui, text: &str| {
                        ui.add(egui::Label::new(text).selectable(false).truncate());
                    };
                    row.col(|ui| {
                        cell(ui, &p.filename);
                    });
                    row.col(|ui| {
                        cell(ui, &format!("#{}", p.pack));
                    });
                    row.col(|ui| {
                        cell(ui, p.size.trim());
                    });
                    row.col(|ui| {
                        cell(ui, &format!("{}x", p.gets));
                    });
                    row.col(|ui| {
                        cell(ui, &humanize_age(now.saturating_sub(p.first_seen)));
                    });
                    row.col(|ui| {
                        cell(
                            ui,
                            &format!("{} ago", humanize_age(now.saturating_sub(p.last_seen))),
                        );
                    });
                    row.col(|ui| {
                        cell(ui, &p.network);
                    });
                    row.col(|ui| {
                        cell(ui, &p.channel);
                    });
                    row.col(|ui| {
                        cell(ui, &p.bot);
                    });
                    let resp = row.response();
                    // Deferred: the context menu's "Download" button can't
                    // call `request_xdcc_pack` directly (`self` is borrowed
                    // for the whole render), so it records the wish and
                    // `requested` picks it up below.
                    let mut download_clicked = false;
                    resp.context_menu(|ui| {
                        if ui.button("Download").clicked() {
                            download_clicked = true;
                        }
                    });
                    // right-clicking selects too, so the row the menu acts
                    // on is the highlighted one
                    if resp.clicked() || resp.secondary_clicked() {
                        view.selected = Some((p.server.clone(), p.bot.clone(), p.pack));
                    }
                    if resp.double_clicked() || download_clicked {
                        requested = Some(idx);
                    }
                });
            });

        if let Some(sort) = sort_clicked {
            if view.sort == sort {
                view.asc = !view.asc;
            } else {
                view.sort = sort;
                // Text columns default ascending (A→Z reads naturally);
                // numeric/time columns default descending (biggest/newest
                // first — the more useful order for size and recency).
                view.asc = matches!(
                    sort,
                    PackSort::Filename | PackSort::Server | PackSort::Channel | PackSort::Bot
                );
            }
        }
        if let Some(idx) = requested {
            self.request_xdcc_pack(idx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::*;

    /// Render one frame of the XDCC Browser in a `CentralPanel` spanning the
    /// whole test viewport, replaying `events`. Same previous-frame hit-testing
    /// caveat as `sidebar_frame`.
    fn xdcc_browser_frame(
        app: &mut IrcApp,
        view: &mut crate::view::XdccView,
        ctx: &eframe::egui::Context,
        events: Vec<eframe::egui::Event>,
    ) -> eframe::egui::FullOutput {
        ctx.test_frame(
            eframe::egui::RawInput {
                events,
                ..screen_input(800.0, 600.0)
            },
            |ui| {
                eframe::egui::CentralPanel::default().show(ui, |ui| {
                    app.ui_xdcc_browser_view(ui, view);
                });
            },
        )
    }

    #[test]
    #[ignore = "offline headless frame workload; run in release mode"]
    fn performance_xdcc_browser_frames() {
        use std::time::Instant;
        let mut app = IrcApp::for_test();
        let announce = |app: &mut IrcApp, i: u32, gets: u32, now: u64| {
            let bot = format!("bot{}", i % 100);
            app.xdcc.sources.insert(("srv".into(), "#chan".into()));
            app.xdcc.observe_at(
                "srv",
                "Net",
                "#chan",
                &bot,
                &format!("#{} {gets}x [1.2G] Some.Show.S01E{i:06}.1080p.mkv", i / 100),
                now,
            );
        };
        for i in 0..200_000 {
            announce(&mut app, i, 0, 1_000_000);
        }
        assert_eq!(app.xdcc.packs.len(), 200_000);
        let ctx = test_ctx();
        let mut view = crate::view::XdccView::default();
        let mut samples = Vec::new();
        for frame in 0..320u32 {
            // a bot re-announcing: 50 packs a frame, each a second later
            for k in 0..50 {
                announce(
                    &mut app,
                    (frame * 50 + k) * 37 % 200_000,
                    1,
                    1_000_001 + frame as u64,
                );
            }
            let start = Instant::now();
            xdcc_browser_frame(&mut app, &mut view, &ctx, Vec::new());
            if frame >= 20 {
                samples.push(start.elapsed());
            }
        }
        samples.sort();
        eprintln!(
        "XDCC Browser, 200,000 packs, 50 re-announcements a frame: headless CPU frame p50 {:?}, p95 {:?}, p99 {:?}, max {:?}",
        samples[samples.len() / 2],
        samples[samples.len() * 95 / 100],
        samples[samples.len() * 99 / 100],
        samples[samples.len() - 1]
    );
    }

    #[test]
    fn xdcc_browser_view_renders_without_panic_when_empty() {
        eframe::egui::__run_test_ui(|ui| {
            let mut app = IrcApp::for_test();
            let mut view = crate::view::XdccView::default();
            app.ui_xdcc_browser_view(ui, &mut view);
        });
    }

    /// The "already downloaded" checkmark column only appears while
    /// `dcc.track_downloads` is on, and must not panic with a filename that
    /// matches the download history or one that doesn't.
    #[test]
    fn xdcc_browser_view_renders_downloaded_column_without_panic() {
        eframe::egui::__run_test_ui(|ui| {
            let mut app = IrcApp::for_test();
            app.xdcc.packs.push(oxchat_core::xdcc::Pack {
                server: "irc.abjects.net:6697".into(),
                network: "abjects".into(),
                channel: "#beast-xdcc".into(),
                bot: "BEAST-X-GSTAR".into(),
                pack: 1,
                filename: "Some.Show.S01E01.mkv".into(),
                size: "4.2G".into(),
                size_bytes: oxchat_core::xdcc::parse_size_bytes("4.2G").unwrap(),
                gets: 1,
                first_seen: 0,
                last_seen: 0,
            });
            let mut view = crate::view::XdccView::default();

            // Off: no download history has been recorded, and the column is
            // hidden regardless.
            app.ui_xdcc_browser_view(ui, &mut view);

            // On, no match yet: the column appears but nothing in it checks.
            app.dcc.track_downloads = true;
            app.ui_xdcc_browser_view(ui, &mut view);

            // On, matching record: the checkmark itself gets painted.
            app.dcc.download_history.record(
                "Some.Show.S01E01.mkv".into(),
                4_200_000_000,
                "BEAST-X-GSTAR".into(),
                "/tmp/Some.Show.S01E01.mkv".into(),
            );
            app.ui_xdcc_browser_view(ui, &mut view);
        });
    }

    #[test]
    fn xdcc_browser_view_renders_without_panic_when_populated() {
        eframe::egui::__run_test_ui(|ui| {
            let mut app = IrcApp::for_test();
            for i in 0..3u32 {
                app.xdcc.packs.push(oxchat_core::xdcc::Pack {
                    server: "irc.abjects.net:6697".into(),
                    network: "abjects".into(),
                    channel: "#beast-xdcc".into(),
                    bot: "BEAST-X-GSTAR".into(),
                    pack: i,
                    filename: format!("Some.Show.S0{i}E01.mkv"),
                    size: "4.2G".into(),
                    size_bytes: oxchat_core::xdcc::parse_size_bytes("4.2G").unwrap(),
                    gets: i,
                    first_seen: 0,
                    last_seen: i as u64,
                });
            }
            let mut view = crate::view::XdccView::default();
            app.ui_xdcc_browser_view(ui, &mut view);
            // Every column sort and the network filter must never panic.
            for sort in [
                oxchat_core::xdcc::PackSort::Filename,
                oxchat_core::xdcc::PackSort::Pack,
                oxchat_core::xdcc::PackSort::Size,
                oxchat_core::xdcc::PackSort::Gets,
                oxchat_core::xdcc::PackSort::Age,
                oxchat_core::xdcc::PackSort::LastSeen,
                oxchat_core::xdcc::PackSort::Server,
                oxchat_core::xdcc::PackSort::Channel,
                oxchat_core::xdcc::PackSort::Bot,
            ] {
                view.sort = sort;
                app.ui_xdcc_browser_view(ui, &mut view);
            }
            view.network = Some("abjects".into());
            app.ui_xdcc_browser_view(ui, &mut view);
            view.filter = "beast".into();
            app.ui_xdcc_browser_view(ui, &mut view);
        });
    }

    /// Every widget in the XDCC Browser's header strip sits on one centre line.
    /// `ComboBox` wraps itself in its own `ui.horizontal`, which carves out a
    /// sub-band exactly `interact_size.y` tall and draws its button frame from
    /// the top of it — so at egui's own default `interact_size` the button hangs
    /// off the bottom of the band at every height, which is why raising row
    /// height alone doesn't fix it; `ui_xdcc_browser_view` raises
    /// `interact_size.y` itself instead.
    ///
    /// Mirrors the row rather than calling the view, since the widgets' rects
    /// aren't reachable by id from a test — this pins the egui behaviour the fix
    /// leans on, so an egui upgrade fails loudly instead of drifting silently.
    ///
    /// Run under each platform's own `button_padding`: the overhang only appears
    /// once the button frame is taller than `interact_size.y`, true for every
    /// app padding but not egui's own default (4, 1).
    #[test]
    fn xdcc_header_row_widgets_share_one_centre_line() {
        use eframe::egui;
        for platform in [
            crate::platform::Platform::MacOs,
            crate::platform::Platform::Windows,
            crate::platform::Platform::Linux,
        ] {
            let spacing = platform.spacing();
            egui::__run_test_ui(|ui| {
                ui.spacing_mut().item_spacing = spacing.item_spacing;
                ui.spacing_mut().button_padding = spacing.button_padding;
                let icon_w = ui.spacing().icon_width;
                let pad_y = ui.spacing().button_padding.y;
                let min_h = ui.spacing().interact_size.y;
                let combo_h =
                    ui.text_style_height(&egui::TextStyle::Button).max(icon_w) + 2.0 * pad_y;
                let text_edit_h = ui.text_style_height(&egui::TextStyle::Body) + 4.0;
                let row_h = combo_h.max(text_edit_h).max(min_h).ceil();
                ui.spacing_mut().interact_size.y = row_h;

                let band_top = ui.max_rect().top();
                let band_bottom = band_top + row_h;
                let centre = band_top + row_h / 2.0;

                let mut filter = String::new();
                let (left, right) = egui::Sides::new().height(row_h).show(
                    ui,
                    |ui| {
                        let title = ui.strong("XDCC Browser").rect;
                        let divider = ui.separator().rect;
                        let label = ui.label("Filter:").rect;
                        let filter_box = ui
                            .add(
                                egui::TextEdit::singleline(&mut filter)
                                    .desired_width(220.0)
                                    .min_size(egui::vec2(0.0, row_h))
                                    .align(egui::Align2::LEFT_CENTER),
                            )
                            .rect;
                        let network = egui::ComboBox::from_id_salt("xdcc_network_filter")
                            .selected_text("All networks")
                            .show_ui(ui, |_| {})
                            .response
                            .rect;
                        [
                            ("title", title),
                            ("divider", divider),
                            ("label", label),
                            ("filter box", filter_box),
                            ("network picker", network),
                        ]
                    },
                    |ui| ui.label("0 / 0 packs").rect,
                );

                for (name, rect) in left.into_iter().chain([("pack count", right)]) {
                    assert!(
                        (rect.center().y - centre).abs() < 0.01,
                        "{name} centres at {}, not {centre}",
                        rect.center().y
                    );
                    assert!(
                        rect.top() >= band_top - 0.01 && rect.bottom() <= band_bottom + 0.01,
                        "{name} ({rect:?}) escapes the header band {band_top}..{band_bottom}"
                    );
                }
            });
        }
    }

    /// A bot re-announcing packs changes the Browser's last-seen order on
    /// nearly every frame. That waits up to half a second, with a repaint
    /// booked for when it's due; a change the user makes, or an eviction that
    /// moved packs, applies at once.
    #[test]
    fn the_xdcc_browser_paces_recomputes_the_store_causes() {
        use std::time::Duration;
        let mut app = IrcApp::for_test();
        app.xdcc.sources.insert(("srv".into(), "#chan".into()));
        let announce = |app: &mut IrcApp, pack: u32, now: u64| {
            let line = format!("#{pack} 0x [1G] file{pack}.bin");
            app.xdcc
                .observe_at("srv", "Net", "#chan", "bot", &line, now);
        };
        announce(&mut app, 1, 10);
        announce(&mut app, 2, 20);
        let ctx = test_ctx();
        let mut view = crate::view::XdccView::default();
        xdcc_browser_frame(&mut app, &mut view, &ctx, Vec::new());
        // newest first
        assert_eq!(view.rows, [1, 0]);

        announce(&mut app, 1, 30);
        let out = xdcc_browser_frame(&mut app, &mut view, &ctx, Vec::new());
        assert_eq!(view.rows, [1, 0], "recomputed within half a second");
        let repaint = out.viewport_output[&eframe::egui::ViewportId::ROOT].repaint_delay;
        assert!(
            repaint <= Duration::from_millis(500),
            "no repaint booked to catch up: {repaint:?}"
        );

        view.refresh.backdate(Duration::from_millis(500));
        xdcc_browser_frame(&mut app, &mut view, &ctx, Vec::new());
        assert_eq!(view.rows, [0, 1], "not caught up after half a second");

        // the user's own change doesn't wait
        announce(&mut app, 2, 40);
        view.asc = true;
        xdcc_browser_frame(&mut app, &mut view, &ctx, Vec::new());
        assert_eq!(
            view.rows,
            [0, 1],
            "ascending: pack 1 (30) before pack 2 (40)"
        );

        // nor does an eviction: `rows` may no longer index the right packs
        app.xdcc.packs.swap_remove(0);
        app.xdcc.eviction_revision += 1;
        xdcc_browser_frame(&mut app, &mut view, &ctx, Vec::new());
        assert_eq!(view.rows, [0]);
    }

    /// Add one pack from `#beast-xdcc` on the test server, then double-click
    /// its row in the Browser.
    fn double_click_the_only_pack(app: &mut IrcApp) {
        app.xdcc.packs.push(oxchat_core::xdcc::Pack {
            server: oxchat_core::session::server_key("irc.test", "6667", false).into(),
            network: "irc.test".into(),
            channel: "#beast-xdcc".into(),
            bot: "BEAST-X-GSTAR".into(),
            pack: 42,
            filename: "Some.Movie.mkv".into(),
            size: "4.2G".into(),
            size_bytes: 0,
            gets: 0,
            first_seen: 0,
            last_seen: 0,
        });

        let ctx = test_ctx();
        let mut view = crate::view::XdccView::default();

        // Settle frames: same previous-frame hit-test requirement as
        // `sidebar_frame`, plus the table's column auto-sizing pass needs a
        // couple of frames to stabilize.
        xdcc_browser_frame(app, &mut view, &ctx, Vec::new());
        xdcc_browser_frame(app, &mut view, &ctx, Vec::new());
        xdcc_browser_frame(app, &mut view, &ctx, Vec::new());

        // The Filename cell of the only data row sits at roughly x:[8,102]
        // y:[81.4,95.4] for this exact scene — verified empirically.
        xdcc_browser_frame(
            app,
            &mut view,
            &ctx,
            double_click_at(eframe::egui::pos2(20.0, 88.0)),
        );
    }

    /// Double-clicking a pack whose channel isn't joined asks to join it
    /// rather than sending a request its bot would ignore.
    #[test]
    fn double_click_on_a_pack_outside_its_channel_asks_to_join() {
        let mut app = IrcApp::for_test();
        let cmd_rx = wire_conn(&mut app);
        double_click_the_only_pack(&mut app);
        assert!(cmd_rx.try_recv().is_err(), "nothing sent");
        assert_eq!(
            app.ui
                .pending_xdcc_join
                .as_ref()
                .map(|p| p.channel.to_string()),
            Some("#beast-xdcc".to_string())
        );
    }

    #[test]
    fn double_click_xdcc_pack_row_requests_it() {
        // The cells are non-selectable, hover-only labels, so this click
        // has to reach the row's own sense (`row.response()`); a selectable
        // `Label` would win the hit-test and swallow it.
        let mut app = IrcApp::for_test();
        let cmd_rx = wire_conn(&mut app);
        // in the pack's channel, so the request goes straight out
        app.sessions[0].connected = true;
        app.sessions[0].registered = true;
        app.ensure_channel("#beast-xdcc", "tester");
        double_click_the_only_pack(&mut app);

        match cmd_rx
            .try_recv()
            .expect("double-clicking the pack row never sent an xdcc request")
        {
            oxchat_core::conn::Command::Send(raw) => {
                assert!(
                    raw.contains("PRIVMSG BEAST-X-GSTAR :xdcc send #42"),
                    "raw: {raw}"
                );
            }
            other => panic!("expected a Send, got {other:?}"),
        }
    }

    #[test]
    fn clicking_an_xdcc_pack_row_selects_it() {
        let mut app = IrcApp::for_test();
        app.xdcc.packs.push(oxchat_core::xdcc::Pack {
            server: oxchat_core::session::server_key("irc.test", "6667", false).into(),
            network: "irc.test".into(),
            channel: "#beast-xdcc".into(),
            bot: "BEAST-X-GSTAR".into(),
            pack: 42,
            filename: "Some.Movie.mkv".into(),
            size: "4.2G".into(),
            size_bytes: 0,
            gets: 0,
            first_seen: 0,
            last_seen: 0,
        });
        let ctx = test_ctx();
        let mut view = crate::view::XdccView::default();
        xdcc_browser_frame(&mut app, &mut view, &ctx, Vec::new());
        xdcc_browser_frame(&mut app, &mut view, &ctx, Vec::new());
        xdcc_browser_frame(&mut app, &mut view, &ctx, Vec::new());

        // same cell as `double_click_xdcc_pack_row_requests_it`
        xdcc_browser_frame(
            &mut app,
            &mut view,
            &ctx,
            click_at(eframe::egui::pos2(20.0, 88.0)),
        );
        let (_, bot, pack) = view.selected.expect("the click selected nothing");
        assert_eq!((&*bot, pack), ("BEAST-X-GSTAR", 42));
    }

    #[test]
    fn clicking_an_xdcc_column_header_sorts_and_toggles_direction() {
        // The sort direction marker is a painted triangle beside the caption,
        // with the whole row clickable via one `ui.interact` on top — the
        // interact rect has to keep covering the caption once the marker
        // appears and the row grows wider, or the second click would miss.
        let mut app = IrcApp::for_test();
        app.xdcc.packs.push(oxchat_core::xdcc::Pack {
            server: oxchat_core::session::server_key("irc.test", "6667", false).into(),
            network: "irc.test".into(),
            channel: "#beast-xdcc".into(),
            bot: "BEAST-X-GSTAR".into(),
            pack: 42,
            filename: "Some.Movie.mkv".into(),
            size: "4.2G".into(),
            size_bytes: 0,
            gets: 0,
            first_seen: 0,
            last_seen: 0,
        });

        let ctx = test_ctx();
        let mut view = crate::view::XdccView::default();

        xdcc_browser_frame(&mut app, &mut view, &ctx, Vec::new());
        xdcc_browser_frame(&mut app, &mut view, &ctx, Vec::new());
        xdcc_browser_frame(&mut app, &mut view, &ctx, Vec::new());

        // The "Filename" header sits at x:[8,58] y:[58.4,76.4] for this scene.
        let header = eframe::egui::pos2(20.0, 67.0);
        assert_eq!(view.sort, oxchat_core::xdcc::PackSort::LastSeen);

        xdcc_browser_frame(&mut app, &mut view, &ctx, click_at(header));
        assert_eq!(
            view.sort,
            oxchat_core::xdcc::PackSort::Filename,
            "clicking the Filename header never switched the sort column"
        );
        assert!(view.asc, "text columns start ascending");

        xdcc_browser_frame(&mut app, &mut view, &ctx, Vec::new());
        xdcc_browser_frame(&mut app, &mut view, &ctx, click_at(header));
        assert_eq!(view.sort, oxchat_core::xdcc::PackSort::Filename);
        assert!(
            !view.asc,
            "clicking the already-sorted header never flipped the direction"
        );
    }
}
