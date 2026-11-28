//! The event strip: one floating toast per thing currently happening —
//! a confirmation, a reconnect, an error — just above the composer. Every
//! toast wears the "Settings saved" design, tinted by what it reports
//! (green news, amber warning, red error). Toasts are overlaid rather than
//! laid out, so the bottom area never changes size, and running transfers
//! stay in the Transfers tab.

use std::time::{Duration, Instant};

use eframe::egui;
use oxchat_core::app::IrcApp;
use oxchat_core::ids::SessionId;
use oxchat_core::model::{AlertKind, NoticeKind};

use super::{dismiss_button, ComposerIcon};
use crate::theme::{self, Palette};
use crate::view::ViewState;

/// How long a toast stays up, fade included.
const NOTICE_LIFE: Duration = Duration::from_secs(3);
/// The tail of [`NOTICE_LIFE`] spent fading out.
const NOTICE_FADE: Duration = Duration::from_millis(400);

/// A toast's opacity at `now`, shown since `at`, or `None` once it has run
/// its course.
fn toast_opacity(at: Instant, now: Instant, reduce_motion: bool) -> Option<f32> {
    let left = NOTICE_LIFE.saturating_sub(now.duration_since(at));
    if left.is_zero() {
        None
    } else if reduce_motion {
        Some(1.0)
    } else {
        Some((left.as_secs_f32() / NOTICE_FADE.as_secs_f32()).min(1.0))
    }
}

/// What a toast's inline action does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    RetryNow(usize),
    ChangeNick,
    OpenIdentity,
    Reconnect(usize),
    NickServ(usize),
}

