//! Transcript rendering, and the per-frame options every transcript view
//! is rendered with.

use eframe::egui;
use oxchat_core::app::IrcApp;
use oxchat_core::format::{fold_str, RenderPrefs};
use oxchat_core::model::{tab_session, Tab};
use oxchat_core::transcript::rows::GroupOpts;

pub mod grouped;
pub mod transcript;

/// The render preferences for this frame: timestamp format and timezone from
/// settings, dark/light from the resolved theme.
///
/// Built per frame rather than cached because the theme is resolved per frame
/// (System mode follows the OS), and it is three field reads.
pub fn render_prefs(app: &IrcApp, ui: &egui::Ui) -> RenderPrefs {
    RenderPrefs {
        time_display: app.ui.time_display,
        utc_offset_secs: app.ui.utc_offset_secs,
        dark: ui.visuals().dark_mode,
    }
}
/// How many seconds apart two messages from the same author may be and
/// still share one grouped-transcript author header.
const GROUP_WINDOW_SECS: i64 = 300;
/// The grouping options for rendering `tab`'s transcript this frame:
/// density from Settings, the viewer's own (already-folded) nick for
/// mention highlighting, and the "New messages" divider boundary if one is
/// latched for this exact tab (see `UiState::unread_mark`).
///
/// `tab_panels::channel_panel_with_header_rows` and the server-log view have
/// no `&self`, so each caller (which has `&IrcApp`) builds this once per
/// frame and passes it in, same as [`render_prefs`].
pub fn group_opts(app: &IrcApp, tab: &Tab) -> GroupOpts {
    let (me_folded, casemapping) = tab_session(tab)
        .and_then(|sid| app.session(sid))
        .map(|s| {
            (
                fold_str(&s.current_nick, s.casemapping_mode()),
                s.casemapping_mode(),
            )
        })
        .unwrap_or_default();
    let unread_mark = app
        .ui
        .unread_mark
        .as_ref()
        .filter(|(t, _)| t == tab)
        .map(|(_, abs)| *abs);
    GroupOpts {
        density: app.ui.transcript_density,
        utc_offset_secs: app.ui.utc_offset_secs,
        group_window_secs: GROUP_WINDOW_SECS,
        me_folded,
        casemapping,
        unread_mark,
    }
}

#[cfg(test)]
mod layout_table_parity_tests {
    use eframe::egui;
    use oxchat_core::config::TranscriptDensity;
    use oxchat_core::transcript::rows::GroupOpts;
    use oxchat_core::transcript::Transcript;

    use super::grouped::{GroupedLayoutCache, RowMetrics};
    use super::transcript::TranscriptLayoutCache;

