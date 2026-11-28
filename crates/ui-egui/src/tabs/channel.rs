//! The conversation views: a channel (transcript, topic and nick list) and
//! a private message.

use eframe::egui;
use oxchat_core::app::moderation::*;
use oxchat_core::app::*;
use oxchat_core::format::*;
use oxchat_core::model::*;

use crate::render::transcript::*;

use super::channel_transcript_menu;
use super::nick_transcript_menu;
use super::who_whois_panels;
use super::TabPanels;

pub trait ChannelTab {
    fn ui_channel_tab(&mut self, ui: &mut egui::Ui, si: usize, idx: usize);

    fn ui_private_tab(&mut self, ui: &mut egui::Ui, si: usize, idx: usize);
}

impl ChannelTab for IrcApp {
    /// Render a channel: mIRC-style topic bar on top, transcript on the
    /// left, user list on the right (toggleable via the Settings dialog).
    fn ui_channel_tab(&mut self, ui: &mut egui::Ui, si: usize, idx: usize) {
        let Some(channel) = self.sessions.get(si).and_then(|s| s.channels.get(idx)) else {
            return;
        };
        let name = channel.name.clone();
        let topic = channel.topic.clone();
        let modes = channel.modes.clone();
        let created = channel.created;
        // Only the small, cheap fields are snapshotted. The transcript and
        // the member list are read through the borrow below: cloning them
        // meant duplicating every line and every member of the channel on
        // every frame, which for a busy channel is the single largest
        // allocation the app makes.
        let user_count = channel.users.len();
        let me = self.sessions[si].current_nick.clone();

        // Status-mode table and our own held modes in this channel. They
        // gate the moderation items in the nick-list context menu: ops may
        // op/kick/ban, half-ops may voice/kick, everyone else sees the
        // moderation items grayed out.
        let table = self.sessions[si].prefix_table.clone();
        // Generation-cached in the engine, since finding our own entry
        // means scanning the member list.
        let my_modes: Vec<char> = self.own_channel_modes(si, idx);

        let user_w = 160.0f32;

        // User right-click actions collected from the nick list and applied
        // after the two panels have laid out (mIRC-style context menu).
        let prefs = crate::render::render_prefs(self, ui);
        let tab = Tab::Channel(self.sessions[si].id, self.sessions[si].channels[idx].id);
        let group_opts = crate::render::group_opts(self, &tab);

        // WHOIS/WHOWAS/WHO results (RFC 2812 §3.4.1/§3.4.2/§3.6.3) — shown
        // here when a query was asked from this channel (right-click or
        // `/whois`/`/who`/`/whowas` typed here); see `who_whois_panels`.
        who_whois_panels(self, ui, si, tab);
        // The two panels must each span the full remaining height of the
        // central area (down to the input bar), regardless of content —
        // measured below any WHOIS/WHO card, or the panels overrun the
        // input bar by the card's height and hide the newest lines.
        let full_h = ui.available_height();

        let mut user_action: Option<UserCtxAction> = None;
        let mut clicked_nick: Option<String> = None;
        let mut join_channel: Option<String> = None;
        let mut join_channel_dbl: Option<String> = None;
        // Set by a `#`/`&`-channel mention found in the topic bar itself
        // (e.g. "topic: see also #announcements") — separate variables from
        // the transcript's own `join_channel`/`join_channel_dbl` above so
        // the header closure below and the transcript's `channel_click`/
        // `channel_menu` closures can each hold their own mutable borrow.
        let mut header_join: Option<String> = None;
        let mut header_join_dbl: Option<String> = None;
        ui.horizontal_top(|ui| {
            let total_w = ui.available_width();
            let msg_w = if self.ui.show_users {
                // Budget for everything the horizontal layout inserts
                // between the two panels: the `ui.separator()` below (its
                // own width, 6.0 by default) plus the automatic
                // `item_spacing` gap the layout adds on each side of it.
                // Under-budgeting here pushes the users panel's right edge
                // past the window, clipping its rounded corner.
                let separator_w = 6.0 + ui.spacing().item_spacing.x * 2.0;
                (total_w - user_w - separator_w).max(120.0)
            } else {
                total_w
            };

            // Left: transcript (mIRC-colored lines), with the topic folded
            // into its boxed header (mIRC-style: channel name + modes on the
            // left, the topic alongside). Right-clicking a `<nick>` marker
            // in the transcript itself opens the same simplified menu as a
            // DM tab's (Message/Notice/Whois/Who/CTCP) — the nick list's
            // fuller menu (also moderation) is unaffected.
            let nick_menu =
                |ui: &mut egui::Ui, nick: &str| nick_transcript_menu(ui, nick, &mut user_action);
            let nick_click = |nick: &str| clicked_nick = Some(nick.to_string());
            let channel_click = |chan: &str| join_channel_dbl = Some(chan.to_string());
            let channel_menu = |ui: &mut egui::Ui, chan: &str| {
                channel_transcript_menu(ui, chan, &mut join_channel)
            };
            Self::channel_panel_with_header_rows(
                ui,
                &format!(
                    "channel_transcript_scroll_{}_{}",
                    self.sessions[si].id.get(),
                    self.sessions[si].channels[idx].id.get()
                ),
                msg_w,
                full_h,
                true,
                |ui| {
                    ui.strong(&name);
                    if !modes.is_empty() {
                        ui.monospace(format!("[{modes}]"));
                    }
                    if let Some(ts) = created {
                        ui.weak(format!("created {}", unix_ts_string(ts)));
                    }
                    if !topic.is_empty() {
                        ui.separator();
                        // Truncate very long topics so the bar never eats the
                        // whole window (mIRC truncates at ~160 chars too), then
                        // render the topic the mIRC way — color/bold/underline
                        // codes applied, not stripped.
                        let topic_disp = clip_mirc_codes(&topic, 200);
                        let font_id = egui::TextStyle::Body.resolve(ui.style());
                        let dark = ui.visuals().dark_mode;
                        let base = ui.visuals().text_color();
                        let mut job = egui::text::LayoutJob::default();
                        append_mirc_formatted(
                            &mut job,
                            &topic_disp,
                            &font_id,
                            None, // keep the bar's proportional/italic look (no bold font)
                            base,
                            dark,
                            true, // mIRC-style italic topic text
                        );
                        // Laid out by hand rather than left to
                        // `Label::truncate()`, the same technique
                        // `render::transcript`'s rows use (see
                        // `channel_hit_test`): a `#`/`&`-channel mention
                        // dropped into the topic ("topic: see also
                        // #announcements") gets the exact same click
                        // semantics as one in the transcript below —
                        // right-click to join, double-click to join
                        // straight away — which needs the laid-out
                        // galley's own cursor positions, not just the
                        // finished `Label`. The three `wrap` fields
                        // replicate what `Label::truncate()` sets up
                        // internally (single row, ellipsis on overflow).
                        job.wrap.max_width = ui.available_width();
                        job.wrap.max_rows = 1;
                        job.wrap.break_anywhere = true;
                        job.halign = egui::Align::LEFT;
                        job.justify = false;
                        let galley = ui.fonts_mut(|f| f.layout_job(job));
                        let resp = ui.add(egui::Label::new(galley.clone()));
                        let mentions = channel_mentions(&topic_disp);
                        let mut on_channel_click =
                            |chan: &str| header_join_dbl = Some(chan.to_string());
                        let mut on_channel_menu = |ui: &mut egui::Ui, chan: &str| {
                            channel_transcript_menu(ui, chan, &mut header_join)
                        };
                        for (span_index, (start, len, chan)) in mentions.iter().enumerate() {
                            channel_hit_test(
                                ui,
                                &galley,
                                resp.rect.min,
                                *start,
                                *len,
                                span_index,
                                chan,
                                &mut on_channel_click,
                                &mut on_channel_menu,
                            );
                        }
                    } else {
                        ui.separator();
                        ui.weak("(no topic)");
                    }
                },
                &self.sessions[si].channels[idx].transcript,
                crate::fonts::resolved_bold_family(ui).as_ref(),
                &prefs,
                &group_opts,
                nick_click,
                nick_menu,
                channel_click,
                channel_menu,
            );

            if self.ui.show_users {
                ui.separator();

                // Right: user list, sorted mIRC-style (status modes first,
                // then alphabetical). Double-click a name (other than
                // ourselves) to open a direct-message tab with that user;
                // right-click for the mIRC-style context menu (Message /
                // Whois / CTCP / Op / Voice).
                //
                // Width: whatever's actually left after the transcript
                // column + separator, not the `user_w` budget msg_w was
                // computed from — that budget only needs to be a close
                // estimate (so the column reads as ~160px), while this must
                // be exact, or the box's right edge (and its rounded corner)
                // overflows past the window.
                let user_w = ui.available_width();
                // The display order is cached as indices into `ch.users` and
                // only recomputed when membership changes — the staleness
                // check lives in the engine (`refresh_user_sort`) rather
                // than being repeated here. Borrowed, not cloned: the rest
                // of this view only reads `self`, so the cache never has to
                // be copied out of it.
                self.refresh_user_sort(si, idx);
                let sorted: &[u32] = self
                    .sessions
                    .get(si)
                    .and_then(|s| s.channels.get(idx))
                    .map_or(&[], |ch| ch.sorted_users_cache.as_slice());
                Self::channel_panel_virtual(
                    ui,
                    &format!(
                        "channel_users_scroll_{}_{}",
                        self.sessions[si].id.get(),
                        self.sessions[si].channels[idx].id.get()
                    ),
                    user_w,
                    full_h,
                    &format!("Users ({user_count})"),
                    false,
                    // Virtualized: only the rows actually on screen are laid
                    // out. A large channel (thousands of members) otherwise
                    // built a widget and allocated a prefixed label for every
                    // member on every frame, most of them off-screen.
                    sorted.len(),
                    |ui, row| {
                        // Borrowed, not cloned: this row and everything it
                        // reads live in `self`, which the whole nick list
                        // only ever reads (every action is deferred into
                        // `user_action` and applied after the render).
                        // `label` still allocates — it's a new string, the
                        // status prefix plus the nick.
                        let Some(user) = self
                            .sessions
                            .get(si)
                            .and_then(|s| s.channels.get(idx))
                            .and_then(|ch| ch.users.get(sorted[row] as usize))
                        else {
                            return;
                        };
                        let (nick, modes) = (&user.nick, &user.modes);
                        let label = user.display_with(&self.sessions[si].prefix_table);
                        {
                            // IRCv3 away-notify: away members are dimmed,
                            // and the tooltip says so and names the account
                            let text = if user.away {
                                egui::RichText::new(&label).weak()
                            } else {
                                egui::RichText::new(&label)
                            };
                            let mut resp = crate::theme::selectable(ui, false, text);
                            if let Some(tip) = member_tooltip(user.away, user.account.as_deref()) {
                                resp = resp.on_hover_text(tip);
                            }
                            if resp.double_clicked() && !nick.eq_ignore_ascii_case(&me) {
                                // Deferred, like every other nick-list action:
                                // the transcript beside this list is borrowed
                                // from `self` for the whole render.
                                user_action = Some(UserCtxAction::Dm(nick.clone()));
                            }
                            resp.context_menu(|ui| {
                                if ui.button("Message").clicked() {
                                    user_action = Some(UserCtxAction::Dm(nick.clone()));
                                }
                                if ui.button("Notice").clicked() {
                                    user_action = Some(UserCtxAction::Notice(nick.clone()));
                                }
                                if ui.button("Whois").clicked() {
                                    user_action = Some(UserCtxAction::Whois(nick.clone()));
                                }
                                if ui.button("Who").clicked() {
                                    user_action = Some(UserCtxAction::Who(nick.clone()));
                                }
                                ui.separator();
                                ui.menu_button("CTCP", |ui| {
                                    if ui.button("Ping").clicked() {
                                        user_action =
                                            Some(UserCtxAction::Ctcp(nick.clone(), "PING"));
                                    }
                                    if ui.button("Time").clicked() {
                                        user_action =
                                            Some(UserCtxAction::Ctcp(nick.clone(), "TIME"));
                                    }
                                    if ui.button("Version").clicked() {
                                        user_action =
                                            Some(UserCtxAction::Ctcp(nick.clone(), "VERSION"));
                                    }
                                });
                                ui.separator();
                                // Moderation items are gated on our own
                                // status in the channel (ops may op/kick/ban,
                                // half-ops may voice/kick) and on the
                                // target's status for the Op/Deop and
                                // Voice/Devoice toggles — the rest are
                                // grayed out.
                                let item_ok = |item: ModItem| {
                                    moderation_item_enabled(item, &table, &my_modes, modes)
                                };
                                if ui
                                    .add_enabled(item_ok(ModItem::Op), egui::Button::new("Op"))
                                    .clicked()
                                {
                                    user_action = Some(UserCtxAction::Op {
                                        channel: name.clone(),
                                        nick: nick.clone(),
                                        add: true,
                                    });
                                }
                                if ui
                                    .add_enabled(item_ok(ModItem::Deop), egui::Button::new("Deop"))
                                    .clicked()
                                {
                                    user_action = Some(UserCtxAction::Op {
                                        channel: name.clone(),
                                        nick: nick.clone(),
                                        add: false,
                                    });
                                }
                                if ui
                                    .add_enabled(
                                        item_ok(ModItem::Voice),
                                        egui::Button::new("Voice"),
                                    )
                                    .clicked()
                                {
                                    user_action = Some(UserCtxAction::Voice {
                                        channel: name.clone(),
                                        nick: nick.clone(),
                                        add: true,
                                    });
                                }
                                if ui
                                    .add_enabled(
                                        item_ok(ModItem::Devoice),
                                        egui::Button::new("Devoice"),
                                    )
                                    .clicked()
                                {
                                    user_action = Some(UserCtxAction::Voice {
                                        channel: name.clone(),
                                        nick: nick.clone(),
                                        add: false,
                                    });
                                }
                                ui.separator();
                                if ui
                                    .add_enabled(item_ok(ModItem::Kick), egui::Button::new("Kick"))
                                    .clicked()
                                {
                                    user_action = Some(UserCtxAction::Kick {
                                        channel: name.clone(),
                                        nick: nick.clone(),
                                    });
                                }
                                if ui
                                    .add_enabled(item_ok(ModItem::Ban), egui::Button::new("Ban"))
                                    .clicked()
                                {
                                    user_action = Some(UserCtxAction::Ban {
                                        channel: name.clone(),
                                        nick: nick.clone(),
                                    });
                                }
                                if ui
                                    .add_enabled(
                                        item_ok(ModItem::Unban),
                                        egui::Button::new("Unban"),
                                    )
                                    .clicked()
                                {
                                    user_action = Some(UserCtxAction::Unban {
                                        channel: name.clone(),
                                        nick: nick.clone(),
                                    });
                                }
                            });
                        }
                    },
                );
            }
        });
        if let Some(act) = user_action {
            self.apply_user_context(si, act);
        }
        if let Some(nick) = clicked_nick {
            self.insert_nick_into_input(&nick);
        }
        if let Some(chan) = join_channel
            .or(join_channel_dbl)
            .or(header_join)
            .or(header_join_dbl)
        {
            self.join_channel(&chan);
        }
    }