/// One toast, in the order toasts are stacked (the last nearest the
/// composer).
#[derive(Debug, PartialEq)]
enum Event {
    Notice {
        id: u64,
        kind: NoticeKind,
        text: String,
        at: Instant,
        /// Opacity, for an info notice fading out.
        opacity: f32,
    },
    Reconnecting {
        si: usize,
        text: String,
        /// The backoff is still counting down, so "Retry now" can skip it.
        waiting: bool,
    },
    Alert {
        si: usize,
        text: String,
        action: Option<(&'static str, Action)>,
    },
    /// A toast, once per connection: the status chip and the server tab
    /// keep showing the state after it fades.
    TlsUnverified {
        sid: SessionId,
        text: String,
        at: Instant,
        opacity: f32,
    },
}

/// The toasts to show at `now`, oldest-kind first. Also drops info
/// notices that have run their course (they're done, not dismissed) and
/// prunes the TLS toast times of connections that have ended.
fn collect(
    app: &mut IrcApp,
    view: &mut ViewState,
    now: Instant,
    reduce_motion: bool,
) -> Vec<Event> {
    let mut out = Vec::new();

    app.ui
        .notices
        .retain(|n| n.kind != NoticeKind::Info || now.duration_since(n.at) < NOTICE_LIFE);
    for n in &app.ui.notices {
        let opacity = match n.kind {
            NoticeKind::Info => toast_opacity(n.at, now, reduce_motion).unwrap_or(0.0),
            NoticeKind::Error => 1.0,
        };
        out.push(Event::Notice {
            id: n.id,
            kind: n.kind,
            text: n.text.clone(),
            at: n.at,
            opacity,
        });
    }

    let several = app.sessions.len() > 1;
    for (si, s) in app.sessions.iter().enumerate() {
        let name = app.session_label(si);
        let reconnecting = s.reconnect_pending || (s.connecting && s.reconnect_attempts > 0);
        if reconnecting {
            let attempt = s.reconnect_attempts.max(1);
            let text = match s.reconnect_at.filter(|_| s.reconnect_pending) {
                Some(at) => {
                    let left = (at + s.reconnect_delay).saturating_duration_since(now);
                    let secs = left.as_secs() + u64::from(left.subsec_nanos() > 0);
                    format!("Reconnecting to {name} — attempt {attempt} in {secs} s")
                }
                None => format!("Reconnecting to {name} — attempt {attempt}…"),
            };
            out.push(Event::Reconnecting {
                si,
                text,
                waiting: s.reconnect_pending,
            });
        }
        if let Some(alert) = &s.alert {
            // a reconnect already in flight answers a connection error
            let covered = (alert.kind == AlertKind::Connection && (reconnecting || s.connecting))
                // the assistant it would open is already on screen
                || (alert.kind == AlertKind::NickServ
                    && app.ui.nickserv_setup.as_ref().is_some_and(|n| n.session == s.id));
            if !covered {
                let text = if several {
                    format!("{name}: {}", alert.text)
                } else {
                    alert.text.clone()
                };
                let action = match alert.kind {
                    AlertKind::NickInUse => Some(("Change nick", Action::ChangeNick)),
                    AlertKind::Auth => Some(("Identity…", Action::OpenIdentity)),
                    AlertKind::Connection if !s.connected => {
                        Some(("Reconnect", Action::Reconnect(si)))
                    }
                    AlertKind::Connection => None,
                    AlertKind::NickServ => Some(("Set up NickServ", Action::NickServ(si))),
                };
                out.push(Event::Alert { si, text, action });
            }
        }
        if s.connected && s.tls_unverified {
            let at = *view.composer.tls_toasts.entry(s.id).or_insert(now);
            if let Some(opacity) = toast_opacity(at, now, reduce_motion) {
                out.push(Event::TlsUnverified {
                    sid: s.id,
                    // short: a toast neither wraps nor elides
                    text: format!("{name}: TLS certificate not verified"),
                    at,
                    opacity,
                });
            }
        }
    }
    view.composer.tls_toasts.retain(|sid, _| {
        app.session(*sid)
            .is_some_and(|s| s.connected && s.tls_unverified)
    });
    out
}

/// What the user did to a toast this frame.
enum Outcome {
    DismissNotice(u64),
    DismissAlert(usize),
    Act(Action),
}

pub trait EventStrip {
    fn ui_event_strip(&mut self, view: &mut ViewState, ui: &mut egui::Ui);
}

impl EventStrip for IrcApp {
    fn ui_event_strip(&mut self, view: &mut ViewState, ui: &mut egui::Ui) {
        let now = Instant::now();
        let reduce_motion = crate::platform::reduce_motion();
        let events = collect(self, view, now, reduce_motion);
        if events.is_empty() {
            return;
        }
        let pal = theme::pal(ui);
        let outcome = show_toasts(ui, pal, view, &events);

        // Countdowns tick once a second; a fade needs every frame; a toast
        // must still be retired when nothing else repaints.
        for ev in &events {
            match ev {
                Event::Notice {
                    kind: NoticeKind::Info,
                    at,
                    opacity,
                    ..
                }
                | Event::TlsUnverified { at, opacity, .. } => {
                    if *opacity < 1.0 {
                        ui.ctx().request_repaint();
                    } else {
                        let fade = if reduce_motion {
                            Duration::ZERO
                        } else {
                            NOTICE_FADE
                        };
                        let fade_at = *at + NOTICE_LIFE - fade;
                        ui.ctx()
                            .request_repaint_after(fade_at.saturating_duration_since(now));
                    }
                }
                Event::Reconnecting { waiting: true, .. } => {
                    ui.ctx().request_repaint_after(Duration::from_millis(250));
                }
                _ => {}
            }
        }

        match outcome {
            Some(Outcome::DismissNotice(id)) => self.dismiss_notice(id),
            Some(Outcome::DismissAlert(si)) => {
                if let Some(s) = self.sessions.get_mut(si) {
                    s.alert = None;
                }
            }
            Some(Outcome::Act(action)) => match action {
                Action::RetryNow(si) | Action::Reconnect(si) => self.reconnect_now(si),
                Action::ChangeNick => {
                    self.ui.input = "/nick ".into();
                    self.ui.focus_input = true;
                }
                Action::OpenIdentity => self.open_identity_modal(),
                Action::NickServ(si) => {
                    if let Some(id) = self.sessions.get(si).map(|s| s.id) {
                        self.open_nickserv_setup(id);
                    }
                }
            },
            None => {}
        }
    }
}

/// The semantic role a toast is tinted with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Role {
    Success,
    Warning,
    Danger,
}

impl Role {
    fn color(self, pal: Palette) -> egui::Color32 {
        match self {
            Role::Success => pal.success,
            Role::Warning => pal.warning,
            Role::Danger => pal.danger,
        }
    }

    fn icon(self) -> ComposerIcon {
        match self {
            Role::Success => ComposerIcon::Check,
            Role::Warning | Role::Danger => ComposerIcon::Alert,
        }
    }
}

