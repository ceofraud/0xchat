//! The NickServ setup assistant's window body: register the current nick
//! or identify to an existing account, then follow NickServ's answer. The
//! steps themselves live in `oxchat_core::app::nickserv`; this only draws
//! them and holds what's being typed.

use eframe::egui;
use oxchat_core::app::{IrcApp, NickServStep};

use crate::theme;
use crate::windows::DialogSize;

/// One window size per view: the height of that view's shortest state at
/// the default UI font (`settle_dialog` from a tiny floor), plus a couple of
/// points of slack — `each_view_starts_at_its_shortest_state` keeps them
/// honest. The window only ever grows within one size, so a shared one kept
/// the tallest view's height and left the short steps mostly empty; a size
/// per view re-fits the window on every step change, and whatever a state
/// adds (a channel line, NickServ's replies, an error) grows it from there.
/// No two heights are equal, or a step change between them wouldn't re-fit.
const fn view_size(height: f32) -> DialogSize {
    DialogSize {
        default: [420.0, height],
        min: [340.0, 80.0],
        resizable: true,
    }
}

static FORM_REGISTER: DialogSize = view_size(244.0);
static FORM_IDENTIFY: DialogSize = view_size(213.0);
static WAITING: DialogSize = view_size(118.0);
static VERIFY: DialogSize = view_size(91.0);
static DONE: DialogSize = view_size(83.0);
static FAILED: DialogSize = view_size(82.0);

/// The window size for what the assistant shows right now.
pub fn nickserv_size(app: &IrcApp, form: &NickServForm) -> &'static DialogSize {
    let Some(setup) = &app.ui.nickserv_setup else {
        return &FORM_REGISTER;
    };
    match setup.step {
        NickServStep::Form => {
            // the side picked in the window, once it has drawn for this opening
            let register = if form.for_setup == Some(setup.opened) {
                form.register
            } else {
                setup.register
            };
            if register {
                &FORM_REGISTER
            } else {
                &FORM_IDENTIFY
            }
        }
        NickServStep::Waiting => &WAITING,
        NickServStep::Verify => &VERIFY,
        NickServStep::Done => &DONE,
        NickServStep::Failed => &FAILED,
    }
}

/// What the user is typing into the assistant. Frontend state: the engine
/// only sees it on Register/Identify/Send code.
#[derive(Default)]
pub struct NickServForm {
    /// The opening (`NickServSetup::opened`) the fields were filled in
    /// for; another one — a reopen from the menu too — resets them.
    for_setup: Option<u64>,
    register: bool,
    account: String,
    password: String,
    confirm: String,
    email: String,
    code: String,
    error: Option<String>,
}