    /// Render a private-message tab: a full-width transcript for `nick`.
    fn ui_private_tab(&mut self, ui: &mut egui::Ui, si: usize, idx: usize) {
        let Some(dm) = self.sessions.get(si).and_then(|s| s.dms.get(idx)) else {
            return;
        };
        let nick = dm.nick.clone();
        let prefs = crate::render::render_prefs(self, ui);
        let tab = Tab::Private(self.sessions[si].id, self.sessions[si].dms[idx].id);
        let group_opts = crate::render::group_opts(self, &tab);

        // WHOIS/WHOWAS/WHO results (RFC 2812 §3.4.1/§3.4.2/§3.6.3) — shown
        // here when a query was asked from this DM; see `who_whois_panels`.
        who_whois_panels(self, ui, si, tab);
        // below the card, as in a channel tab
        let full_h = ui.available_height();

        let mut user_action: Option<UserCtxAction> = None;
        let mut clicked_nick: Option<String> = None;
        let mut join_channel: Option<String> = None;
        let mut join_channel_dbl: Option<String> = None;
        let nick_menu =
            |ui: &mut egui::Ui, nick: &str| nick_transcript_menu(ui, nick, &mut user_action);
        let nick_click = |nick: &str| clicked_nick = Some(nick.to_string());
        let channel_click = |chan: &str| join_channel_dbl = Some(chan.to_string());
        let channel_menu =
            |ui: &mut egui::Ui, chan: &str| channel_transcript_menu(ui, chan, &mut join_channel);
        Self::channel_panel_rows(
            ui,
            &format!(
                "dm_scroll_{}_{}",
                self.sessions[si].id.get(),
                nick.to_lowercase()
            ),
            ui.available_width(),
            full_h,
            &format!("{nick} (DM)"),
            true,
            &self.sessions[si].dms[idx].transcript,
            crate::fonts::resolved_bold_family(ui).as_ref(),
            &prefs,
            &group_opts,
            nick_click,
            nick_menu,
            channel_click,
            channel_menu,
        );
        if let Some(act) = user_action {
            self.apply_user_context(si, act);
        }
        if let Some(nick) = clicked_nick {
            self.insert_nick_into_input(&nick);
        }
        if let Some(chan) = join_channel.or(join_channel_dbl) {
            self.join_channel(&chan);
        }
    }
}

