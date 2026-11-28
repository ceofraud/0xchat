//! The composer row: the message input with the status chip and byte
//! counter inside its field and Send beside it, plus the slash-command
//! completion and command-history popups that open above it.

use eframe::egui;
use oxchat_core::app::*;
use oxchat_core::model::*;

use crate::theme::{self, Palette};

/// The composer row's height at normal text sizes: the field and Send
/// share it. Larger UI text grows it (see `row_h` below) so the input and
/// the status chip keep their padding instead of spilling over the field.
const ROW_H: f32 = 32.0;
/// The field's inset around the chip and input, top plus bottom.
const FIELD_INSET: f32 = 8.0;
/// Room the tallest text in the row needs beyond its own height.
const TEXT_PAD: f32 = 12.0;
const SEND_W: f32 = 72.0;

pub trait InputBar {
    fn ui_input_bar(&mut self, view: &mut crate::view::ViewState, ui: &mut egui::Ui);
    fn ui_command_popup(&mut self, ui: &mut egui::Ui, anchor: egui::Rect);
    fn ui_history_popup(&mut self, ui: &mut egui::Ui, anchor: egui::Rect);
}

impl InputBar for IrcApp {
    /// The always-visible composer row at the bottom of the window.
    ///
    /// The Identity/Networks/Settings dialogs no longer need any special
    /// case here: each is hosted in its own OS window
    /// (`crate::windows::dialog_window`), and egui keyboard focus is
    /// per-viewport, so the OS itself routes keys to whichever window is
    /// focused. The main window's input bar and command/history popups stay
    /// live even while a dialog is open — there is nothing to suppress.
    fn ui_input_bar(&mut self, view: &mut crate::view::ViewState, ui: &mut egui::Ui) {
        // Suppress the command popup while a recalled history line is being
        // shown — a recalled `/part` or `/list` would otherwise re-trigger
        // command completion on the very next frame (it's a bare command
        // word, same as if the user had just typed it) and hijack both the
        // popup display and the Up/Down keys away from history browsing.
        if self.ui.history_index.is_none() {
            self.refresh_command_completion();
        } else {
            self.ui.cmd_matches.clear();
        }
        let popup_open = !self.ui.cmd_matches.is_empty();
        // The command popup's navigation keys must be consumed BEFORE the
        // TextEdit below is drawn — the input bar keeps keyboard focus every
        // frame (see the focus block at the end of this function), so the
        // TextEdit would otherwise also act on Tab/Enter/arrows/Escape
        // (moving its cursor, submitting, losing focus…). Consuming here
        // removes the event from the queue so `ui.input(|i| i.key_pressed(..))`
        // below correctly sees nothing happened.
        // Enter both accepts the highlighted completion AND submits it —
        // typing a command word and pressing Enter once should run it, the
        // same as if the popup had never opened. Tab accepts without
        // submitting, so arguments can still be typed afterwards.
        let mut submit_completed = false;
        if popup_open {
            ui.input_mut(|i| {
                if i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown) {
                    self.move_command_selection(false);
                } else if i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp) {
                    self.move_command_selection(true);
                } else if i.consume_key(egui::Modifiers::NONE, egui::Key::Tab) {
                    self.accept_command_completion();
                } else if i.consume_key(egui::Modifiers::NONE, egui::Key::Enter) {
                    self.accept_command_completion();
                    submit_completed = true;
                } else if i.consume_key(egui::Modifiers::NONE, egui::Key::Escape) {
                    self.ui.cmd_dismissed_at = Some(self.ui.input.clone());
                    self.ui.cmd_matches.clear();
                }
            });
        }
        if submit_completed {
            self.handle_input();
        }
        // Whether the history-recall popup should react this frame — never
        // at the same time as the command popup (Escape/arrows belong to
        // whichever is showing).
        let history_browsing = !popup_open && self.ui.history_index.is_some();
        if history_browsing {
            ui.input_mut(|i| {
                if i.consume_key(egui::Modifiers::NONE, egui::Key::Escape) {
                    self.history_cancel();
                }
            });
        }
        let mut input_rect = egui::Rect::NOTHING;
        let pal = theme::pal(ui);
        let connected = self
            .active_session_index()
            .is_some_and(|si| self.sessions[si].conn.is_some());
        let budget = self.composer_budget();
        let hint = composer_hint(self, connected);
        // A composer control (the status chip, Send, an event row's button)
        // holding keyboard focus keeps it: the refocus below would
        // otherwise pull it straight back every frame.
        let focused = ui.memory(|m| m.focused());
        let control_focused = focused.is_some_and(|id| view.composer.controls.contains(&id));
        let text_h = [egui::TextStyle::Body, egui::TextStyle::Button]
            .map(|style| ui.text_style_height(&style))
            .into_iter()
            .fold(0.0, f32::max);
        let row_h = ROW_H.max(text_h + TEXT_PAD);
        ui.horizontal(|ui| {
            let gap = ui.spacing().item_spacing.x;
            let field_w = (ui.available_width() - SEND_W - gap).max(160.0);
            let (field, field_resp) =
                ui.allocate_exact_size(egui::vec2(field_w, row_h), egui::Sense::click());
            // painted once the input's focus is known, under its contents
            let field_bg = ui.painter().add(egui::Shape::Noop);
            let mut field_ui = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(field.shrink(FIELD_INSET / 2.0))
                    .layout(egui::Layout::left_to_right(egui::Align::Center)),
            );
            let chip = super::status_chip::status_chip(self, view, &mut field_ui);
            field_ui.painter().vline(
                chip.rect.right() + 4.0,
                (chip.rect.top() + 4.0)..=(chip.rect.bottom() - 4.0),
                egui::Stroke::new(1.0, pal.border),
            );
            field_ui.add_space(8.0);
            let counter = budget.map(|b| counter_label(pal, b));
            let counter_w = counter.as_ref().map_or(0.0, |(text, _, _)| {
                let font = egui::TextStyle::Monospace.resolve(field_ui.style());
                theme::elided(&field_ui, text.clone(), font, pal.text, f32::INFINITY)
                    .size()
                    .x
                    + 12.0
            });
            let resp = field_ui.add(
                egui::TextEdit::singleline(&mut self.ui.input)
                    .frame(egui::Frame::NONE)
                    .align(egui::Align2::LEFT_CENTER)
                    .desired_width((field_ui.available_width() - counter_w).max(40.0))
                    .hint_text(egui::RichText::new(hint).color(pal.text_muted)),
            );
            if let Some((text, color, tip)) = counter {
                field_ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add_space(6.0);
                    ui.add(
                        egui::Label::new(egui::RichText::new(text).monospace().color(color))
                            .selectable(false),
                    )
                    .on_hover_text(tip);
                });
            }
            if field_resp.clicked() && !resp.has_focus() {
                resp.request_focus();
            }
            input_rect = field;
            let stroke = if resp.has_focus() && connected {
                egui::Stroke::new(1.5, pal.accent)
            } else if field_resp.hovered() || resp.hovered() {
                egui::Stroke::new(1.0, pal.border_strong)
            } else {
                egui::Stroke::new(1.0, pal.border)
            };
            ui.painter().set(
                field_bg,
                egui::epaint::RectShape::new(
                    field,
                    theme::rounding(),
                    pal.well,
                    stroke,
                    egui::StrokeKind::Inside,
                ),
            );

            let send_clicked = if connected {
                let send = ui.add_sized([SEND_W, row_h], theme::primary_button(pal, "Send"));
                view.composer.frame_controls.push(send.id);
                send.clicked()
            } else {
                // Not a faded accent button: a plain outline that reads as
                // "not available" in every theme, its label still legible.
                let send = ui
                    .add_sized(
                        [SEND_W, row_h],
                        egui::Button::new(egui::RichText::new("Send").color(pal.text_muted))
                            .fill(egui::Color32::TRANSPARENT)
                            .stroke(egui::Stroke::new(1.0, pal.border))
                            .corner_radius(theme::rounding())
                            .sense(egui::Sense::hover()),
                    )
                    .on_hover_text("Connect to a network to send messages");
                send.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, false, "Send"));
                false
            };
            let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if send_clicked || enter {
                self.handle_input();
                resp.request_focus();
            }
            // Tab completes nicks from the active channel/DM; Tab again
            // cycles forward, Shift+Tab cycles back. Shift+Tab in an empty
            // input has nothing to complete, so it steps out to the status
            // chip instead — the keyboard's way into the composer controls.
            let tab = ui.input(|i| i.key_pressed(egui::Key::Tab));
            let shift_tab = tab && ui.input(|i| i.modifiers.shift);
            if tab && resp.has_focus() {
                if shift_tab && self.ui.input.is_empty() {
                    chip.request_focus();
                } else {
                    self.cycle_tab_completion(shift_tab);
                    resp.request_focus();
                }
            }
            // Arrow Up/Down recalls previously submitted slash commands,
            // shell-style (plain chat text isn't recorded) — but only when
            // the command popup isn't already using those keys to move its
            // own selection.
            if !popup_open && resp.has_focus() {
                if ui.input(|i| i.key_pressed(egui::Key::ArrowUp)) {
                    self.history_prev();
                } else if ui.input(|i| i.key_pressed(egui::Key::ArrowDown)) {
                    self.history_next();
                }
            }
            // Editing a recalled line by hand (as opposed to navigating with
            // the arrows, which mutate `input` after `resp` is built and so
            // never trip `changed()`) ends the browsing session — further
            // Up/Down should start a fresh recall from the edited text, not
            // silently discard it.
            if resp.changed() && self.ui.history_index.is_some() {
                self.ui.history_index = None;
                self.ui.history_draft.clear();
            }
            // Keep focus on the input bar while in a conversation view, and
            // honor one-shot focus requests from menu actions (e.g. "Join
            // channel…" prefills "/join " and focuses).
            //
            // Except while the command palette is open. This refocus runs
            // on EVERY frame, so it is a standing bid for focus that any
            // other field in this viewport has to out-race — and the
            // palette's search field could only win it by being painted
            // later in the frame, which made an ordering detail in
            // `ui_impl` load-bearing for whether typing ⌘K then a
            // channel name worked. The palette says so itself instead.
            // Likewise while a composer control has focus, until Escape
            // hands it back.
            //
            // Deliberately NOT extended to the Identity/Networks/Settings
            // dialogs: those are separate OS windows, egui focus is
            // per-viewport, and their `*_open` flags say nothing about
            // which window the user is typing into — see
            // `tests::input_bar_claims_focus_regardless_of_dialog_open_flags`.
            //
            // Only requested when the input lacks it: `request_focus` drops
            // the focus lock the TextEdit takes on the arrow keys, so
            // re-requesting every frame let Left/Right step focus out to
            // the status chip and Send instead of moving the cursor.
            let escape = ui.input(|i| i.key_pressed(egui::Key::Escape));
            let in_conversation = matches!(
                self.ui.active,
                Tab::Server(_) | Tab::Channel(_, _) | Tab::Private(_, _) | Tab::DccChat(_)
            );
            if !view.palette.open
                && (self.ui.focus_input
                    || (control_focused && escape)
                    || (in_conversation && !control_focused))
            {
                if !resp.has_focus() {
                    resp.request_focus();
                }
                self.ui.focus_input = false;
            }
        });
        view.composer.controls = std::mem::take(&mut view.composer.frame_controls);
        // Recompute after the key handling above may have accepted/dismissed
        // a command this frame, so a stale popup doesn't flash for one frame.
        let popup_open = !self.ui.cmd_matches.is_empty();
        if popup_open && input_rect.is_finite() {
            self.ui_command_popup(ui, input_rect);
        } else if self.ui.history_index.is_some() && input_rect.is_finite() {
            self.ui_history_popup(ui, input_rect);
        }
    }

    // Nick tab-completion (cycle_tab_completion, complete_matches) and
    // slash-command completion state transitions (refresh_command_completion,
    // move_command_selection, accept_command_completion) now live in
    // `oxchat_core::app::completion` — pure state, shared by every
    // frontend. Only the popup's rendering stays here.

    /// The floating command-completion popup, anchored above the input bar.
    /// A hand-rolled `Area` — egui 0.29 has no builtin popup suited to this.
    ///
    /// While a command is still being typed (e.g. `/j`), rows show bare
    /// names only (`/join`) — a plain pick list. Once the input names a
    /// command exactly (`/join`, no space yet), `cmd_matches` naturally
    /// narrows to that one entry, and the row expands to show its usage and
    /// help so the user sees how to fill in the arguments.
    fn ui_command_popup(&mut self, ui: &mut egui::Ui, anchor: egui::Rect) {
        let pal = crate::theme::pal(ui);
        let width = anchor.width().min(420.0);
        let mut clicked: Option<usize> = None;
        let typed = self.ui.input.strip_prefix('/').unwrap_or(&self.ui.input);
        let full_match = self.ui.cmd_matches.len() == 1
            && self.ui.cmd_matches[0].name.eq_ignore_ascii_case(typed);
        // A small gap above the input bar so the card's own frame/shadow
        // doesn't visually lap into it.
        egui::Area::new(egui::Id::unique("cmd_completion"))
            .order(egui::Order::Foreground)
            .fixed_pos(anchor.left_top() - egui::vec2(0.0, 6.0))
            .pivot(egui::Align2::LEFT_BOTTOM)
            .show(ui.ctx(), |ui| {
                ui.set_min_width(width);
                theme::card(ui).fill(pal.raised).show(ui, |ui| {
                    egui::ScrollArea::vertical()
                        .max_height(8.0 * ui.spacing().interact_size.y)
                        .show(ui, |ui| {
                            for (i, cmd) in self.ui.cmd_matches.iter().enumerate() {
                                let selected = i == self.ui.cmd_index;
                                let row = egui::Frame::new()
                                    .fill(if selected {
                                        pal.sel
                                    } else {
                                        egui::Color32::TRANSPARENT
                                    })
                                    .inner_margin(egui::Margin::symmetric(8, 4))
                                    .show(ui, |ui| {
                                        ui.set_width(width - 16.0);
                                        if full_match {
                                            ui.vertical(|ui| {
                                                ui.horizontal(|ui| {
                                                    ui.label(
                                                        egui::RichText::new(format!(
                                                            "/{}",
                                                            cmd.name
                                                        ))
                                                        .monospace()
                                                        .strong(),
                                                    );
                                                    ui.label(
                                                        egui::RichText::new(cmd.usage)
                                                            .monospace()
                                                            .small()
                                                            .color(pal.text_muted),
                                                    );
                                                });
                                                ui.label(
                                                    egui::RichText::new(cmd.help)
                                                        .small()
                                                        .color(pal.text_faint),
                                                );
                                            });
                                        } else {
                                            ui.label(
                                                egui::RichText::new(format!("/{}", cmd.name))
                                                    .monospace()
                                                    .strong(),
                                            );
                                        }
                                    });
                                let resp = ui.interact(
                                    row.response.rect,
                                    ui.scope_id().with(("cmd_row", i)),
                                    egui::Sense::click(),
                                );
                                if selected {
                                    resp.scroll_to_me(None);
                                }
                                if resp.clicked() {
                                    clicked = Some(i);
                                }
                            }
                        });
                });
            });
        if let Some(i) = clicked {
            self.ui.cmd_index = i;
            self.accept_command_completion();
        }
    }

    /// The history-recall popup, shown while browsing `input_history` with
    /// Arrow Up/Down. Lists every previous line (most recent first) with
    /// the currently recalled one highlighted, mirroring the layout of
    /// `ui_command_popup` so both feel like the same feature.
    fn ui_history_popup(&mut self, ui: &mut egui::Ui, anchor: egui::Rect) {
        let pal = crate::theme::pal(ui);
        let width = anchor.width().min(420.0);
        let current = self.ui.history_index;
        let mut clicked: Option<usize> = None;
        egui::Area::new(egui::Id::unique("history_completion"))
            .order(egui::Order::Foreground)
            .fixed_pos(anchor.left_top())
            .pivot(egui::Align2::LEFT_BOTTOM)
            .show(ui.ctx(), |ui| {
                ui.set_min_width(width);
                theme::card(ui).fill(pal.raised).show(ui, |ui| {
                    egui::ScrollArea::vertical()
                        .max_height(8.0 * ui.spacing().interact_size.y)
                        .show(ui, |ui| {
                            // Most recent entry on top.
                            for (i, line) in self.ui.input_history.iter().enumerate().rev() {
                                let selected = Some(i) == current;
                                let row = egui::Frame::new()
                                    .fill(if selected {
                                        pal.sel
                                    } else {
                                        egui::Color32::TRANSPARENT
                                    })
                                    .inner_margin(egui::Margin::symmetric(8, 4))
                                    .show(ui, |ui| {
                                        ui.set_width(width - 16.0);
                                        ui.label(egui::RichText::new(line).monospace());
                                    });
                                let resp = ui.interact(
                                    row.response.rect,
                                    ui.scope_id().with(("history_row", i)),
                                    egui::Sense::click(),
                                );
                                if selected {
                                    resp.scroll_to_me(None);
                                }
                                if resp.clicked() {
                                    clicked = Some(i);
                                }
                            }
                        });
                });
            });
        if let Some(i) = clicked {
            self.history_select(i);
        }
    }
}