/// Draw the assistant. Returns `false` once the user closed it from inside
/// (Cancel/Done/Later).
pub fn ui_nickserv(app: &mut IrcApp, form: &mut NickServForm, ui: &mut egui::Ui) -> bool {
    let Some(setup) = app.ui.nickserv_setup.clone() else {
        return false;
    };
    if form.for_setup != Some(setup.opened) {
        *form = NickServForm {
            for_setup: Some(setup.opened),
            register: setup.register,
            account: setup.account.clone(),
            ..NickServForm::default()
        };
    }
    // where the content starts, for the height reported at the end
    let top = ui.cursor().top();
    let pal = theme::pal(ui);
    let session = app.session(setup.session);
    let connected = session.is_some_and(|s| s.registered);
    let server = app
        .session_index(setup.session)
        .map(|si| app.session_label(si).to_string())
        .unwrap_or_default();
    // what NickServ said since the last request, the latest few
    let replies: Vec<String> = session
        .map(|s| {
            let fresh = s.nickserv_reply_count.saturating_sub(setup.replies_from) as usize;
            let new = &s.nickserv_replies[s.nickserv_replies.len().saturating_sub(fresh)..];
            new[new.len().saturating_sub(6)..].to_vec()
        })
        .unwrap_or_default();
    let show_replies = |ui: &mut egui::Ui| {
        if !replies.is_empty() {
            theme::card_filling_width(ui, |ui| {
                for r in &replies {
                    ui.label(egui::RichText::new(format!("NickServ: {r}")).small());
                }
            });
        }
    };

    // the window's own title already says "Set up NickServ"
    let mut keep_open = true;
    match setup.step {
        NickServStep::Form => {
            theme::card_filling_width(ui, |ui| {
                if !setup.channel.is_empty() {
                    ui.strong(format!(
                        "{} on {server} only lets in registered nicks.",
                        setup.channel
                    ));
                }
                ui.colored_label(
                    pal.text_muted,
                    "Register your nick with NickServ, or identify if it's already registered. \
                     The password is saved encrypted with the server, and 0xchat identifies on \
                     every connect from then on.",
                );
                ui.horizontal(|ui| {
                    if theme::selectable(ui, form.register, format!("Register {}", setup.nick))
                        .clicked()
                    {
                        form.register = true;
                        form.error = None;
                    }
                    if theme::selectable(ui, !form.register, "I already have an account").clicked()
                    {
                        form.register = false;
                        form.error = None;
                    }
                });
                egui::Grid::new("nickserv_form_grid")
                    .num_columns(2)
                    .spacing([12.0, 8.0])
                    .show(ui, |ui| {
                        if form.register {
                            ui.label("password");
                            ui.add(
                                egui::TextEdit::singleline(&mut form.password)
                                    .password(true)
                                    .desired_width(240.0),
                            );
                            ui.end_row();
                            ui.label("confirm");
                            ui.add(
                                egui::TextEdit::singleline(&mut form.confirm)
                                    .password(true)
                                    .desired_width(240.0),
                            );
                            ui.end_row();
                            ui.label("email");
                            ui.add(
                                egui::TextEdit::singleline(&mut form.email)
                                    .desired_width(240.0)
                                    .hint_text("most networks require one"),
                            );
                            ui.end_row();
                        } else {
                            ui.label("account");
                            ui.add(
                                egui::TextEdit::singleline(&mut form.account)
                                    .desired_width(240.0)
                                    .hint_text(&setup.nick),
                            );
                            ui.end_row();
                            ui.label("password");
                            ui.add(
                                egui::TextEdit::singleline(&mut form.password)
                                    .password(true)
                                    .desired_width(240.0),
                            );
                            ui.end_row();
                        }
                    });
            });
            if !connected {
                ui.colored_label(
                    pal.warning,
                    format!("Not connected to {server} — connect first."),
                );
            }
            if let Some(e) = form.error.as_ref().or(setup.error.as_ref()) {
                ui.colored_label(pal.warning, e);
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let label = if form.register {
                    "Register"
                } else {
                    "Identify"
                };
                let submit = ui
                    .add_enabled(connected, theme::primary_button(pal, label))
                    .clicked()
                    || (connected && ui.input(|i| i.key_pressed(egui::Key::Enter)));
                if submit {
                    if form.password.is_empty() {
                        form.error = Some("Enter a password.".into());
                    } else if form.register && form.password != form.confirm {
                        form.error = Some("The passwords don't match.".into());
                    } else {
                        form.error = None;
                        app.nickserv_setup_submit(
                            form.register,
                            &form.account,
                            &form.password,
                            &form.email,
                        );
                    }
                }
                if ui.button("Cancel").clicked() {
                    keep_open = false;
                }
            });
        }
        NickServStep::Waiting => {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(format!("Waiting for NickServ on {server}…"));
            });
            show_replies(ui);
            ui.colored_label(
                pal.text_muted,
                "If NickServ answered and this doesn't move on, it may word things in a way \
                 0xchat doesn't recognise. Save the password anyway if the reply says it worked.",
            );
            ui.horizontal(|ui| {
                if ui.button("Save password anyway").clicked() {
                    app.nickserv_setup_save_anyway();
                }
                if ui.button("Back").clicked() {
                    app.nickserv_setup_back();
                }
                if ui.button("Cancel").clicked() {
                    keep_open = false;
                }
            });
            // NickServ's answer arrives without any input to repaint for
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(200));
        }
        NickServStep::Verify => {
            ui.label(if setup.saved {
                format!(
                    "{} is registered, and the password is saved. NickServ emailed a code to \
                     confirm the address — enter it here.",
                    setup.account
                )
            } else {
                format!(
                    "Enter the code NickServ emailed to confirm the registration of {}.",
                    setup.account
                )
            });
            show_replies(ui);
            ui.horizontal(|ui| {
                ui.label("code");
                ui.add(
                    egui::TextEdit::singleline(&mut form.code)
                        .desired_width(200.0)
                        .hint_text("from the email"),
                );
            });
            if let Some(e) = &setup.error {
                ui.colored_label(pal.warning, e);
            }
            ui.horizontal(|ui| {
                let ready = !form.code.trim().is_empty();
                if ui
                    .add_enabled(ready, theme::primary_button(pal, "Send code"))
                    .clicked()
                {
                    app.nickserv_setup_verify(&form.code);
                }
                if ui.button("Later").clicked() {
                    keep_open = false;
                }
            });
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(200));
        }
        NickServStep::Done => {
            ui.colored_label(
                pal.success,
                egui::RichText::new(if setup.register {
                    format!("✓ {} is registered with NickServ.", setup.account)
                } else {
                    format!("✓ Identified as {}.", setup.account)
                })
                .strong(),
            );
            let mut text = String::new();
            if setup.saved {
                text.push_str(&format!(
                    "The password is saved for {server}; 0xchat identifies on every connect."
                ));
            }
            if !setup.channel.is_empty() {
                text.push_str(&format!(" Joining {}…", setup.channel));
            }
            // nothing saved and nothing to join (a code confirmed from the
            // menu): no empty row
            if !text.trim().is_empty() {
                ui.colored_label(pal.text_muted, text.trim());
            }
            show_replies(ui);
            if ui.add(theme::primary_button(pal, "Done")).clicked()
                || ui.input(|i| i.key_pressed(egui::Key::Enter))
            {
                keep_open = false;
            }
        }
        NickServStep::Failed => {
            ui.strong("NickServ didn't accept that.");
            if let Some(e) = &setup.error {
                ui.colored_label(pal.warning, e);
            }
            show_replies(ui);
            ui.horizontal(|ui| {
                if ui.add(theme::primary_button(pal, "Back")).clicked() {
                    app.nickserv_setup_back();
                }
                if ui.button("Cancel").clicked() {
                    keep_open = false;
                }
            });
        }
    }
    // a step change re-fits the window straight to the new step's height
    let height = ui.cursor().top() - ui.spacing().item_spacing.y - top;
    crate::windows::report_content_height(ui.ctx(), height);
    keep_open
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::helpers::TestFrame as _;
    use crate::test_support::test_ctx;

    fn open_setup() -> IrcApp {
        let mut app = IrcApp::for_test();
        app.route_line(":srv 001 tester :Welcome");
        app.route_line(":srv 477 tester #THE.SOURCE :Cannot join channel (+R)");
        let id = app.sessions[0].id;
        app.open_nickserv_setup(id);
        app
    }

    #[test]
    fn every_step_renders_without_panic() {
        let mut app = open_setup();
        let mut form = NickServForm::default();
        for step in ["form", "waiting", "failed", "back", "done"] {
            match step {
                "waiting" => app.nickserv_setup_submit(false, "", "pw", ""),
                "failed" => {
                    app.route_line(":NickServ!s@s NOTICE tester :Invalid password for tester.");
                    app.nickserv_setup_progress();
                }
                "back" => app.nickserv_setup_back(),
                "done" => {
                    app.nickserv_setup_submit(false, "", "pw", "");
                    app.route_line(
                        ":NickServ!s@s NOTICE tester :You are now identified for tester.",
                    );
                    app.nickserv_setup_progress();
                }
                _ => {}
            }
            let ctx = test_ctx();
            let mut open = true;
            let _ = ctx.test_frame(egui::RawInput::default(), |ui| {
                open = ui_nickserv(&mut app, &mut form, ui);
            });
            assert!(open, "{step}");
        }
        assert_eq!(
            app.ui.nickserv_setup.as_ref().map(|s| s.step),
            Some(NickServStep::Done)
        );
    }

    #[test]
    fn the_form_starts_from_the_setup_and_resets_for_another_session() {
        let mut app = open_setup();
        let mut form = NickServForm {
            password: "typed".into(),
            ..NickServForm::default()
        };
        let _ = test_ctx().test_frame(egui::RawInput::default(), |ui| {
            ui_nickserv(&mut app, &mut form, ui);
        });
        assert!(form.register);
        assert_eq!(form.account, "tester");
        assert_eq!(form.password, "", "a fresh assistant starts empty");
    }

    /// Every state a view can be reached in, from a connected session with
    /// nothing waiting to join, each measured from a tiny floor: the view's
    /// size is the shortest of them, give or take its slack.
    #[test]
    fn each_view_starts_at_its_shortest_state() {
        use crate::test_support::settle_dialog;
        use oxchat_core::app::{MenuAction, NickServAction};
        fn menu(app: &mut IrcApp, act: NickServAction) {
            app.apply_menu_action(MenuAction::NickServ(act));
        }
        fn identify(app: &mut IrcApp) {
            menu(app, NickServAction::Identify);
            app.nickserv_setup_submit(false, "", "pw", "");
        }
        fn answer(app: &mut IrcApp, text: &str) {
            app.route_line(&format!(":NickServ!s@s NOTICE tester :{text}"));
            app.nickserv_setup_progress();
        }
        let tiny = DialogSize {
            default: [420.0, 1.0],
            min: [340.0, 1.0],
            resizable: true,
        };
        type State = fn(&mut IrcApp);
        let views: [(&'static DialogSize, &[State]); 6] = [
            (
                &FORM_REGISTER,
                &[
                    |app| menu(app, NickServAction::Register),
                    |app| {
                        app.route_line(":srv 477 tester #THE.SOURCE :Cannot join channel (+R)");
                        app.open_nickserv_setup(app.sessions[0].id);
                    },
                ],
            ),
            (&FORM_IDENTIFY, &[|app| menu(app, NickServAction::Identify)]),
            (&WAITING, &[identify]),
            (&VERIFY, &[|app| menu(app, NickServAction::Verify)]),
            (
                &DONE,
                &[
                    |app| {
                        identify(app);
                        answer(app, "You are now identified for tester.");
                    },
                    |app| {
                        identify(app);
                        app.nickserv_setup_save_anyway();
                    },
                    |app| {
                        menu(app, NickServAction::Verify);
                        app.nickserv_setup_verify("abc123");
                        answer(app, "tester has now been verified.");
                    },
                ],
            ),
            (
                &FAILED,
                &[
                    |app| {
                        identify(app);
                        answer(app, "Invalid password for tester.");
                    },
                    |app| {
                        identify(app);
                        app.sessions[0].registered = false;
                        app.nickserv_setup_progress();
                    },
                ],
            ),
        ];
        for (size, states) in views {
            let mut shortest = f32::INFINITY;
            for state in states {
                let mut app = IrcApp::for_test();
                app.route_line(":srv 001 tester :Welcome");
                state(&mut app);
                let mut form = NickServForm::default();
                assert_eq!(nickserv_size(&app, &form).default, size.default);
                let (natural, _) = settle_dialog(&tiny, 13.0, |ui| {
                    ui_nickserv(&mut app, &mut form, ui);
                });
                shortest = shortest.min(natural.y);
            }
            let floor = size.default[1];
            // The heights are measured on macOS; the Linux test gate's font
            // metrics come out 2–5 points shorter for the same views. Up to
            // 6 points of empty window is invisible, a taller state still
            // grows it — and a floor above the shortest state still fails.
            assert!(
                shortest <= floor && floor - shortest <= 6.0,
                "shortest state {shortest}, configured {floor}: update the view's height"
            );
        }
        let mut heights: Vec<f32> = [
            &FORM_REGISTER,
            &FORM_IDENTIFY,
            &WAITING,
            &VERIFY,
            &DONE,
            &FAILED,
        ]
        .iter()
        .map(|s| s.default[1])
        .collect();
        heights.sort_by(f32::total_cmp);
        heights.dedup();
        assert_eq!(heights.len(), 6, "two views share a height");
    }

    /// A step change re-fits the window to the new step's own height in
    /// one go — no frame at the new size's floor, and no leftover height
    /// from the step before: shrinking (the Register form to Waiting) as
    /// well as growing (Waiting to a Done showing NickServ's replies).
    #[test]
    fn a_step_change_refits_straight_to_the_new_height() {
        use crate::test_support::{dialog_pass, settle_dialog, settle_dialog_on};
        use crate::windows::fitted_size;
        let mut app = IrcApp::for_test();
        let _rx = crate::test_support::wire_conn(&mut app);
        app.route_line(":srv 001 tester :Welcome");
        app.apply_menu_action(oxchat_core::app::MenuAction::NickServ(
            oxchat_core::app::NickServAction::Register,
        ));
        let mut form = NickServForm::default();
        let ctx = test_ctx();
        let viewport = ctx.viewport_id();
        let mut shown = settle_dialog_on(&ctx, nickserv_size(&app, &form), 13.0, |ui| {
            ui_nickserv(&mut app, &mut form, ui);
        })
        .0;

        let steps: [fn(&mut IrcApp); 2] = [
            |app| app.nickserv_setup_submit(true, "", "s3cret", ""),
            |app| {
                app.route_line(
                    ":NickServ!s@s NOTICE tester :tester is now registered to k@example.com, with the password s3cret.",
                );
                app.nickserv_setup_progress();
            },
        ];
        for step in steps {
            step(&mut app);
            let size = nickserv_size(&app, &form);
            // drawn in the window still sized for the step before
            dialog_pass(&ctx, size, 13.0, shown, shown, |ui| {
                ui_nickserv(&mut app, &mut form, ui);
            });
            let first = fitted_size(&ctx, viewport, size);
            let settled = settle_dialog_on(&ctx, size, 13.0, |ui| {
                ui_nickserv(&mut app, &mut form, ui);
            })
            .0;
            assert_eq!(
                first, settled,
                "the first re-fit is already the settled size"
            );
            let mut fresh = NickServForm::default();
            let mut probe = settle_dialog(
                &DialogSize {
                    default: [420.0, 1.0],
                    min: [340.0, 1.0],
                    resizable: true,
                },
                13.0,
                |ui| {
                    ui_nickserv(&mut app, &mut fresh, ui);
                },
            )
            .0;
            // no shorter than the view's own size, though
            probe.y = probe.y.max(size.default[1]);
            probe.x = first.x;
            assert!(
                (first.y - probe.y).abs() <= 1.0,
                "re-fit to {first:?}, but the step needs {probe:?}"
            );
            shown = first;
        }
    }

    #[test]
    fn a_menu_pick_over_the_open_assistant_switches_its_side() {
        use oxchat_core::app::{MenuAction, NickServAction};
        let mut app = open_setup();
        let mut form = NickServForm::default();
        let frame = |app: &mut IrcApp, form: &mut NickServForm| {
            let _ = test_ctx().test_frame(egui::RawInput::default(), |ui| {
                ui_nickserv(app, form, ui);
            });
        };
        frame(&mut app, &mut form);
        assert!(form.register);
        app.apply_menu_action(MenuAction::NickServ(NickServAction::Identify));
        frame(&mut app, &mut form);
        assert!(!form.register);
    }
}