/// What sets one toast apart from the others.
struct ToastSpec<'a> {
    id: egui::Id,
    role: Role,
    text: &'a str,
    opacity: f32,
    /// Width kept free for the toast's buttons; zero when it has none.
    reserve: f32,
}

fn toast_spec(ev: &Event) -> ToastSpec<'_> {
    let (id, role, text, opacity, reserve) = match ev {
        Event::Notice {
            id,
            kind,
            text,
            opacity,
            ..
        } => (
            egui::Id::unique(("notice_toast", id)),
            match kind {
                NoticeKind::Info => Role::Success,
                NoticeKind::Error => Role::Danger,
            },
            text,
            *opacity,
            if *kind == NoticeKind::Error {
                36.0
            } else {
                0.0
            },
        ),
        Event::Reconnecting { si, text, waiting } => (
            egui::Id::unique(("reconnect_toast", si)),
            Role::Warning,
            text,
            1.0,
            if *waiting { 96.0 } else { 0.0 },
        ),
        Event::Alert { si, text, action } => (
            egui::Id::unique(("alert_toast", si)),
            Role::Danger,
            text,
            1.0,
            if action.is_some() { 132.0 } else { 36.0 },
        ),
        Event::TlsUnverified {
            sid, text, opacity, ..
        } => (
            egui::Id::unique(("tls_toast", sid)),
            Role::Warning,
            text,
            *opacity,
            0.0,
        ),
    };
    ToastSpec {
        id,
        role,
        text,
        opacity,
        reserve,
    }
}

/// The toasts, floating just above the middle of the bottom area, each
/// fitted to its text (elided past the window's width) and stacked upward —
/// overlaid on the content rather than laid out, so nothing else moves.
fn show_toasts(
    ui: &egui::Ui,
    pal: Palette,
    view: &mut ViewState,
    events: &[Event],
) -> Option<Outcome> {
    let mut outcome = None;
    let mut bottom = ui.max_rect().top() - 6.0;
    let center = ui.max_rect().center().x;
    let max_w = ui.max_rect().width() - 16.0;
    for ev in events.iter().rev() {
        let t = toast_spec(ev);
        let color = t.role.color(pal);
        let has_controls = t.reserve > 0.0;
        let area = egui::Area::new(t.id)
            .order(egui::Order::Foreground)
            .interactable(has_controls)
            .fixed_pos(egui::pos2(center, bottom))
            .pivot(egui::Align2::CENTER_BOTTOM)
            .show(ui.ctx(), |ui| {
                ui.multiply_opacity(t.opacity);
                let base = theme::tint(pal, color);
                // buttons bring their own 32px hit targets, so a toast with
                // buttons drops its vertical padding instead of growing
                let margin = if has_controls {
                    egui::Margin {
                        left: 10,
                        right: 2,
                        top: 0,
                        bottom: 0,
                    }
                } else {
                    egui::Margin::symmetric(10, 6)
                };
                egui::Frame::new()
                    .fill(base)
                    .stroke(egui::Stroke::new(1.0, theme::lift(pal, base, 0.08)))
                    .corner_radius(theme::rounding())
                    .inner_margin(margin)
                    .show(ui, |ui| {
                        let g = theme::elided(
                            ui,
                            t.text,
                            egui::TextStyle::Body.resolve(ui.style()),
                            pal.text,
                            max_w - 46.0 - t.reserve,
                        );
                        // one row as tall as its tallest item, everything
                        // centered in it: the text lines up with the buttons
                        let row_h = if has_controls {
                            32.0
                        } else {
                            g.size().y.max(16.0)
                        };
                        let layout = egui::Layout::left_to_right(egui::Align::Center);
                        ui.allocate_ui_with_layout(egui::vec2(max_w, row_h), layout, |ui| {
                            let (r, _) = ui
                                .allocate_exact_size(egui::vec2(16.0, 16.0), egui::Sense::hover());
                            super::paint_icon(ui.painter(), t.role.icon(), r, color);
                            ui.add(egui::Label::new(egui::WidgetText::Galley(g)).selectable(false))
                                .on_hover_text(t.text);
                            toast_controls(ui, pal, view, ev, color)
                        })
                        .inner
                    })
                    .inner
            });
        if let Some(o) = area.inner {
            outcome = Some(o);
        }
        bottom = area.response.rect.top() - 6.0;
    }
    outcome
}

