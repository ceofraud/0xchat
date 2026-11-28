//! The status chip at the left of the message input: who you are on the
//! active network and how the link is doing, in one glance — and, on
//! click, the connection's details and a way to leave it.

use std::time::{Duration, Instant};

use eframe::egui;
use oxchat_core::app::IrcApp;
use oxchat_core::format::usermodes_display;

use super::{focus_ring, paint_icon, ComposerIcon};
use crate::theme::{self, Palette};
use crate::view::ViewState;

/// Lag above this turns the status dot from success to warning.
const LAG_WARN: Duration = Duration::from_millis(1000);
/// One full pulse of the connecting dot.
const PULSE_PERIOD: f64 = 1.2;
/// The chip's minimum height, and so its click target. It fills the
/// composer field's height, which grows with larger UI text.
pub(super) const CHIP_H: f32 = 24.0;

/// What the chip shows for the active session.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum ChipState {
    /// No session, or one that is down with nothing in flight.
    Offline,
    /// A connect, registration or reconnect backoff is under way.
    Connecting,
    Connected {
        nick: String,
        /// `+iwxz`, or empty.
        modes: String,
        lag: Option<Duration>,
        away: bool,
    },
}

pub(super) fn chip_state(app: &IrcApp, now: Instant) -> ChipState {
    let Some(s) = app.active_session_index().map(|si| &app.sessions[si]) else {
        return ChipState::Offline;
    };
    if s.registered {
        let modes = if s.usermodes.is_empty() {
            String::new()
        } else {
            usermodes_display(&s.usermodes)
        };
        ChipState::Connected {
            nick: s.current_nick.clone(),
            modes,
            lag: s.lag_at(now),
            away: s.away,
        }
    } else if s.connecting || s.connected || s.reconnect_pending {
        ChipState::Connecting
    } else {
        ChipState::Offline
    }
}

/// `38ms`, or `1.2s` once it's past a second.
fn format_lag(lag: Duration) -> String {
    if lag < Duration::from_secs(1) {
        format!("{}ms", lag.as_millis())
    } else {
        format!("{:.1}s", lag.as_secs_f32())
    }
}

/// What the offline chip's Connect does: restore the last session's
/// servers if there are any to restore, reconnect the network on screen
/// if there is one, and otherwise open Networks to pick one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ConnectTarget {
    Restore,
    Reconnect(usize),
    Networks,
}

fn connect_target(app: &IrcApp) -> ConnectTarget {
    if !app.restore_connections.is_empty() {
        ConnectTarget::Restore
    } else if let Some(si) = app
        .active_session_index()
        .filter(|&si| !app.sessions[si].host.trim().is_empty())
    {
        ConnectTarget::Reconnect(si)
    } else {
        ConnectTarget::Networks
    }
}

/// A popover choice, applied once the popover is done drawing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ChipAction {
    Connect(ConnectTarget),
    Disconnect,
}