    /// Both transcript renderers share one `HeightTable` for their prefix-
    /// sum/total-height arithmetic (`render::transcript::HeightTable`).
    /// This pins that sharing: given a transcript where every row
    /// corresponds to exactly one message (plain same-day, same-author
    /// chat, so Modern's grouping only changes Head-vs-Cont, never the row
    /// COUNT — see `rows::continues_group`), and the same explicit heights
    /// fed to both caches, `total_height`/`offset_before`/`index_at` must
    /// agree index-for-index between the Classic and Modern caches —
    /// regardless of how differently each one estimates an unmeasured
    /// row's height, since `set_height` overwrites that estimate before
    /// either assertion runs.
    #[test]
    fn classic_and_grouped_height_tables_agree_once_measured() {
        let mut t = Transcript::default();
        for i in 0..12i64 {
            t.chat(1_000 + i * 5, "alice", &format!("message {i}"));
        }
        let font = egui::FontId::monospace(12.0);
        let heights: Vec<f32> = (0..12).map(|i| 14.0 + (i % 5) as f32 * 3.0).collect();

        let mut classic = TranscriptLayoutCache::default();
        classic.prepare(&t, 400.0, 10.0, &font);
        for (i, h) in heights.iter().enumerate() {
            classic.set_height(i, *h);
        }
        classic.sync();

        let opts = GroupOpts {
            density: TranscriptDensity::Modern,
            utc_offset_secs: 0,
            group_window_secs: 300,
            me_folded: String::new(),
            casemapping: 0,
            unread_mark: None,
        };
        let metrics = RowMetrics::estimate(10.0);
        let mut grouped = GroupedLayoutCache::default();
        grouped.prepare(&t, &opts, 400.0, metrics, &font);
        for (i, h) in heights.iter().enumerate() {
            grouped.set_height(i, *h);
        }
        grouped.sync();

        assert_eq!(
            classic.total_height(),
            grouped.total_height(),
            "total height disagreed once both caches held the same explicit row heights"
        );
        for i in 0..=heights.len() {
            assert_eq!(
                classic.offset_before(i),
                grouped.offset_before(i),
                "offset_before({i}) disagreed"
            );
        }
        let total = classic.total_height();
        for offset in [-5.0, 0.0, total * 0.25, total * 0.5, total, total + 50.0] {
            assert_eq!(
                classic.index_at(offset),
                grouped.index_at(offset),
                "index_at({offset}) disagreed"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::*;

    #[test]
    #[ignore = "offline headless frame workload; run in release mode"]
    fn performance_transcript_frames() {
        use eframe::egui;
        use std::time::Instant;
        for density in [TranscriptDensity::Classic, TranscriptDensity::Modern] {
            let ctx = test_ctx();
            let mut app = IrcApp::for_test();
            app.ui.transcript_density = density;
            app.ensure_channel("#bench", "tester");
            for i in 0..5000 {
                app.sessions[0].channels[0].transcript.chat(
                    i,
                    "peer",
                    "A wrapped message with #channel and formatting: \u{2}bold\u{2} text.",
                );
            }
            let mut samples = Vec::new();
            for frame in 0..320 {
                let start = Instant::now();
                let output = ctx.test_frame(screen_input(1000.0, 700.0), |ui| {
                    egui::CentralPanel::default().show(ui, |ui| app.ui_channel_tab(ui, 0, 0));
                });
                std::hint::black_box(output);
                if frame >= 20 {
                    samples.push(start.elapsed());
                }
                app.sessions[0].channels[0].transcript.chat(
                    5000 + frame,
                    "peer",
                    "Next message at the scrollback cap",
                );
            }
            samples.sort();
            eprintln!(
                "{density:?} full transcript with arrivals, headless CPU frame p95 {:?}, p99 {:?}",
                samples[samples.len() * 95 / 100],
                samples[samples.len() * 99 / 100]
            );
        }
    }

    /// The text a frame put on the clipboard, or `""` if it copied nothing.
    fn copied_text(output: &eframe::egui::FullOutput) -> String {
        output
            .platform_output
            .commands
            .iter()
            .find_map(|command| match command {
                eframe::egui::OutputCommand::CopyText(text) => Some(text.clone()),
                _ => None,
            })
            .unwrap_or_default()
    }

    /// A channel filled to exactly the scrollback cap, so the very next
    /// message to arrive drops one off the front.
    fn seed_capped_channel(app: &mut IrcApp) {
        app.ensure_channel("#test", "tester");
        let t = &mut app.sessions[0].channels[0].transcript;
        for i in 0..oxchat_core::transcript::MAX_TRANSCRIPT_LINES {
            t.chat(1_000, "alice", &format!("message {i:04}"));
        }
        assert_eq!(t.dropped(), 0, "seeding must fill the cap, not exceed it");
    }

    /// Regression: a reader scrolled up in a busy channel must stay put. Past
    /// `MAX_TRANSCRIPT_LINES`, each arriving message drops one off the FRONT,
    /// shifting every row's coordinates up by one — but the scroll offset egui
    /// keeps is a plain pixel distance from the top, so nothing tells it the
    /// column moved and the view drifts toward the bottom.
    fn scrolled_up_reader_holds_position(density: TranscriptDensity) {
        let mut app = IrcApp::for_test();
        app.ui.transcript_density = density;
        seed_capped_channel(&mut app);

        let ctx = test_ctx();
        channel_frame(&mut app, &ctx, Vec::new());
        channel_frame(&mut app, &ctx, Vec::new());

        // egui smooths a wheel event out over several frames, hence the loop.
        let over_transcript = eframe::egui::pos2(300.0, 300.0);
        for _ in 0..10 {
            channel_frame(&mut app, &ctx, wheel_at(over_transcript, 40.0));
        }
        let settled = settle(&mut app, &ctx, "message ");
        let visible = painted_lines(&settled, "message ");
        assert!(
            visible.len() > 2,
            "{density:?}: nothing recognisable was painted to hold in place"
        );
        let (y_before, line) = visible[visible.len() / 2].clone();
        let newest = format!(
            "message {:04}",
            oxchat_core::transcript::MAX_TRANSCRIPT_LINES - 1
        );
        assert!(
            !visible.iter().any(|(_, text)| text.contains(&newest)),
            "{density:?}: the wheel never took the view off the tail, so this \
         would pass without holding anything in place"
        );

        // Every one of these drops a message off the front; the reader isn't
        // asking to follow any of them.
        for i in 0..60 {
            app.sessions[0].channels[0]
                .transcript
                .chat(2_000, "bob", &format!("live {i:04}"));
            channel_frame(&mut app, &ctx, Vec::new());
        }
        assert_eq!(
            app.sessions[0].channels[0].transcript.dropped(),
            60,
            "the scrollback cap should have dropped one message per arrival"
        );

        let after = channel_frame(&mut app, &ctx, Vec::new());
        let y_after = painted_lines(&after, "message ")
            .into_iter()
            .find(|(_, text)| *text == line)
            .map_or_else(
                || {
                    panic!(
                        "{density:?}: {line:?} was pushed out of view entirely by 60 \
                 incoming messages; the viewport now starts at {:?}",
                        painted_lines(&after, "message ").first()
                    )
                },
                |(y, _)| y,
            );
        assert!(
            (y_after - y_before).abs() <= 1.0,
            "{density:?}: {line:?} slid from y={y_before} to y={y_after} while 60 \
         messages arrived — a reader who scrolled up loses their place"
        );
    }

    /// The other half of [`scrolled_up_reader_holds_position`]: a reader who has
    /// NOT scrolled up must still be carried along by arriving messages. Holding
    /// a position and following the tail pull the same offset in opposite
    /// directions, so the correction must recognize a `stick_to_bottom` area and
    /// keep out of egui's own bottom-pinning rather than fight it.
    fn reader_at_the_tail_still_follows_it(density: TranscriptDensity) {
        let mut app = IrcApp::for_test();
        app.ui.transcript_density = density;
        seed_capped_channel(&mut app);

        let ctx = test_ctx();
        channel_frame(&mut app, &ctx, Vec::new());
        channel_frame(&mut app, &ctx, Vec::new());

        for i in 0..60 {
            app.sessions[0].channels[0]
                .transcript
                .chat(2_000, "bob", &format!("live {i:04}"));
            let out = channel_frame(&mut app, &ctx, Vec::new());
            // Checked every frame, not just after the burst: a stick_to_bottom
            // correction undone within the same ScrollArea::end shows up as a
            // one-frame flicker, not a persisted wrong position.
            //
            // Classic only, from the third arrival on: Modern re-derives its
            // whole row model on every cap drop (`RowModel::drift` ->
            // `Drift::Rebuild`), moving the tail slightly on every arrival —
            // expected, not what this test pins. The first arrival is skipped in
            // both densities since it opens a new author group, whose `Head`
            // row carries an extra nickname line in Modern.
            if density == TranscriptDensity::Classic && i > 1 {
                let want = format!("live {i:04}");
                let visible = painted_lines(&out, "live ");
                assert!(
                    visible.iter().any(|(_, text)| text.contains(&want)),
                    "{density:?}: {want:?} arrived but was not fully on screen \
                 in the frame that drew it — the view was tugged off the \
                 tail it was following. Painted: {:?}",
                    visible.last()
                );
            }
        }

        // Once the burst is over, the newest message must be on screen in both
        // densities, however many frames each renderer needed to get there.
        let out = settle(&mut app, &ctx, "live ");
        let visible = painted_lines(&out, "live ");
        assert!(
            visible.iter().any(|(_, text)| text.contains("live 0059")),
            "{density:?}: the newest message never made it on screen — the view \
         stopped following the tail. Last line painted: {:?}",
            visible.last()
        );
    }

    #[test]
    fn reader_at_the_tail_still_follows_it_in_a_classic_transcript() {
        reader_at_the_tail_still_follows_it(TranscriptDensity::Classic);
    }

    #[test]
    fn reader_at_the_tail_still_follows_it_in_a_grouped_transcript() {
        reader_at_the_tail_still_follows_it(TranscriptDensity::Modern);
    }

    #[test]
    fn scrolled_up_reader_holds_position_in_a_classic_transcript() {
        scrolled_up_reader_holds_position(TranscriptDensity::Classic);
    }

    #[test]
    fn scrolled_up_reader_holds_position_in_a_grouped_transcript() {
        scrolled_up_reader_holds_position(TranscriptDensity::Modern);
    }

    /// Right-click at `(x, y)` in a channel tab, let the popup's sizing pass
    /// finish, then click at the same +15/+15 inset `close_row_via_context_menu`
    /// established empirically — hitting "Join #newchan" if `(x, y)` landed on
    /// that mention, some other item if it landed on something else's menu, or
    /// nothing at all.
    fn try_click_transcript_menu_item(
        app: &mut IrcApp,
        ctx: &eframe::egui::Context,
        x: f32,
        y: f32,
    ) {
        channel_frame(app, ctx, right_click_at(eframe::egui::pos2(x, y)));
        channel_frame(app, ctx, Vec::new());
        channel_frame(app, ctx, click_at(eframe::egui::pos2(x + 15.0, y + 15.0)));
    }

    /// Sweep a channel tab's transcript area looking for the exact click rect of
    /// a `#newchan` mention in its one message, right-clicking and choosing
    /// "Join #newchan" each time, until `#newchan` actually gets joined (or the
    /// sweep is exhausted).
    fn sweep_for_channel_mention_join(app: &mut IrcApp, ctx: &eframe::egui::Context) -> bool {
        for y_step in 0..40 {
            let y = 20.0 + y_step as f32 * 6.0;
            for x_step in 0..50 {
                let x = x_step as f32 * 6.0;
                try_click_transcript_menu_item(app, ctx, x, y);
                if app.sessions[0]
                    .channels
                    .iter()
                    .any(|c| c.name.eq_ignore_ascii_case("#newchan"))
                {
                    return true;
                }
            }
        }
        false
    }

    /// End-to-end: right-clicking a `#newchan` mention inside a Classic-density
    /// transcript message offers "Join #newchan", and clicking it actually joins
    /// the channel — both the tab (`ensure_channel`) and the wire `JOIN`.
    #[test]
    fn right_click_channel_mention_in_classic_transcript_joins_it() {
        let mut app = IrcApp::for_test();
        let cmd_rx = wire_conn(&mut app);
        app.ensure_channel("#test", "tester");
        app.sessions[0].channels[0]
            .transcript
            .chat(0, "alice", "you must idle in #newchan please");
        assert_eq!(app.ui.transcript_density, TranscriptDensity::Classic);

        let ctx = test_ctx();
        channel_frame(&mut app, &ctx, Vec::new());

        let joined = sweep_for_channel_mention_join(&mut app, &ctx);
        assert!(
            joined,
            "right-clicking the #newchan mention and choosing Join never joined it"
        );
        let sent: Vec<_> = cmd_rx.try_iter().collect();
        assert!(
            sent.iter().any(|c| matches!(
                c,
                oxchat_core::conn::Command::Send(raw) if raw == "JOIN #newchan\r\n"
            )),
            "expected JOIN #newchan on the wire, got: {sent:?}"
        );
    }

    /// Same as [`right_click_channel_mention_in_classic_transcript_joins_it`],
    /// Modern (grouped) density: the message becomes a `Head` row, with the
    /// mention on the SECOND line, exercising `head_prefix_chars` rather than
    /// `body_start_chars`.
    #[test]
    fn right_click_channel_mention_in_grouped_transcript_joins_it() {
        let mut app = IrcApp::for_test();
        let cmd_rx = wire_conn(&mut app);
        app.ui.transcript_density = TranscriptDensity::Modern;
        app.ensure_channel("#test", "tester");
        app.sessions[0].channels[0]
            .transcript
            .chat(0, "alice", "you must idle in #newchan please");

        let ctx = test_ctx();
        channel_frame(&mut app, &ctx, Vec::new());

        let joined = sweep_for_channel_mention_join(&mut app, &ctx);
        assert!(
            joined,
            "right-clicking the #newchan mention and choosing Join never joined it \
         (grouped density)"
        );
        let sent: Vec<_> = cmd_rx.try_iter().collect();
        assert!(
            sent.iter().any(|c| matches!(
                c,
                oxchat_core::conn::Command::Send(raw) if raw == "JOIN #newchan\r\n"
            )),
            "expected JOIN #newchan on the wire, got: {sent:?}"
        );
    }

    /// [`sweep_for_channel_mention_join`]'s double-click counterpart: a channel
    /// mention joins straight away on a double-click, no menu involved. Each
    /// attempt runs at its own timestamp, far apart from the last, so a miss
    /// elsewhere in the sweep can never register a later hit as a triple-click.
    fn sweep_for_channel_mention_double_click_join(
        app: &mut IrcApp,
        ctx: &eframe::egui::Context,
    ) -> bool {
        let mut t = 0.0;
        for y_step in 0..40 {
            let y = 20.0 + y_step as f32 * 6.0;
            for x_step in 0..50 {
                let x = x_step as f32 * 6.0;
                t += 10.0;
                channel_frame_at(app, ctx, double_click_at(eframe::egui::pos2(x, y)), t);
                if app.sessions[0]
                    .channels
                    .iter()
                    .any(|c| c.name.eq_ignore_ascii_case("#newchan"))
                {
                    return true;
                }
            }
        }
        false
    }

    /// End-to-end: double-clicking a `#newchan` mention inside a Classic-density
    /// transcript message joins it directly, without going through the
    /// right-click "Join" menu.
    #[test]
    fn double_click_channel_mention_in_classic_transcript_joins_it() {
        let mut app = IrcApp::for_test();
        let cmd_rx = wire_conn(&mut app);
        app.ensure_channel("#test", "tester");
        app.sessions[0].channels[0]
            .transcript
            .chat(0, "alice", "you must idle in #newchan please");
        assert_eq!(app.ui.transcript_density, TranscriptDensity::Classic);

        let ctx = test_ctx();
        channel_frame(&mut app, &ctx, Vec::new());

        let joined = sweep_for_channel_mention_double_click_join(&mut app, &ctx);
        assert!(
            joined,
            "double-clicking the #newchan mention never joined it"
        );
        let sent: Vec<_> = cmd_rx.try_iter().collect();
        assert!(
            sent.iter().any(|c| matches!(
                c,
                oxchat_core::conn::Command::Send(raw) if raw == "JOIN #newchan\r\n"
            )),
            "expected JOIN #newchan on the wire, got: {sent:?}"
        );
    }

    /// Same as [`double_click_channel_mention_in_classic_transcript_joins_it`],
    /// Modern (grouped) density.
    #[test]
    fn double_click_channel_mention_in_grouped_transcript_joins_it() {
        let mut app = IrcApp::for_test();
        let cmd_rx = wire_conn(&mut app);
        app.ui.transcript_density = TranscriptDensity::Modern;
        app.ensure_channel("#test", "tester");
        app.sessions[0].channels[0]
            .transcript
            .chat(0, "alice", "you must idle in #newchan please");

        let ctx = test_ctx();
        channel_frame(&mut app, &ctx, Vec::new());

        let joined = sweep_for_channel_mention_double_click_join(&mut app, &ctx);
        assert!(
            joined,
            "double-clicking the #newchan mention never joined it (grouped density)"
        );
        let sent: Vec<_> = cmd_rx.try_iter().collect();
        assert!(
            sent.iter().any(|c| matches!(
                c,
                oxchat_core::conn::Command::Send(raw) if raw == "JOIN #newchan\r\n"
            )),
            "expected JOIN #newchan on the wire, got: {sent:?}"
        );
    }

    /// [`sweep_for_channel_mention_join`]'s counterpart for the topic bar: the
    /// header lays out name/modes/created/topic in one row near the top of the
    /// tab, so this sweeps a shallower `y` range across the row's full width.
    fn sweep_for_header_channel_mention_join(
        app: &mut IrcApp,
        ctx: &eframe::egui::Context,
    ) -> bool {
        for y_step in 0..10 {
            let y = 4.0 + y_step as f32 * 4.0;
            for x_step in 0..80 {
                let x = x_step as f32 * 5.0;
                try_click_transcript_menu_item(app, ctx, x, y);
                if app.sessions[0]
                    .channels
                    .iter()
                    .any(|c| c.name.eq_ignore_ascii_case("#newchan"))
                {
                    return true;
                }
            }
        }
        false
    }

    /// [`sweep_for_header_channel_mention_join`]'s double-click counterpart,
    /// same relationship as [`sweep_for_channel_mention_double_click_join`] has
    /// to [`sweep_for_channel_mention_join`].
    fn sweep_for_header_channel_mention_double_click_join(
        app: &mut IrcApp,
        ctx: &eframe::egui::Context,
    ) -> bool {
        let mut t = 0.0;
        for y_step in 0..10 {
            let y = 4.0 + y_step as f32 * 4.0;
            for x_step in 0..80 {
                let x = x_step as f32 * 5.0;
                t += 10.0;
                channel_frame_at(app, ctx, double_click_at(eframe::egui::pos2(x, y)), t);
                if app.sessions[0]
                    .channels
                    .iter()
                    .any(|c| c.name.eq_ignore_ascii_case("#newchan"))
                {
                    return true;
                }
            }
        }
        false
    }

    /// End-to-end: right-clicking a `#newchan` mention dropped into the
    /// channel's topic (shown in the boxed header above the transcript) offers
    /// "Join #newchan", and clicking it actually joins the channel.
    #[test]
    fn right_click_channel_mention_in_topic_header_joins_it() {
        let mut app = IrcApp::for_test();
        let cmd_rx = wire_conn(&mut app);
        app.ensure_channel("#test", "tester");
        app.sessions[0].channels[0].topic = "see also #newchan for the good stuff".into();

        let ctx = test_ctx();
        channel_frame(&mut app, &ctx, Vec::new());

        let joined = sweep_for_header_channel_mention_join(&mut app, &ctx);
        assert!(
            joined,
            "right-clicking the #newchan mention in the topic bar and choosing \
         Join never joined it"
        );
        let sent: Vec<_> = cmd_rx.try_iter().collect();
        assert!(
            sent.iter().any(|c| matches!(
                c,
                oxchat_core::conn::Command::Send(raw) if raw == "JOIN #newchan\r\n"
            )),
            "expected JOIN #newchan on the wire, got: {sent:?}"
        );
    }

    /// Same as [`right_click_channel_mention_in_topic_header_joins_it`], but
    /// double-clicking the mention instead of using the right-click menu.
    #[test]
    fn double_click_channel_mention_in_topic_header_joins_it() {
        let mut app = IrcApp::for_test();
        let cmd_rx = wire_conn(&mut app);
        app.ensure_channel("#test", "tester");
        app.sessions[0].channels[0].topic = "see also #newchan for the good stuff".into();

        let ctx = test_ctx();
        channel_frame(&mut app, &ctx, Vec::new());

        let joined = sweep_for_header_channel_mention_double_click_join(&mut app, &ctx);
        assert!(
            joined,
            "double-clicking the #newchan mention in the topic bar never joined it"
        );
        let sent: Vec<_> = cmd_rx.try_iter().collect();
        assert!(
            sent.iter().any(|c| matches!(
                c,
                oxchat_core::conn::Command::Send(raw) if raw == "JOIN #newchan\r\n"
            )),
            "expected JOIN #newchan on the wire, got: {sent:?}"
        );
    }

    /// Mark only *part* of a transcript line, right-click it, and exactly that
    /// part must land on the clipboard — marking a whole label can't distinguish
    /// "copied the marking" from "copied the whole line the caret sits on",
    /// since egui's `selected_text()` treats a collapsed (empty) range as "copy
    /// everything" and returns the full `galley.text()`. A strict substring is
    /// what makes the two cases tell themselves apart.
    ///
    /// The right-click is delivered as press/release in separate passes with the
    /// button held across a few in between — `right_click_at`'s single-pass
    /// coalescing dodges egui's held-button collapse path and let a broken build
    /// pass against this same regression on a real machine.
    #[test]
    fn right_clicking_a_partial_marking_copies_only_the_marked_part() {
        let mut app = IrcApp::for_test();
        app.ensure_channel("#test", "tester");
        app.sessions[0].channels[0].transcript.chat(
            1_000,
            "bob",
            "AAAAAAAAAA BBBBBBBBBB CCCCCCCCCC DDDDDDDDDD EEEEEEEEEE",
        );

        let ctx = test_ctx();
        channel_frame(&mut app, &ctx, Vec::new());
        let settled = channel_frame(&mut app, &ctx, Vec::new());

        let (rect, full_line) = settled
            .shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                eframe::egui::Shape::Text(text) if text.galley.text().contains("AAAAAAAAAA") => {
                    Some((
                        eframe::egui::Rect::from_min_size(text.pos, text.galley.size()),
                        text.galley.text().to_string(),
                    ))
                }
                _ => None,
            })
            .expect("the test line was never painted");

        // A drag across the middle of the line only — never its full width, so
        // "the marked part" and "the whole line" are different strings.
        use eframe::egui::{Event, Modifiers, PointerButton};
        let y = rect.center().y;
        let start = eframe::egui::pos2(rect.left() + rect.width() * 0.35, y);
        let end = eframe::egui::pos2(rect.left() + rect.width() * 0.65, y);

        drag_in_channel(&mut app, &ctx, start, end);

        let click_pos = eframe::egui::pos2(rect.left() + rect.width() * 0.5, y);
        let gesture = [
            vec![
                Event::PointerMoved(click_pos),
                Event::PointerButton {
                    pos: click_pos,
                    button: PointerButton::Secondary,
                    pressed: true,
                    modifiers: Modifiers::default(),
                },
            ],
            // Held.
            Vec::new(),
            Vec::new(),
            vec![Event::PointerButton {
                pos: click_pos,
                button: PointerButton::Secondary,
                pressed: false,
                modifiers: Modifiers::default(),
            }],
            Vec::new(),
        ];
        // Whichever pass wrote to the clipboard counts — pinning a specific pass
        // would just assert an implementation detail of when the copy fires.
        let copied = gesture
            .into_iter()
            .filter_map(|events| {
                let text = copied_text(&channel_frame(&mut app, &ctx, events));
                (!text.is_empty()).then_some(text)
            })
            .next()
            .unwrap_or_default();

        assert!(
            !copied.is_empty(),
            "right-clicking a marking copied nothing"
        );
        assert_ne!(
            copied, full_line,
            "copied the WHOLE line instead of the marked part — the marking was \
         collapsed to a caret by the right-click itself, and egui's \
         empty-range 'copy everything' path took over"
        );
        assert!(
            full_line.contains(copied.trim()),
            "copied {copied:?}, which isn't even part of the marked line {full_line:?}"
        );
    }

    /// With nothing marked, a right-click in the transcript must leave the
    /// clipboard alone — the easy way to get this wrong is silently replacing
    /// whatever the user had copied earlier, every time they open a menu.
    #[test]
    fn right_clicking_with_nothing_marked_copies_nothing() {
        let mut app = IrcApp::for_test();
        app.ensure_channel("#test", "tester");
        app.sessions[0].channels[0]
            .transcript
            .chat(1_000, "bob", "NOTHING-IS-MARKED-HERE");

        let ctx = test_ctx();
        channel_frame(&mut app, &ctx, Vec::new());
        let settled = channel_frame(&mut app, &ctx, Vec::new());

        let pos = settled
            .shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                eframe::egui::Shape::Text(text)
                    if text.galley.text().contains("NOTHING-IS-MARKED") =>
                {
                    Some(eframe::egui::Rect::from_min_size(text.pos, text.galley.size()).center())
                }
                _ => None,
            })
            .expect("the test line was never painted");

