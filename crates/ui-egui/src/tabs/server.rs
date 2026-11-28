//! The per-server views: the server log, its info header, the MOTD tab and
//! the channel browser (RFC 2812 §3.2.6 LIST).

use eframe::egui;
use oxchat_core::app::helpers::*;
use oxchat_core::app::*;
use oxchat_core::config::*;
use oxchat_core::format::{clip_chars, clip_mirc_codes};
use oxchat_core::model::{compute_list_view, toggle_sort, ListSort, Tab};

use crate::render::transcript::*;
use crate::theme::{self, c32};

use super::{channel_transcript_menu, dismissible_section, who_whois_panels, TabPanels};

/// How often `322` replies streaming in may re-sort the channel list.
const LIST_REFRESH: std::time::Duration = std::time::Duration::from_millis(250);

pub trait ServerTab {
    fn ui_server_tab(&mut self, ui: &mut egui::Ui, si: usize);

    fn ui_server_info_header(&mut self, ui: &mut egui::Ui, si: usize);

    fn ui_motd_tab(&mut self, ui: &mut egui::Ui, si: usize);

    fn ui_channel_list_tab(
        &mut self,
        ui: &mut egui::Ui,
        view: &mut crate::view::ChannelListView,
        si: usize,
    );
}

impl ServerTab for IrcApp {
    fn ui_server_tab(&mut self, ui: &mut egui::Ui, si: usize) {
        // The connection-info header: server name, address, TLS state, and
        // connection state — so the Server tab always shows the relevant
        // data for this session, even mid-connect or right after a failed
        // attempt (which would otherwise leave just an error).
        self.ui_server_info_header(ui, si);

        // The MOTD block (RFC 2812 §5.1 375/372/376) — shown until dismissed
        // in the default "panel" display mode; the other modes render it in
        // a MOTD tab or straight into the server text.
        if self.ui.motd_display == MotdDisplay::Panel && !self.sessions[si].motd.is_empty() {
            let dismiss =
                dismissible_section(ui, "Message of the day", "motd_scroll", 160.0, |ui| {
                    // Hoisted out of the loop: `bold_family` allocates an
                    // `Arc<str>` per call, and the MOTD is not virtualized —
                    // so this was one allocation per line, every frame.
                    let bold = crate::fonts::resolved_bold_family(ui);
                    for line in &self.sessions[si].motd {
                        mirc_text_line(ui, line, bold.as_ref());
                    }
                });
            if dismiss {
                self.sessions[si].motd.clear();
            }
        }

        // Pending INVITEs (RFC 2812 §3.2.7) — accept with one click.
        if !self.sessions[si].pending_invites.is_empty() {
            ui.strong("Pending invites");
            let mut accept: Option<usize> = None;
            let mut dismiss: Option<usize> = None;
            for (i, inv) in self.sessions[si].pending_invites.iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.label(format!("{} invites you to {}", inv.from, inv.channel));
                    if ui
                        .small_button("Join")
                        .on_hover_text("Accept the invite")
                        .clicked()
                    {
                        accept = Some(i);
                    }
                    if ui.small_button("×").on_hover_text("Dismiss").clicked() {
                        dismiss = Some(i);
                    }
                });
            }
            // Accept: join the channel (opens the tab + sends JOIN) and drop
            // the invite. Dismiss just drops it.
            if let Some(i) = accept {
                if let Some(inv) = self.sessions[si].pending_invites.get(i) {
                    let channel = inv.channel.clone();
                    self.join_channel(&channel);
                    self.sessions[si].pending_invites.remove(i);
                }
            }
            if let Some(i) = dismiss {
                self.sessions[si].pending_invites.remove(i);
            }
            ui.separator();
        }

        // WHOIS/WHOWAS/WHO results (RFC 2812 §3.4.1/§3.4.2/§3.6.3) — shown
        // here only when this Server tab is where the query was asked from;
        // one typed or right-clicked in a channel/DM renders there instead
        // (see `who_whois_panels`).
        who_whois_panels(self, ui, si, Tab::Server(self.sessions[si].id));

        let prefs = crate::render::render_prefs(self, ui);
        let tab = Tab::Server(self.sessions[si].id);
        let group_opts = crate::render::group_opts(self, &tab);
        let bold_family = crate::fonts::resolved_bold_family(ui);
        // Right-clicking a `#`/`&`-channel mention in the server log (e.g. a
        // topic announcement or a bot's warez-channel notice) offers to join
        // it, the same as in a channel/DM transcript; double-clicking joins
        // straight away.
        let mut join_channel: Option<String> = None;
        let mut join_channel_dbl: Option<String> = None;
        let channel_click = |chan: &str| join_channel_dbl = Some(chan.to_string());
        let channel_menu =
            |ui: &mut egui::Ui, chan: &str| channel_transcript_menu(ui, chan, &mut join_channel);
        Self::transcript_body(
            ui,
            &format!("server_log_scroll_{}", self.sessions[si].id.get()),
            &self.sessions[si].log,
            bold_family.as_ref(),
            true,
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

    /// The connection-info header for a Server tab: server name, address,
    /// TLS state (including when certificate verification was skipped), and
    /// the current connection state. Shown at the top of the tab so this
    /// data is visible at a glance — the transcript below carries the actual
    /// lines, and `s.status`'s fuller text (errors, "Connecting to…") lives
    /// there and in the status bar rather than duplicated here.
    fn ui_server_info_header(&mut self, ui: &mut egui::Ui, si: usize) {
        let Some(s) = self.sessions.get(si) else {
            return;
        };
        let label = self.session_label(si);
        let host = s.host.clone();
        let port = s.port.clone();
        let pal = theme::pal(ui);
        let badge_text = tls_badge(s.tls, s.tls_unverified);
        let badge_color = if s.tls && s.tls_unverified {
            theme::WARNING
        } else if s.tls {
            pal.accent
        } else {
            ui.visuals().weak_text_color()
        };
        let state = session_row_state(s);
        // `session_status_color` must go through `for_mode` before it's
        // painted, or a connecting/unregistered session reads at ~1.9:1 on
        // the Light theme.
        let color = theme::for_mode(pal.variant, c32(session_status_color(s)));
        Self::channel_header(ui, |ui| {
            ui.strong(label);
            ui.separator();
            ui.monospace(format!("{host}:{port}"));
            theme::status_text(ui, pal, badge_text, badge_color);
            ui.separator();
            theme::dot(ui, color);
            ui.colored_label(color, state);
        });
    }

    /// The dedicated MOTD tab (MotdDisplay::Tab mode): the full message of
    /// the day as a scrollable block, rendered like the server transcript.
    fn ui_motd_tab(&mut self, ui: &mut egui::Ui, si: usize) {
        ui.horizontal(|ui| {
            ui.strong("Message of the day");
            ui.weak(format!(
                "{} line(s) — close the tab to dismiss",
                self.sessions[si].motd.len()
            ));
        });
        ui.separator();
        egui::ScrollArea::vertical()
            .id_salt("motd_tab_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                // Hoisted out of the loop: `bold_family` allocates an
                // `Arc<str>` per call, and the MOTD is not virtualized —
                // so this was one allocation per line, every frame.
                let bold = crate::fonts::resolved_bold_family(ui);
                for line in &self.sessions[si].motd {
                    mirc_text_line(ui, line, bold.as_ref());
                }
            });
    }

    /// The channel browser view (RFC 2812 §3.2.6 LIST reply): a plain text
    /// list, filterable and sortable; double-clicking a line joins that
    /// channel.
    fn ui_channel_list_tab(
        &mut self,
        ui: &mut egui::Ui,
        view: &mut crate::view::ChannelListView,
        si: usize,
    ) {
        Self::channel_header(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label("Filter:");
                ui.add(
                    egui::TextEdit::singleline(&mut self.sessions[si].channel_filter)
                        .desired_width(200.0)
                        .hint_text("name or topic…"),
                );
                ui.label(format!("{} channels", self.sessions[si].channel_list.len()));
            });
        });

        // Column widths (monospace, matched between header and rows) so the
        // plain-text header lines up with the entries below it.
        let font_id = egui::TextStyle::Monospace.resolve(ui.style());
        let cw = ui.fonts_mut(|f| f.glyph_width(&font_id, ' '));
        let name_w = 26.0 * cw;
        // room for "Users" and the sort marker beside it
        let users_w = 7.0 * cw;
        let modes_w = 20.0 * cw;

        // Plain-text column headers — clicking one sorts by it (no buttons).
        // The active column's direction marker is painted (`sort_header`),
        // not a typed " ▲"/" ▼" glyph: those aren't reliably covered by the
        // OS UI font or egui's bundled fallbacks and render as tofu boxes.
        let pal = theme::pal(ui);
        let current = self.sessions[si].list_sort;
        let asc = self.sessions[si].list_asc;
        let mut clicked: Option<ListSort> = None;
        ui.horizontal(|ui| {
            // one character between columns, as the rows' format has
            ui.spacing_mut().item_spacing.x = cw;
            if super::sort_header(
                ui,
                pal,
                "Channel",
                true,
                ListSort::Name,
                &current,
                asc,
                Some(name_w),
            ) {
                clicked = Some(ListSort::Name);
            }
            if super::sort_header(
                ui,
                pal,
                "Users",
                true,
                ListSort::Users,
                &current,
                asc,
                Some(users_w),
            ) {
                clicked = Some(ListSort::Users);
            }
            // Modes has no sort of its own — a plain, non-clickable heading.
            // left-aligned like the column (add_sized would centre it)
            ui.allocate_ui_with_layout(
                egui::vec2(modes_w, 18.0),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    ui.set_min_width(modes_w);
                    ui.label(egui::RichText::new("Modes").monospace());
                },
            );
            if super::sort_header(ui, pal, "Topic", true, ListSort::Topic, &current, asc, None) {
                clicked = Some(ListSort::Topic);
            }
        });
        if let Some(sort) = clicked {
            let default_asc = sort == ListSort::Name;
            let s = &mut self.sessions[si];
            toggle_sort(&mut s.list_sort, &mut s.list_asc, sort, default_asc);
        }

        // The filtered + sorted order is cached as indices into
        // `channel_list` and recomputed only when the list, the filter or
        // the sort actually changes — a `/list` on a large network is tens
        // of thousands of channels.
        {
            let s = &self.sessions[si];
            let gen = &view.gen;
            let chosen = gen.0 != s.id
                || gen.2 != s.channel_filter
                || gen.3 != s.list_sort
                || gen.4 != s.list_asc
                || s.channel_list.len() < view.len;
            // Every `322` moves the revision, so while a listing streams
            // in, the list is re-sorted at most every LIST_REFRESH; the
            // `323` that ends it applies at once.
            let stale = chosen
                || (gen.1 != s.channel_list_revision
                    && (s.channel_list_complete || view.refresh.ready(ui.ctx(), LIST_REFRESH)));
            if stale {
                view.rows =
                    compute_list_view(&s.channel_list, &s.channel_filter, s.list_sort, s.list_asc);
                view.gen = (
                    s.id,
                    s.channel_list_revision,
                    s.channel_filter.clone(),
                    s.list_sort,
                    s.list_asc,
                );
                view.len = s.channel_list.len();
                view.refresh.mark();
            }
        }

        // These rows are single-line monospace `Label`s, not
        // `selectable_label`s, so their pitch is measured from the
        // Monospace text style rather than borrowed from the nick list's
        // metric.
        let row_h = ui.text_style_height(&egui::TextStyle::Monospace);
        let rows = view.rows.len();
        let mut join: Option<String> = None;
        let mut selected: Option<String> = None;
        if rows == 0 {
            ui.label("No channels — type /list to request a listing from the server.");
        } else {
            // Virtualized: a large listing laid out every row, every frame,
            // almost all of them off-screen.
            let bold = crate::fonts::resolved_bold_family(ui);
            egui::ScrollArea::vertical()
                .id_salt("channel_list_scroll")
                .auto_shrink([false, false])
                .stick_to_bottom(false)
                .show_rows(ui, row_h, rows, |ui, range| {
                    let font_id = egui::TextStyle::Monospace.resolve(ui.style());
                    let dark = ui.visuals().dark_mode;
                    let default = ui.visuals().text_color();
                    let selection = ui.visuals().selection;
                    for row in range {
                        let Some(e) = view
                            .rows
                            .get(row)
                            .and_then(|&i| self.sessions[si].channel_list.get(i))
                        else {
                            continue;
                        };
                        // Fixed monospace columns (name/users/modes) as one
                        // plain segment; the topic is rendered the mIRC way —
                        // colored, bold, underlined … — from its formatting
                        // codes.
                        let prefix = format!(
                            "{:<26} {:>6}  {:<20} ",
                            clip_chars(&e.name, 26),
                            e.users,
                            clip_chars(&e.modes, 20),
                        );
                        let topic = clip_mirc_codes(&e.topic, 120);
                        let is_selected = view.selected.as_deref() == Some(e.name.as_str());
                        // the selected row's plain text takes the accent,
                        // as a selected `TableBuilder` row's does; mIRC
                        // colors in the topic keep their own
                        let default = if is_selected {
                            selection.stroke.color
                        } else {
                            default
                        };
                        let mut job = egui::text::LayoutJob::default();
                        job_seg(&mut job, &prefix, &font_id, default, false);
                        append_mirc_formatted(
                            &mut job,
                            &topic,
                            &font_id,
                            bold.as_ref(),
                            default,
                            dark,
                            false,
                        );
                        // The whole row is the click target, not the
                        // text: a `Label` here made the topic
                        // drag-selectable across rows and left the
                        // blank space right of a short line dead.
                        let (rect, resp) = ui.allocate_exact_size(
                            egui::vec2(ui.available_width(), row_h),
                            egui::Sense::click(),
                        );
                        if !ui.is_rect_visible(rect) {
                            continue;
                        }
                        // single row, ellipsis on overflow — what
                        // `Label::truncate()` sets up internally
                        job.wrap.max_width = rect.width();
                        job.wrap.max_rows = 1;
                        job.wrap.break_anywhere = true;
                        let galley = ui.fonts_mut(|f| f.layout_job(job));
                        // bridge the item spacing so the highlight reads as
                        // one continuous row
                        let bg_rect =
                            rect.expand2(egui::vec2(0.0, ui.spacing().item_spacing.y / 2.0));
                        if is_selected {
                            ui.painter().rect_filled(bg_rect, 2.0, selection.bg_fill);
                        } else if resp.hovered() {
                            ui.painter().rect_filled(
                                bg_rect,
                                2.0,
                                ui.visuals().widgets.hovered.weak_bg_fill,
                            );
                        }
                        let text_pos =
                            egui::pos2(rect.left(), rect.center().y - galley.size().y / 2.0);
                        let resp = if galley.elided {
                            let full = galley.job.text.clone();
                            ui.painter().galley(text_pos, galley, default);
                            resp.on_hover_text(full)
                        } else {
                            ui.painter().galley(text_pos, galley, default);
                            resp
                        };
                        if resp.clicked() {
                            selected = Some(e.name.clone());
                        }
                        if resp.double_clicked() {
                            join = Some(e.name.clone());
                        }
                    }
                });
        }
        // Deferred: joining borrows `self` mutably, and the rows above hold
        // it immutably for the whole scroll area.
        if selected.is_some() {
            view.selected = selected;
        }
        if let Some(name) = join {
            self.join_channel(&name);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::*;

    #[test]
    fn motd_renders_mirc_colors_without_panic() {
        eframe::egui::__run_test_ui(|ui| {
            let mut app = IrcApp::for_test();
            app.sessions[0].motd = vec![
                "- Welcome to Rizon -".to_string(),
                "\u{3}16#chan\u{3} \u{2}bold\u{2} banner".to_string(),
            ];
            app.ui_server_tab(ui, 0);
        });
    }

    #[test]
    fn whois_and_who_render_colored_realnames() {
        eframe::egui::__run_test_ui(|ui| {
            let mut app = IrcApp::for_test();
            // Result panels only render in the tab that asked the query.
            app.sessions[0].who_target = Some(Tab::Server(app.sessions[0].id));
            app.sessions[0].last_whois = Some(WhoisInfo {
                nick: "bob".into(),
                user: "u".into(),
                host: "h".into(),
                realname: "\u{3}12blue\u{3} name".into(),
                server: String::new(),
                server_info: String::new(),
                channels: String::new(),
                idle_secs: None,
                away: None,
                operator: false,
            });
            app.sessions[0].who_rows.push(WhoEntry {
                channel: "#x".into(),
                user: "u".into(),
                host: "h".into(),
                server: "s".into(),
                nick: "bob".into(),
                flags: "H".into(),
                realname: "\u{3}4red\u{3} name".into(),
            });
            app.ui_server_tab(ui, 0);
        });
    }

    #[test]
    #[ignore = "offline headless frame workload; run in release mode"]
    fn performance_channel_list_stream() {
        use eframe::egui;
        use std::time::{Duration, Instant};
        let mut app = IrcApp::for_test();
        let ctx = test_ctx();
        let mut view = crate::view::ChannelListView::default();
        // sorted by name, where every recompute lowercases or compares strings
        app.sessions[0].list_sort = oxchat_core::model::ListSort::Name;
        app.sessions[0].list_asc = true;
        app.sessions[0].channel_list_open = true;
        app.route_line(":server 321 tester Channel :Users Name\r\n");
        let mut ui_time = Duration::ZERO;
        let mut frames = 0;
        let frame = |app: &mut IrcApp, view: &mut crate::view::ChannelListView| {
            let start = Instant::now();
            let output = ctx.test_frame(screen_input(1000.0, 700.0), |ui| {
                egui::CentralPanel::default().show(ui, |ui| app.ui_channel_list_tab(ui, view, 0));
            });
            std::hint::black_box(output);
            start.elapsed()
        };
        // 50,000 channels, 100 lines between frames
        for batch in 0..500 {
            for k in 0..100 {
                let i = batch * 100 + k;
                app.route_line(&format!(
                    ":server 322 tester #Chan{:05} {} :[+nt] Topic for channel {i}\r\n",
                    (i * 7919) % 50_000,
                    i % 300
                ));
            }
            ui_time += frame(&mut app, &mut view);
            frames += 1;
        }
        app.route_line(":server 323 tester :End of /LIST\r\n");
        ui_time += frame(&mut app, &mut view);
        frames += 1;
        assert_eq!(view.rows.len(), 50_000, "the view missed entries after 323");
        eprintln!(
        "Channel list, 50,000 322 lines in {frames} frames: total UI time {ui_time:?}, mean {:?}",
        ui_time / frames
    );
    }

    #[test]
    #[ignore = "offline headless frame workload; run in release mode"]
    fn performance_who_table_frames() {
        let mut app = IrcApp::for_test();
        // a `/who *` on a large network, colored real names included
        for i in 0..20_000 {
            app.route_line(&format!(
            ":server 352 tester #chan{} u{i} host{i}.example.net irc.example.net nick{i} H :0 \u{3}4Real\u{3} Name {i}\r\n",
            i % 50
        ));
        }
        app.sessions[0].who_target = Some(Tab::Server(app.sessions[0].id));
        let stored = app.sessions[0].who_rows.len();
        report_table_frames(
            &format!("WHO table, 20,000 replies ({stored} stored)"),
            |ui| app.ui_server_tab(ui, 0),
        );
    }

    #[test]
    fn channel_list_renders_colored_topic_row_without_panic() {
        // Regression guard: the LIST browser builds a LayoutJob per row
        // (plain fixed columns + mIRC-styled topic) inside a truncating
        // clickable label — must lay out headlessly without panicking.
        eframe::egui::__run_test_ui(|ui| {
            let mut app = IrcApp::for_test();
            app.sessions[0].channel_list.push(ListEntry {
                name: "#packs".to_string(),
                users: 42,
                modes: String::new(),
                topic: "\u{2}5.5G\u{2} \u{3}4red\u{0f} movie.mkv".to_string(),
            });
            let mut view = crate::view::ChannelListView::default();
            app.ui_channel_list_tab(ui, &mut view, 0);
        });
    }

    fn channel_list_frame(
        app: &mut IrcApp,
        view: &mut crate::view::ChannelListView,
        ctx: &eframe::egui::Context,
        events: Vec<eframe::egui::Event>,
    ) {
        let _ = ctx.test_frame(
            eframe::egui::RawInput {
                events,
                ..screen_input(800.0, 600.0)
            },
            |ui| {
                eframe::egui::CentralPanel::default()
                    .show(ui, |ui| app.ui_channel_list_tab(ui, view, 0));
            },
        );
    }

    /// The header captions sit over their columns: each one starts where
    /// the rows' fixed-width field for it does.
    #[test]
    fn channel_list_headers_line_up_with_their_columns() {
        let mut app = IrcApp::for_test();
        app.route_line(":server 322 tester #a 4 :the topic\r\n");
        app.route_line(":server 323 tester :End of /LIST\r\n");
        let ctx = test_ctx();
        let mut view = crate::view::ChannelListView::default();
        let mut out = None;
        for _ in 0..2 {
            out = Some(ctx.test_frame(screen_input(900.0, 600.0), |ui| {
                eframe::egui::CentralPanel::default()
                    .show(ui, |ui| app.ui_channel_list_tab(ui, &mut view, 0));
            }));
        }
        let out = out.unwrap();
        let text_x = |pred: &dyn Fn(&str) -> bool| {
            out.shapes
                .iter()
                .find_map(|c| match &c.shape {
                    eframe::egui::Shape::Text(t) if pred(t.galley.text()) => Some(t.pos.x),
                    _ => None,
                })
                .expect("text painted")
        };
        let font = ctx.global_style().text_styles[&eframe::egui::TextStyle::Monospace].clone();
        let cw = ctx.fonts_mut(|f| f.glyph_width(&font, ' '));
        let row_x = text_x(&|t| t.starts_with("#a "));
        for (caption, column) in [("Users", 27.0), ("Modes", 35.0), ("Topic", 56.0)] {
            let x = text_x(&|t| t == caption);
            assert!(
                (x - (row_x + column * cw)).abs() < 2.0,
                "{caption} header at {x}, its column at {}",
                row_x + column * cw
            );
        }
    }

    /// The whole row is the click target, not just its text: a double-click
    /// in the blank space right of a short line still joins the channel.
    #[test]
    fn double_clicking_blank_space_in_a_channel_list_row_joins() {
        let mut app = IrcApp::for_test();
        let cmd_rx = crate::test_support::wire_conn(&mut app);
        let ctx = test_ctx();
        let mut view = crate::view::ChannelListView::default();
        app.route_line(":server 321 tester Channel :Users Name\r\n");
        app.route_line(":server 322 tester #a 1 :one\r\n");
        app.route_line(":server 323 tester :End of /LIST\r\n");
        // hit-testing uses the previous frame's rects
        channel_list_frame(&mut app, &mut view, &ctx, Vec::new());
        channel_list_frame(&mut app, &mut view, &ctx, Vec::new());

        // y: the only row's centre for this exact scene, verified
        // empirically; x: far right of its short text
        let pos = eframe::egui::pos2(700.0, 75.0);
        channel_list_frame(
            &mut app,
            &mut view,
            &ctx,
            crate::test_support::double_click_at(pos),
        );
        let sent: Vec<_> = cmd_rx.try_iter().collect();
        assert!(
            sent.iter().any(|c| matches!(
                c,
                oxchat_core::conn::Command::Send(raw) if raw.contains("JOIN #a")
            )),
            "sent: {sent:?}"
        );
    }

    #[test]
    fn clicking_a_channel_list_row_selects_it() {
        let mut app = IrcApp::for_test();
        let ctx = test_ctx();
        let mut view = crate::view::ChannelListView::default();
        app.route_line(":server 321 tester Channel :Users Name\r\n");
        app.route_line(":server 322 tester #a 1 :one\r\n");
        app.route_line(":server 323 tester :End of /LIST\r\n");
        channel_list_frame(&mut app, &mut view, &ctx, Vec::new());
        channel_list_frame(&mut app, &mut view, &ctx, Vec::new());

        // same spot as `double_clicking_blank_space_in_a_channel_list_row_joins`
        let pos = eframe::egui::pos2(700.0, 75.0);
        channel_list_frame(
            &mut app,
            &mut view,
            &ctx,
            crate::test_support::click_at(pos),
        );
        assert_eq!(view.selected.as_deref(), Some("#a"));
    }

    /// While `322`s stream in, the channel list is re-sorted at most every
    /// 250 ms; the `323` that ends the listing shows every entry at once.
    #[test]
    fn a_streaming_channel_list_recomputes_at_most_every_250_ms() {
        use std::time::Duration;
        let mut app = IrcApp::for_test();
        let ctx = test_ctx();
        let mut view = crate::view::ChannelListView::default();
        app.route_line(":server 321 tester Channel :Users Name\r\n");
        app.route_line(":server 322 tester #a 1 :one\r\n");
        channel_list_frame(&mut app, &mut view, &ctx, Vec::new());
        assert_eq!(view.rows.len(), 1);

        app.route_line(":server 322 tester #b 2 :two\r\n");
        channel_list_frame(&mut app, &mut view, &ctx, Vec::new());
        assert_eq!(view.rows.len(), 1, "re-sorted within 250 ms");
        view.refresh.backdate(Duration::from_millis(250));
        channel_list_frame(&mut app, &mut view, &ctx, Vec::new());
        assert_eq!(view.rows.len(), 2, "not caught up after 250 ms");

        app.route_line(":server 322 tester #c 3 :three\r\n");
        app.route_line(":server 323 tester :End of /LIST\r\n");
        channel_list_frame(&mut app, &mut view, &ctx, Vec::new());
        assert_eq!(view.rows.len(), 3, "the end of the listing waited");

        // a new listing clears the list: rows naming gone entries don't wait
        app.route_line(":server 321 tester Channel :Users Name\r\n");
        channel_list_frame(&mut app, &mut view, &ctx, Vec::new());
        assert!(view.rows.is_empty());
    }

    #[test]
    fn motd_tab_renders_without_panic() {
        eframe::egui::__run_test_ui(|ui| {
            let mut app = IrcApp::for_test();
            app.sessions[0].motd = vec![
                "- Welcome to Rizon -".to_string(),
                "\u{3}16#chan\u{3} \u{2}bold\u{2} banner".to_string(),
            ];
            app.ui_motd_tab(ui, 0);
        });
    }

    #[test]
    fn server_tab_info_header_renders_while_connecting() {
        eframe::egui::__run_test_ui(|ui| {
            let mut app = IrcApp::for_test();
            app.sessions[0].name = "pureirc".into();
            app.sessions[0].host = "irc.pureirc.com".into();
            app.sessions[0].port = "6697".into();
            app.sessions[0].tls = true;
            app.sessions[0].connecting = true;
            app.sessions[0].status = "Connecting to irc.pureirc.com:6697…".into();
            app.ui_server_tab(ui, 0);
        });
    }

    #[test]
    fn server_tab_info_header_flags_unverified_tls() {
        eframe::egui::__run_test_ui(|ui| {
            let mut app = IrcApp::for_test();
            app.sessions[0].name = "pureirc".into();
            app.sessions[0].host = "irc.pureirc.com".into();
            app.sessions[0].port = "6697".into();
            app.sessions[0].tls = true;
            app.sessions[0].tls_unverified = true;
            app.sessions[0].connected = true;
            app.sessions[0].registered = true;
            app.ui_server_tab(ui, 0);
        });
    }

    /// The Channel list's rows are plain monospace `Label`s, not
    /// `selectable_label`s — a different sizing entirely. Confirms the pitch
    /// `ui_channel_list_tab` passes to `show_rows` matches what a row built the
    /// same way actually lays out to.
    #[test]
    fn channel_list_row_height_matches_what_egui_actually_lays_out() {
        use eframe::egui;
        let measured_pitch = std::cell::Cell::new(0.0_f32);
        let predicted_height = std::cell::Cell::new(0.0_f32);
        let item_spacing_y = std::cell::Cell::new(0.0_f32);
        egui::__run_test_ui(|ui| {
            crate::theme::apply(
                ui.ctx(),
                crate::theme::Variant::Dark,
                crate::theme::AccentMode::Brand,
                13.0,
                12.0,
            );
            ui.style_mut().spacing = ui.ctx().global_style().spacing.clone();
            predicted_height.set(ui.text_style_height(&egui::TextStyle::Monospace));
            item_spacing_y.set(ui.spacing().item_spacing.y);
            let font_id = egui::TextStyle::Monospace.resolve(ui.style());
            let default = ui.visuals().text_color();
            let row_label = |ui: &mut egui::Ui| {
                let mut job = egui::text::LayoutJob::default();
                crate::render::transcript::job_seg(
                    &mut job,
                    "#channel  12  ",
                    &font_id,
                    default,
                    false,
                );
                ui.add(egui::Label::new(job).sense(egui::Sense::click()).truncate())
            };
            let a = row_label(ui);
            let b = row_label(ui);
            measured_pitch.set(b.rect.top() - a.rect.top());
        });
        let (pitch, height, spacing) = (
            measured_pitch.get(),
            predicted_height.get(),
            item_spacing_y.get(),
        );
        assert!(
            (pitch - (height + spacing)).abs() < 0.5,
            "Monospace text style height {height} + item_spacing {spacing} \
         disagrees with the laid-out row pitch {pitch} — show_rows would drift"
        );
    }

    /// The WHO table paints only the rows in view, and says when replies past
    /// the cap weren't kept.
    #[test]
    fn who_table_paints_only_rows_in_view_and_counts_dropped_replies() {
        let mut app = IrcApp::for_test();
        for i in 0..5_010 {
            app.route_line(&format!(
                ":server 352 tester #big u h irc.example.net nick{i:05} H :0 Someone\r\n"
            ));
        }
        app.sessions[0].who_target = Some(Tab::Server(app.sessions[0].id));
        let ctx = test_ctx();
        central_frame(&ctx, Vec::new(), |ui| app.ui_server_tab(ui, 0));
        let out = central_frame(&ctx, Vec::new(), |ui| app.ui_server_tab(ui, 0));
        // just the Nick cells, not the server log's echo of the replies
        let mut rows = all_painted(&out, "nick");
        rows.retain(|t| t.len() == "nick00000".len());
        assert!(
            (2..30).contains(&rows.len()),
            "painted {} rows of 5,000",
            rows.len()
        );
        assert!(rows.iter().any(|t| t == "nick00000"), "{rows:?}");
        assert_eq!(
            all_painted(&out, "WHO ("),
            ["WHO (5010 users, first 5000 shown)"]
        );
    }
}