/// Draw the chip (and its popover), returning its response.
pub(super) fn status_chip(
    app: &mut IrcApp,
    view: &mut ViewState,
    ui: &mut egui::Ui,
) -> egui::Response {
    let pal = theme::pal(ui);
    let now = Instant::now();
    let state = chip_state(app, now);
    let reduce_motion = crate::platform::reduce_motion();

    let small = egui::TextStyle::Body.resolve(ui.style());
    // (text, font, color) runs after the dot
    let mut runs: Vec<(String, egui::FontId, egui::Color32)> = Vec::new();
    let (dot, pulse, a11y) = match &state {
        ChipState::Offline => {
            runs.push(("offline".into(), small.clone(), pal.text_muted));
            runs.push(("·".into(), small.clone(), pal.text_muted));
            runs.push(("Connect".into(), small.clone(), pal.accent));
            (pal.text_muted, false, "Offline — Connect".to_string())
        }
        ChipState::Connecting => {
            runs.push(("connecting…".into(), small.clone(), pal.text_muted));
            (pal.warning, true, "Connecting".to_string())
        }
        ChipState::Connected {
            nick,
            modes,
            lag,
            away,
        } => {
            runs.push((nick.clone(), small.clone(), pal.text));
            if !modes.is_empty() {
                runs.push((modes.clone(), small.clone(), pal.text_muted));
            }
            if *away {
                runs.push(("away".into(), small.clone(), pal.text_muted));
            }
            let slow = lag.is_some_and(|l| l > LAG_WARN);
            let dot = if slow { pal.warning } else { pal.success };
            let lag_text = lag
                .map(|l| format!(", lag {}", format_lag(l)))
                .unwrap_or_default();
            (
                dot,
                false,
                format!("Connected as {nick}{lag_text} — status menu"),
            )
        }
    };
    let chevron = !matches!(state, ChipState::Offline);

    const PAD_L: f32 = 10.0;
    const PAD_R: f32 = 8.0;
    const DOT: f32 = 8.0;
    const GAP: f32 = 6.0;
    let galleys: Vec<_> = runs
        .into_iter()
        .enumerate()
        .map(|(i, (text, font, color))| {
            // the nick is the one run that can be long
            let max = if i == 0 { 140.0 } else { f32::INFINITY };
            theme::elided(ui, text, font, color, max)
        })
        .collect();
    let text_w: f32 = galleys.iter().map(|g| g.size().x + GAP).sum();
    let width = PAD_L + DOT + GAP + text_w + if chevron { 10.0 } else { 0.0 } + PAD_R;
    let (rect, resp) = ui.allocate_exact_size(
        egui::vec2(width, ui.available_height().max(CHIP_H)),
        egui::Sense::click(),
    );
    view.composer.frame_controls.push(resp.id);

    let p = ui.painter();
    if resp.hovered() || resp.is_pointer_button_down_on() {
        p.rect_filled(rect, theme::rounding(), pal.raised);
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let mut x = rect.left() + PAD_L;
    let cy = rect.center().y;
    let dot_color = if pulse && !reduce_motion {
        let t = ui.input(|i| i.time);
        let phase = (t / PULSE_PERIOD * std::f64::consts::TAU).sin() as f32;
        ui.ctx().request_repaint_after(Duration::from_millis(33));
        dot.gamma_multiply(0.55 + 0.45 * (0.5 + 0.5 * phase))
    } else {
        dot
    };
    if matches!(state, ChipState::Offline) {
        // hollow: "nothing here", not a state color
        p.circle_stroke(
            egui::pos2(x + DOT / 2.0, cy),
            DOT / 2.0 - 0.5,
            egui::Stroke::new(1.3, dot_color),
        );
    } else {
        p.circle_filled(egui::pos2(x + DOT / 2.0, cy), DOT / 2.0, dot_color);
    }
    x += DOT + GAP;
    for g in galleys {
        let size = g.size();
        p.galley(egui::pos2(x, cy - size.y / 2.0), g, pal.text);
        x += size.x + GAP;
    }
    if chevron {
        let r = egui::Rect::from_center_size(egui::pos2(x + 3.0, cy), egui::vec2(10.0, 10.0));
        paint_icon(p, ComposerIcon::Chevron, r, pal.text_muted);
    }
    focus_ring(ui, pal, &resp);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &a11y));

    let mut action = None;
    if matches!(state, ChipState::Offline) {
        let target = connect_target(app);
        let tip = match target {
            ConnectTarget::Restore => "Restore last session's connections".to_string(),
            ConnectTarget::Reconnect(si) => format!("Reconnect to {}", app.session_label(si)),
            ConnectTarget::Networks => "Choose a network to connect to".to_string(),
        };
        if resp.clone().on_hover_text(tip).clicked() {
            action = Some(ChipAction::Connect(target));
        }
    } else {
        egui::Popup::from_toggle_button_response(&resp)
            .id(ui.make_persistent_id("status_chip_popover"))
            .align(egui::RectAlign::TOP_START)
            .gap(6.0)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClick)
            .show(|ui| {
                action = popover(app, view, ui, pal, &state);
            });
    }

    if let Some(a) = action {
        apply(app, a);
    }
    resp
}