/// The input's placeholder: where a message would go, or what to do first.
fn composer_hint(app: &IrcApp, connected: bool) -> String {
    if !connected {
        return "Connect first — then /join #channel, /list, /msg nick hello…".into();
    }
    let target = app.active_session_index().and_then(|si| {
        let s = &app.sessions[si];
        match app.ui.active {
            Tab::Channel(_, id) => s.channel_by_id(id).map(|c| c.name.clone()),
            Tab::Private(_, id) => s.dms.iter().find(|d| d.id == id).map(|d| d.nick.clone()),
            _ => None,
        }
    });
    match target {
        Some(t) => format!("Message {t} · / for commands"),
        None => "/join #channel · /msg nick hello · / for commands".into(),
    }
}

/// The byte counter's text, color and tooltip: muted while there's room,
/// warning in the last tenth, danger once the message will be split.
fn counter_label(pal: Palette, b: LineBudget) -> (String, egui::Color32, String) {
    let text = format!("{}/{} B", b.used, b.limit);
    if b.lines > 1 {
        (
            format!("{text} · {} lines", b.lines),
            pal.danger,
            format!(
                "Too long for one IRC line — it will be sent as {} messages",
                b.lines
            ),
        )
    } else if b.used * 10 >= b.limit * 9 {
        (
            text,
            pal.warning,
            "Close to the IRC line limit — longer messages are split".into(),
        )
    } else {
        (
            text,
            pal.text_muted,
            "Bytes used of one IRC line to this target".into(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::*;

    /// Each dialog (Identity/Networks/Settings) is hosted in its own OS window
    /// (`crate::windows::dialog_window`), so egui keyboard focus is per-viewport —
    /// the OS routes keys to whichever window is focused. The main window's
    /// input bar must claim focus regardless of a dialog's `*_open` flag, since
    /// that flag says nothing about which viewport has the user's attention;
    /// this guards against `ui_input_bar` ever resurrecting a `networks_open`
    /// (etc.) check that would make focus-stealing impossible to type through.
    #[test]
    fn input_bar_claims_focus_regardless_of_dialog_open_flags() {
        for networks_open in [false, true] {
            let mut app = IrcApp::for_test();
            app.ui.active = app.session_tab(0);
            app.ui.networks_open = networks_open;
            let ctx = test_ctx();
            let mut view = crate::view::ViewState::default();
            let _ = ctx.test_frame(eframe::egui::RawInput::default(), |ui| {
                eframe::egui::Panel::bottom("input_bar_test").show(ui, |ui| {
                    app.ui_input_bar(&mut view, ui);
                });
            });
            assert!(
                ctx.memory(|m| m.focused()).is_some(),
                "the input bar should claim focus in its own viewport regardless \
             of networks_open ({networks_open}) — that flag belongs to a \
             separate OS window now"
            );
        }
    }

    /// Left/Right in the message input move its cursor; they used to step
    /// keyboard focus out to the status chip, because the input re-requested
    /// focus every frame and so dropped the TextEdit's lock on the arrows.
    #[test]
    fn left_and_right_arrows_stay_in_the_input() {
        use eframe::egui::{Event, Key, Modifiers};
        let mut app = IrcApp::for_test();
        app.ui.active = app.session_tab(0);
        app.ui.input = "hello".into();
        let ctx = test_ctx();
        let mut view = crate::view::ViewState::default();
        let mut frame = |events: Vec<Event>| {
            let _ = ctx.test_frame(
                eframe::egui::RawInput {
                    events,
                    ..screen_input(900.0, 600.0)
                },
                |ui| {
                    eframe::egui::Panel::bottom("input_bar_test").show(ui, |ui| {
                        app.ui_input_bar(&mut view, ui);
                    });
                },
            );
        };
        for _ in 0..3 {
            frame(Vec::new());
        }
        let input = ctx.memory(|m| m.focused()).expect("the input has focus");
        for key in [
            Key::ArrowLeft,
            Key::ArrowLeft,
            Key::ArrowRight,
            Key::ArrowLeft,
        ] {
            frame(vec![Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            }]);
            frame(Vec::new());
            assert_eq!(
                ctx.memory(|m| m.focused()),
                Some(input),
                "{key:?} moved focus out of the message input"
            );
        }
        assert_eq!(app.ui.input, "hello", "arrows only move the cursor");
    }

    /// Recalling a bare slash command (e.g. `/part`, no arguments) must not
    /// re-trigger `refresh_command_completion()` on the next frame as if the
    /// user had just typed it — that would reopen the command popup and steal
    /// Up/Down away from history browsing, making history look like it only
    /// ever contains the single most-recently-recalled entry.
    #[test]
    fn recalling_a_bare_command_from_history_does_not_reopen_the_command_popup() {
        let mut app = IrcApp::for_test();
        app.ui.active = app.session_tab(0);
        app.ui.input = "/list".into();
        app.handle_input();
        app.ui.input = "/join #miky".into();
        app.handle_input();
        app.ui.input = "/part".into();
        app.handle_input();
        assert_eq!(app.ui.input_history.len(), 3);

        // "/part" is a bare command word with no space — the shape that hijacks
        // the popup if this regression comes back.
        app.history_prev();
        assert_eq!(app.ui.input, "/part");

        let ctx = test_ctx();
        let mut view = crate::view::ViewState::default();
        let _ = ctx.test_frame(eframe::egui::RawInput::default(), |ui| {
            eframe::egui::Panel::bottom("input_bar_test").show(ui, |ui| {
                app.ui_input_bar(&mut view, ui);
            });
        });

        assert!(
            app.ui.cmd_matches.is_empty(),
            "the command popup must stay shut while browsing history, or it \
         hides the history list behind its own single-command match"
        );
        assert!(
            app.ui.history_index.is_some(),
            "the history recall must still be active after the frame"
        );
    }
}