/// The nick-list tooltip for a member's IRCv3 state, if there is any.
fn member_tooltip(away: bool, account: Option<&str>) -> Option<String> {
    match (away, account) {
        (false, None) => None,
        (true, None) => Some("Away".into()),
        (false, Some(a)) => Some(format!("Logged in as {a}")),
        (true, Some(a)) => Some(format!("Away · logged in as {a}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::*;

    #[test]
    fn channel_topic_bar_renders_mirc_colors() {
        eframe::egui::__run_test_ui(|ui| {
            let mut app = IrcApp::for_test();
            app.route_line(":tester!t@host JOIN #test\r\n");
            app.sessions[0].channels[0].topic = "\u{3}16#chan\u{3} \u{2}bold\u{2}".to_string();
            app.ui_channel_tab(ui, 0, 0);
        });
    }

    #[test]
    fn channel_user_list_context_menu_renders_without_panic() {
        eframe::egui::__run_test_ui(|ui| {
            let mut app = IrcApp::for_test();
            app.route_line(":tester!t@host JOIN #test\r\n");
            app.sessions[0].channels[0].users = vec![ChannelUser {
                modes: vec![],
                nick: "bob".into(),
                ..Default::default()
            }]
            .into();
            app.ui_channel_tab(ui, 0, 0);
        });
    }

    /// The nick list's cached display order, resolved to nicks. The cache holds
    /// indices into `users` rather than cloned members, so a test asserting on
    /// the order resolves them the same way the renderer does.
    fn sorted_nicks(ch: &oxchat_core::model::Channel) -> Vec<String> {
        ch.sorted_users_cache
            .iter()
            .filter_map(|&i| ch.users.get(i as usize))
            .map(|u| u.nick.clone())
            .collect()
    }

    #[test]
    fn sorted_users_cache_populates_on_a_channels_very_first_render() {
        // A freshly created channel starts at users_generation 0, so the cache's
        // own "last computed at" generation must NOT also start at 0 — or the
        // first render would trust the still-empty cache and render no users.
        use std::cell::RefCell;
        let mut app = IrcApp::for_test();
        app.route_line(":tester!t@host JOIN #test\r\n");
        app.sessions[0].channels[0].users = vec![ChannelUser {
            modes: vec![],
            nick: "bob".into(),
            ..Default::default()
        }]
        .into();
        let app_cell = RefCell::new(app);
        eframe::egui::__run_test_ui(|ui| {
            app_cell.borrow_mut().ui_channel_tab(ui, 0, 0);
        });
        let app = app_cell.borrow();
        let nicks = sorted_nicks(&app.sessions[0].channels[0]);
        assert_eq!(nicks, vec!["bob".to_string()]);
    }

    #[test]
    fn sorted_users_cache_refreshes_after_a_membership_change() {
        // Cached by Channel::users_generation instead of re-sorting every frame —
        // must reflect the new roster after a membership change, not the stale one.
        use std::cell::RefCell;
        let mut app = IrcApp::for_test();
        app.route_line(":tester!t@host JOIN #test\r\n");
        app.route_line(":alice!a@host JOIN #test\r\n");
        let app_cell = RefCell::new(app);
        eframe::egui::__run_test_ui(|ui| {
            app_cell.borrow_mut().ui_channel_tab(ui, 0, 0);
        });
        {
            let app = app_cell.borrow();
            let nicks_after_first_render = sorted_nicks(&app.sessions[0].channels[0]);
            assert!(nicks_after_first_render.contains(&"alice".to_string()));
            assert!(!nicks_after_first_render.contains(&"bob".to_string()));
        }

        app_cell
            .borrow_mut()
            .route_line(":bob!b@host JOIN #test\r\n");
        eframe::egui::__run_test_ui(|ui| {
            app_cell.borrow_mut().ui_channel_tab(ui, 0, 0);
        });
        let app = app_cell.borrow();
        let nicks_after_second_render = sorted_nicks(&app.sessions[0].channels[0]);
        assert!(
        nicks_after_second_render.contains(&"bob".to_string()),
        "cache should refresh after a JOIN changed membership, got {nicks_after_second_render:?}"
    );
    }

    /// The channel header (name/modes/topic strip) is scoped to the transcript
    /// column, not the whole central panel — it sits to the left of the nick
    /// list's own "Users (N)" header, both boxed, mIRC-style.
    #[test]
    fn channel_header_fills_its_own_column_not_the_whole_panel() {
        use std::cell::Cell;
        // The default headless test ui has an unbounded width, which would let
        // the header shrink-wrap instead of stretching — bind it to a concrete
        // panel width first, as the real `CentralPanel` bounds `ui_channel_tab`.
        let total_w = 900.0f32;
        let user_w = 160.0f32;
        let header_w: Cell<f32> = Cell::new(f32::NAN);
        // Read back from the same `ui.spacing()` the closure below sizes from,
        // not an independently hardcoded copy — this test never calls
        // `theme::apply`, so its default Style's spacing is what actually governs.
        let separator_w: Cell<f32> = Cell::new(f32::NAN);
        eframe::egui::__run_test_ui(|ui| {
            ui.allocate_ui_with_layout(
                eframe::egui::vec2(total_w, 400.0),
                eframe::egui::Layout::top_down(eframe::egui::Align::Min),
                |ui| {
                    separator_w.set(6.0 + ui.spacing().item_spacing.x * 2.0);
                    let msg_w = (total_w - user_w - separator_w.get()).max(120.0);
                    ui.allocate_ui_with_layout(
                        eframe::egui::vec2(msg_w, 80.0),
                        eframe::egui::Layout::top_down(eframe::egui::Align::Min),
                        |ui| {
                            IrcApp::channel_header(ui, |ui| {
                                ui.strong("#test");
                            });
                            header_w.set(ui.min_rect().width());
                        },
                    );
                },
            );
        });
        let msg_w = (total_w - user_w - separator_w.get()).max(120.0);
        assert!(
            (header_w.get() - msg_w).abs() < 5.0,
            "column header should fill msg_w ({msg_w}), got {}",
            header_w.get()
        );
        assert!(
            header_w.get() < total_w - 100.0,
            "column header ({}) should be well narrower than the full panel ({total_w})",
            header_w.get()
        );
    }

    /// A fixed 160px `user_w` passed straight to `channel_panel` could exceed
    /// what's left after `msg_w.max(120.0) + separator` on a narrow window (the
    /// app's enforced minimum, 480px with a sidebar up to 260px, can get close),
    /// which panics in `allocate_ui_with_layout`'s non-negative-size assert. The
    /// nick-list panel now sizes to whatever width is actually left, so it can
    /// only shrink to fit — checked via consumed width, not an absolute screen
    /// position, which `__run_test_ui`'s default `CentralPanel` margin would skew.
    /// A WHOIS card above the transcript takes height from it: the newest
    /// line must stay visible above the input bar instead of being pushed
    /// below the panel's visible area by the card's height.
    #[test]
    fn a_whois_card_keeps_the_newest_channel_line_in_view() {
        let mut app = IrcApp::for_test();
        app.route_line(":tester!t@host JOIN #test\r\n");
        for i in 0..100 {
            app.route_line(&format!(":bob!b@host PRIVMSG #test :line {i}\r\n"));
        }
        app.route_line(":bob!b@host PRIVMSG #test :the newest line\r\n");
        let tab = Tab::Channel(app.sessions[0].id, app.sessions[0].channels[0].id);
        app.activate_tab(tab);
        app.sessions[0].who_target = Some(tab);
        app.sessions[0].last_whois = Some(oxchat_core::model::WhoisInfo {
            nick: "bob".into(),
            user: "b".into(),
            host: "host".into(),
            realname: "Bob".into(),
            channels: "#test".into(),
            idle_secs: Some(5),
            ..Default::default()
        });
        let ctx = test_ctx();
        let mut out = channel_frame(&mut app, &ctx, vec![]);
        for _ in 0..3 {
            out = channel_frame(&mut app, &ctx, vec![]);
        }
        assert!(
            crate::render::transcript::tests::text_visible(&out, "the newest line"),
            "the newest line is hidden below the panel"
        );
    }

    #[test]
    fn channel_tab_users_panel_never_exceeds_a_narrow_available_width() {
        use std::cell::{Cell, RefCell};
        for total_w in [700.0f32, 200.0f32] {
            let mut app = IrcApp::for_test();
            app.route_line(":tester!t@host JOIN #test\r\n");
            app.sessions[0].channels[0].users = vec![ChannelUser {
                modes: vec![],
                nick: "bob".into(),
                ..Default::default()
            }]
            .into();
            app.ui.show_users = true;
            // __run_test_ui requires `Fn`, not `FnMut`, hence the RefCell.
            let app_cell = RefCell::new(app);
            let consumed_w: Cell<f32> = Cell::new(f32::NAN);
            eframe::egui::__run_test_ui(|ui| {
                ui.set_min_height(400.0);
                let inner = ui.allocate_ui_with_layout(
                    eframe::egui::vec2(total_w, 400.0),
                    eframe::egui::Layout::top_down(eframe::egui::Align::Min),
                    |ui| {
                        app_cell.borrow_mut().ui_channel_tab(ui, 0, 0);
                    },
                );
                consumed_w.set(inner.response.rect.width());
            });
            assert!(
                consumed_w.get() <= total_w + 1.0,
                "consumed width ({}) overflowed the allocated width ({total_w})",
                consumed_w.get()
            );
        }
    }

    #[test]
    fn double_clicking_a_nick_opens_a_dm() {
        // The transcript is borrowed from `self` for the whole render, so this
        // double-click can't call back into `&mut self` and must go through the
        // same deferred `UserCtxAction` path as every other nick-list action.
        let mut app = IrcApp::for_test();
        let _cmd_rx = wire_conn(&mut app);
        app.route_line(":tester!t@host JOIN #test\r\n");
        app.route_line(":alice!a@host JOIN #test\r\n");
        assert!(app.sessions[0].dms.is_empty(), "no DM open to begin with");

        let ctx = test_ctx();
        channel_frame(&mut app, &ctx, Vec::new());
        channel_frame(&mut app, &ctx, Vec::new());

        // The users panel is the right-hand 160px column. Sweep its rows rather
        // than pinning one coordinate, so a padding change can't quietly turn
        // this into a test that clicks empty space.
        //
        // Each attempt runs at its own timestamp, far apart from the last:
        // egui chains clicks across frames, so a miss at a different position
        // just before would otherwise turn this one into a triple-click.
        let x = 800.0 - 152.0;
        let mut opened = false;
        let mut t = 0.0;
        for step in 0..16 {
            let y = 40.0 + step as f32 * 10.0;
            t += 10.0;
            channel_frame_at(&mut app, &ctx, double_click_at(eframe::egui::pos2(x, y)), t);
            if app.sessions[0].dms.iter().any(|d| d.nick == "alice") {
                opened = true;
                break;
            }
        }
        assert!(
            opened,
            "double-clicking alice in the nick list should open a DM; dms = {:?}",
            app.sessions[0]
                .dms
                .iter()
                .map(|d| d.nick.as_str())
                .collect::<Vec<_>>()
        );
    }
}