/// The popover's body: a summary of the connection, then Disconnect.
fn popover(
    app: &IrcApp,
    view: &mut ViewState,
    ui: &mut egui::Ui,
    pal: Palette,
    state: &ChipState,
) -> Option<ChipAction> {
    let si = app.active_session_index()?;
    let s = &app.sessions[si];
    let label = app.session_label(si);
    let mut action = None;

    ui.add_space(2.0);
    match state {
        ChipState::Connected {
            nick, lag, away, ..
        } => {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(nick).strong().color(pal.text));
                if *away {
                    ui.label(egui::RichText::new("away").small().color(pal.text_muted));
                }
            });
            let tls = if s.tls { "TLS" } else { "plain" };
            theme::caption(ui, pal, &format!("{label} · {}:{} · {tls}", s.host, s.port));
            if let Some(l) = lag {
                theme::caption(ui, pal, &format!("Lag {}", format_lag(*l)));
            }
            if s.tls_unverified {
                ui.label(
                    egui::RichText::new("Certificate not verified")
                        .small()
                        .color(pal.warning),
                );
            }
        }
        _ => {
            ui.label(egui::RichText::new(format!("Connecting to {label}…")).color(pal.text));
            theme::caption(ui, pal, &s.status);
        }
    }
    let leave = if matches!(state, ChipState::Connected { .. }) {
        "Disconnect"
    } else {
        "Cancel connecting"
    };
    // Sized to the text above it, not to the popup's Area — whose
    // available width is the whole screen, so `theme::hairline` or an
    // `available_width` button would stretch the popover across it.
    let font = egui::TextStyle::Button.resolve(ui.style());
    let button_w = theme::elided(ui, leave, font, pal.danger, f32::INFINITY)
        .size()
        .x
        + 2.0 * ui.spacing().button_padding.x;
    let width = ui.min_rect().width().max(button_w);
    ui.add_space(4.0);
    let (line, _) = ui.allocate_exact_size(egui::vec2(width, 1.0), egui::Sense::hover());
    ui.painter().hline(
        line.x_range(),
        line.center().y,
        egui::Stroke::new(1.0, pal.border),
    );
    ui.add_space(2.0);
    let resp = ui.add(
        egui::Button::new(egui::RichText::new(leave).color(pal.danger))
            .frame_when_inactive(false)
            .min_size(egui::vec2(width, 32.0)),
    );
    view.composer.frame_controls.push(resp.id);
    if resp.clicked() {
        action = Some(ChipAction::Disconnect);
    }
    action
}

fn apply(app: &mut IrcApp, action: ChipAction) {
    match action {
        ChipAction::Connect(ConnectTarget::Restore) => app.restore_connections(),
        ChipAction::Connect(ConnectTarget::Reconnect(si)) => app.reconnect_now(si),
        ChipAction::Connect(ConnectTarget::Networks) => app.open_networks_modal(),
        ChipAction::Disconnect => {
            if let Some(si) = app.active_session_index() {
                app.sessions[si].disconnect();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chip_follows_the_session_through_its_states() {
        let mut app = IrcApp::for_test();
        let now = Instant::now();
        assert_eq!(chip_state(&app, now), ChipState::Offline);
        app.sessions[0].connecting = true;
        assert_eq!(chip_state(&app, now), ChipState::Connecting);
        app.sessions[0].connecting = false;
        app.sessions[0].reconnect_pending = true;
        assert_eq!(chip_state(&app, now), ChipState::Connecting);
        let s = &mut app.sessions[0];
        s.reconnect_pending = false;
        s.connected = true;
        s.registered = true;
        s.usermodes = vec!['i', 'w'];
        s.lag = Some(Duration::from_millis(38));
        assert_eq!(
            chip_state(&app, now),
            ChipState::Connected {
                nick: "tester".into(),
                modes: "+iw".into(),
                lag: Some(Duration::from_millis(38)),
                away: false,
            }
        );
    }

    #[test]
    fn no_session_at_all_is_offline() {
        let mut app = IrcApp::for_test();
        app.sessions.clear();
        app.ui.active = oxchat_core::model::Tab::Connect;
        assert_eq!(chip_state(&app, Instant::now()), ChipState::Offline);
        assert_eq!(connect_target(&app), ConnectTarget::Networks);
        app.restore_connections = vec!["irc.test:6667".into()];
        assert_eq!(connect_target(&app), ConnectTarget::Restore);
    }

    #[test]
    fn lag_reads_in_ms_then_seconds() {
        assert_eq!(format_lag(Duration::from_millis(38)), "38ms");
        assert_eq!(format_lag(Duration::from_millis(1250)), "1.2s");
    }
}