/// The toast's buttons, after its text, and which one was clicked.
fn toast_controls(
    ui: &mut egui::Ui,
    pal: Palette,
    view: &mut ViewState,
    ev: &Event,
    color: egui::Color32,
) -> Option<Outcome> {
    let mut outcome = None;
    match ev {
        Event::Notice {
            id,
            kind: NoticeKind::Error,
            ..
        } => {
            if dismiss_button(ui, pal, view, "Dismiss").clicked() {
                outcome = Some(Outcome::DismissNotice(*id));
            }
        }
        Event::Reconnecting {
            si, waiting: true, ..
        } => {
            if action_button(ui, pal, view, "Retry now", color).clicked() {
                outcome = Some(Outcome::Act(Action::RetryNow(*si)));
            }
        }
        Event::Alert { si, action, .. } => {
            if let Some((label, act)) = action {
                if action_button(ui, pal, view, label, color).clicked() {
                    outcome = Some(Outcome::Act(*act));
                }
            }
            if dismiss_button(ui, pal, view, "Dismiss").clicked() {
                outcome = Some(Outcome::DismissAlert(*si));
            }
        }
        _ => {}
    }
    outcome
}

/// A toast's inline action: a tinted pill in the toast's color, its click
/// target the full toast height.
fn action_button(
    ui: &mut egui::Ui,
    pal: Palette,
    view: &mut ViewState,
    label: &str,
    color: egui::Color32,
) -> egui::Response {
    let font = egui::TextStyle::Button.resolve(ui.style());
    let g = theme::elided(ui, label, font, pal.text, f32::INFINITY);
    let size = egui::vec2(g.size().x + 20.0, 32.0);
    let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click());
    let pill = egui::Rect::from_center_size(rect.center(), egui::vec2(size.x, 24.0));
    let base = theme::lift(pal, theme::tint(pal, color), 0.06);
    let fill = if resp.is_pointer_button_down_on() {
        theme::lift(pal, base, 0.16)
    } else if resp.hovered() {
        theme::lift(pal, base, 0.08)
    } else {
        base
    };
    let p = ui.painter();
    p.rect_filled(pill, theme::pill_rounding(), fill);
    p.rect_stroke(
        pill,
        theme::pill_rounding(),
        egui::Stroke::new(1.0, color),
        egui::StrokeKind::Inside,
    );
    p.galley(pill.center() - g.size() / 2.0, g, pal.text);
    super::focus_ring(ui, pal, &resp);
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
    view.composer.frame_controls.push(resp.id);
    resp
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxchat_core::model::SessionAlert;

    fn events(app: &mut IrcApp, view: &mut ViewState, now: Instant) -> Vec<Event> {
        collect(app, view, now, false)
    }

    #[test]
    fn nothing_happening_means_no_toasts() {
        let mut app = IrcApp::for_test();
        let mut view = ViewState::default();
        assert!(events(&mut app, &mut view, Instant::now()).is_empty());
    }

    #[test]
    fn an_info_notice_fades_then_retires() {
        let mut app = IrcApp::for_test();
        let mut view = ViewState::default();
        app.notify(NoticeKind::Info, "Settings saved");
        let at = app.ui.notices[0].at;
        let opacity = |evs: Vec<Event>| match evs.as_slice() {
            [Event::Notice { opacity, .. }] => *opacity,
            other => panic!("unexpected toasts {other:?}"),
        };
        assert_eq!(opacity(events(&mut app, &mut view, at)), 1.0);
        let fading = opacity(events(
            &mut app,
            &mut view,
            at + NOTICE_LIFE - NOTICE_FADE / 2,
        ));
        assert!(
            fading > 0.0 && fading < 1.0,
            "half-way through the fade: {fading}"
        );
        assert!(events(&mut app, &mut view, at + NOTICE_LIFE).is_empty());
        assert!(app.ui.notices.is_empty(), "a finished notice is dropped");
    }

    #[test]
    fn reduce_motion_skips_the_fade() {
        let mut app = IrcApp::for_test();
        let mut view = ViewState::default();
        app.notify(NoticeKind::Info, "Settings saved");
        let at = app.ui.notices[0].at;
        let evs = collect(
            &mut app,
            &mut view,
            at + NOTICE_LIFE - NOTICE_FADE / 2,
            true,
        );
        assert!(matches!(evs.as_slice(), [Event::Notice { opacity, .. }] if *opacity == 1.0));
    }

    #[test]
    fn an_error_notice_stays_until_dismissed() {
        let mut app = IrcApp::for_test();
        let mut view = ViewState::default();
        app.notify(NoticeKind::Error, "Couldn't save config");
        let later = Instant::now() + Duration::from_secs(60);
        assert_eq!(events(&mut app, &mut view, later).len(), 1);
    }

    #[test]
    fn a_pending_reconnect_counts_down_and_covers_its_connection_error() {
        let mut app = IrcApp::for_test();
        let mut view = ViewState::default();
        let now = Instant::now();
        let s = &mut app.sessions[0];
        s.name = "Abjects".into();
        s.reconnect_pending = true;
        s.reconnect_attempts = 3;
        s.reconnect_at = Some(now);
        s.reconnect_delay = Duration::from_secs(8);
        s.alert = Some(SessionAlert {
            kind: AlertKind::Connection,
            text: "Connection failed: refused".into(),
        });
        let evs = events(&mut app, &mut view, now);
        assert_eq!(
            evs,
            vec![Event::Reconnecting {
                si: 0,
                text: "Reconnecting to Abjects — attempt 3 in 8 s".into(),
                waiting: true,
            }]
        );
    }

    #[test]
    fn alerts_offer_the_fix_that_matches_them() {
        let mut app = IrcApp::for_test();
        let mut view = ViewState::default();
        for (kind, label) in [
            (AlertKind::NickInUse, "Change nick"),
            (AlertKind::Auth, "Identity…"),
            (AlertKind::Connection, "Reconnect"),
            (AlertKind::NickServ, "Set up NickServ"),
        ] {
            app.sessions[0].alert = Some(SessionAlert {
                kind,
                text: "x".into(),
            });
            let evs = events(&mut app, &mut view, Instant::now());
            assert!(
                matches!(evs.as_slice(), [Event::Alert { action: Some((l, _)), .. }] if *l == label),
                "{kind:?}: {evs:?}"
            );
        }
    }

    #[test]
    fn unverified_tls_toasts_once_per_connection() {
        let mut app = IrcApp::for_test();
        let mut view = ViewState::default();
        app.sessions[0].connected = true;
        app.sessions[0].tls_unverified = true;
        let now = Instant::now();
        assert!(matches!(
            events(&mut app, &mut view, now).as_slice(),
            [Event::TlsUnverified { opacity, .. }] if *opacity == 1.0
        ));
        let fading = events(&mut app, &mut view, now + NOTICE_LIFE - NOTICE_FADE / 2);
        assert!(
            matches!(fading.as_slice(), [Event::TlsUnverified { opacity, .. }] if *opacity < 1.0),
            "it fades like \"Settings saved\": {fading:?}"
        );
        assert!(
            events(&mut app, &mut view, now + NOTICE_LIFE).is_empty(),
            "gone once it has run its course"
        );
        assert!(
            events(&mut app, &mut view, now + NOTICE_LIFE * 10).is_empty(),
            "and stays gone for this connection"
        );
        // the connection ends: the next one toasts again
        app.sessions[0].connected = false;
        events(&mut app, &mut view, now);
        assert!(view.composer.tls_toasts.is_empty());
        app.sessions[0].connected = true;
        let later = now + NOTICE_LIFE * 20;
        assert_eq!(events(&mut app, &mut view, later).len(), 1);
    }

    #[test]
    fn running_transfers_stay_in_the_transfers_tab() {
        use oxchat_core::dcc::{DccDirection, DccTransfer, DccTransferStatus};
        use oxchat_core::ids::DccTransferId;
        let mut app = IrcApp::for_test();
        let mut view = ViewState::default();
        app.dcc.transfers.push(DccTransfer {
            id: DccTransferId::new(1),
            peer: "bot".into(),
            session: app.sessions[0].id,
            path: "file.bin".into(),
            filename: "file.bin".into(),
            size: 100,
            received: 40,
            status: DccTransferStatus::Active,
            direction: DccDirection::Receive,
            cmd_tx: None,
            cmd_rx: None,
            listener_stop: None,
            started_at: None,
            last_sample: None,
            rate: 0.0,
        });
        assert!(events(&mut app, &mut view, Instant::now()).is_empty());
    }
}