        use eframe::egui::{Event, Modifiers, PointerButton};
        let gesture = [
            vec![
                Event::PointerMoved(pos),
                Event::PointerButton {
                    pos,
                    button: PointerButton::Secondary,
                    pressed: true,
                    modifiers: Modifiers::default(),
                },
            ],
            Vec::new(),
            vec![Event::PointerButton {
                pos,
                button: PointerButton::Secondary,
                pressed: false,
                modifiers: Modifiers::default(),
            }],
            Vec::new(),
        ];
        for events in gesture {
            let copied = copied_text(&channel_frame(&mut app, &ctx, events));
            assert!(
                copied.is_empty(),
                "right-clicking with nothing marked copied {copied:?}"
            );
        }
    }

    /// Regression: a marking on a message since scrolled off the top of a live,
    /// virtualized transcript must never make a later right-click copy some
    /// unrelated, still-visible line.
    ///
    /// Only the visible slice of rows (`first..last`) is added to the `Ui`, and
    /// stick-to-bottom keeps sliding that window down as messages arrive.
    /// Without a row `Label` id tied to the message's own stable index, it got
    /// egui's positional auto-id ("the Nth widget this pass") instead — so as
    /// the window slid, "the Nth widget" became a different message every
    /// frame, and `LabelSelectionState` (which tracks a marking by widget id)
    /// kept seeing *a* widget at that id and never noticed the original message
    /// had gone missing. A stale marking silently rebound to a neighbor forever,
    /// and a right-click copied whatever it last rebound to.
    ///
    /// With row ids salted with the message's own stable index, a message no
    /// longer in `first..last` just isn't rendered — so `LabelSelectionState`
    /// correctly deselects, and a right-click afterward copies nothing.
    #[test]
    fn secondary_click_after_the_marked_line_scrolls_away_copies_nothing() {
        let mut app = IrcApp::for_test();
        app.ensure_channel("#test", "tester");
        {
            let t = &mut app.sessions[0].channels[0].transcript;
            // More than a 600px viewport holds, so the transcript is actually
            // virtualized (`first > 0`).
            for i in 0..200 {
                t.chat(1_000 + i, "alice", &format!("filler {i:03}"));
            }
            t.chat(1_500, "bob", "TARGET-PAYLOAD-MARK-ME");
        }

        let ctx = test_ctx();
        channel_frame(&mut app, &ctx, Vec::new());
        let settled = channel_frame(&mut app, &ctx, Vec::new());

        let target_rect = |out: &eframe::egui::FullOutput| {
            painted_text(out, |text| text.contains("TARGET-PAYLOAD")).map(|(rect, _)| rect)
        };
        let rect = target_rect(&settled).expect("TARGET-PAYLOAD-MARK-ME was never painted");

        let start = rect.left_center() + eframe::egui::vec2(2.0, 0.0);
        let end = rect.right_center() - eframe::egui::vec2(2.0, 0.0);

        // Drag out a marking across the target line.
        drag_in_channel(&mut app, &ctx, start, end);
        assert!(
            ctx.with_plugin(
                |s: &mut eframe::egui::text_selection::LabelSelectionState| s.has_selection()
            )
            .unwrap_or(false),
            "dragging across the target line never produced a marking"
        );

        // Long enough for stick-to-bottom to carry the window well past the
        // target, not just absorb one arrival into its lookahead slack.
        for i in 0..80 {
            app.sessions[0].channels[0].transcript.chat(
                1_600 + i,
                "alice",
                &format!("filler-after {i:03}"),
            );
            channel_frame(&mut app, &ctx, Vec::new());
        }
        let now_visible = settle(&mut app, &ctx, "filler-after");
        assert!(
            target_rect(&now_visible).is_none(),
            "the target line is still on screen; it needs to have scrolled away \
         for this regression to mean anything"
        );

        // Anywhere still visible, deliberately not the (long gone) target.
        let anywhere = painted_lines(&now_visible, "filler-after")
            .first()
            .map(|(y, _)| eframe::egui::pos2(60.0, *y + 5.0))
            .expect("nothing painted to right-click");
        channel_frame(&mut app, &ctx, right_click_at(anywhere));

        let output = channel_frame(&mut app, &ctx, Vec::new());
        assert!(
            copied_text(&output).is_empty(),
            "right-clicking after the marked line scrolled away copied {:?} — \
         a stale marking silently rebound to a neighbor instead of \
         safely clearing",
            copied_text(&output)
        );
    }

    /// Build a channel transcript exercising every `Row` kind at once: an author
    /// group, a different author breaking it, a mention of "tester" for the
    /// accent bar, a run of joins long enough to collapse, and a message a day
    /// later for the day divider. `Classic` is the default density; callers
    /// wanting grouped ("modern") layout must opt in explicitly.
    fn seed_grouped_channel(app: &mut IrcApp) {
        app.ensure_channel("#test", "tester");
        let t = &mut app.sessions[0].channels[0].transcript;
        t.chat(1_000, "alice", "hey tester, you there?");
        t.chat(1_010, "alice", "anyone home?");
        t.chat(1_020, "bob", "hi alice");
        t.event(1_030, "carol has joined #test");
        t.event(1_031, "dave has joined #test");
        t.event(1_032, "eve has joined #test");
        t.chat(1_030 + 90_000, "bob", "a whole day later");
    }

    #[test]
    fn grouped_transcript_renders_without_panic_with_groups_dividers_and_runs() {
        let mut app = IrcApp::for_test();
        app.ui.transcript_density = TranscriptDensity::Modern;
        seed_grouped_channel(&mut app);
        let ctx = test_ctx();
        // First frame measures every row (unmeasured rows use the per-kind
        // estimate); the second renders against real heights — the combination
        // that would surface a height/prefix-sum mismatch between passes.
        channel_frame(&mut app, &ctx, Vec::new());
        channel_frame(&mut app, &ctx, Vec::new());
    }

    #[test]
    fn classic_density_transcript_renders_without_panic() {
        let mut app = IrcApp::for_test();
        app.ui.transcript_density = TranscriptDensity::Classic;
        seed_grouped_channel(&mut app);
        let ctx = test_ctx();
        channel_frame(&mut app, &ctx, Vec::new());
        channel_frame(&mut app, &ctx, Vec::new());
    }

    /// A live Settings change mid-session (Modern <-> Classic) must not panic —
    /// the one path exercising `GroupedLayoutCache::prepare`'s width/font-
    /// unchanged-but-still-must-reset behavior for a REAL `opts` change, which
    /// the pure `RowModel` tests never touch since they build a fresh cache per
    /// case instead of mutating one.
    #[test]
    fn switching_density_mid_session_does_not_panic() {
        let mut app = IrcApp::for_test();
        seed_grouped_channel(&mut app);
        let ctx = test_ctx();
        assert_eq!(app.ui.transcript_density, TranscriptDensity::Classic);
        channel_frame(&mut app, &ctx, Vec::new());
        app.ui.transcript_density = TranscriptDensity::Modern;
        channel_frame(&mut app, &ctx, Vec::new());
        app.ui.transcript_density = TranscriptDensity::Classic;
        channel_frame(&mut app, &ctx, Vec::new());
    }

    /// Clicking anywhere in the transcript column (including the collapsed
    /// event-run row `seed_grouped_channel` produces) must not panic — a real
    /// drawn click position will surface a geometry mismatch between the row
    /// drawn and the rect interacted with, where an assumed position wouldn't.
    #[test]
    fn clicking_inside_the_transcript_column_does_not_panic() {
        let mut app = IrcApp::for_test();
        seed_grouped_channel(&mut app);
        let ctx = test_ctx();
        channel_frame(&mut app, &ctx, Vec::new());
        // Well clear of the 160px nick list on the right of an 800px-wide frame.
        for step in 0..40 {
            let y = 40.0 + step as f32 * 12.0;
            channel_frame(&mut app, &ctx, click_at(eframe::egui::pos2(100.0, y)));
        }
    }
}
