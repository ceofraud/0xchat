//! Fixtures shared by the frontend's tests: the imports most of them need,
//! and the synthetic input (clicks, scrolls, key presses) and headless frame
//! helpers more than one module's tests use. Each module keeps its own tests
//! and any helper only it needs.

#![cfg(test)]

pub(crate) use oxchat_core::app::*;
pub(crate) use oxchat_core::config::*;
pub(crate) use oxchat_core::format::*;
pub(crate) use oxchat_core::model::*;

pub(crate) use crate::bars::InputBar;
pub(crate) use crate::helpers::TestFrame as _;
pub(crate) use crate::nav::Rail;
pub(crate) use crate::render::transcript::*;
pub(crate) use crate::tabs::*;

/// Wire a real command channel so `send_raw` lines can be asserted.
pub(crate) fn wire_conn(app: &mut IrcApp) -> std::sync::mpsc::Receiver<oxchat_core::conn::Command> {
    let (_tx, rx) = std::sync::mpsc::channel();
    let (cmd_tx, cmd_rx) = std::sync::mpsc::channel();
    app.sessions[0].conn = Some(oxchat_core::conn::Connection::from_channels(rx, cmd_tx));
    cmd_rx
}

/// A context with egui's default fonts installed, so text lays out the same
/// on every machine.
pub(crate) fn test_ctx() -> eframe::egui::Context {
    let ctx = eframe::egui::Context::default();
    ctx.set_fonts(eframe::egui::FontDefinitions::default());
    ctx
}

/// An event-free frame input for a `width`×`height` window.
pub(crate) fn screen_input(width: f32, height: f32) -> eframe::egui::RawInput {
    eframe::egui::RawInput {
        screen_rect: Some(eframe::egui::Rect::from_min_size(
            eframe::egui::Pos2::ZERO,
            eframe::egui::vec2(width, height),
        )),
        ..Default::default()
    }
}

/// Render one sidebar frame. egui hit-tests clicks against the PREVIOUS
/// frame's widget rects, so an event-free frame must record the layout first.
pub(crate) fn sidebar_frame(
    app: &mut IrcApp,
    ctx: &eframe::egui::Context,
    events: Vec<eframe::egui::Event>,
) {
    let _ = ctx.test_frame(
        eframe::egui::RawInput {
            events,
            ..screen_input(800.0, 600.0)
        },
        |ui| {
            eframe::egui::Panel::left("sidebar_test")
                .exact_size(220.0)
                .show(ui, |ui| {
                    app.ui_channel_column(ui);
                });
        },
    );
}

/// A primary-button click (press then release) at `pos`.
pub(crate) fn click_at(pos: eframe::egui::Pos2) -> Vec<eframe::egui::Event> {
    use eframe::egui::{Event, Modifiers, PointerButton};
    vec![
        Event::PointerMoved(pos),
        Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::default(),
        },
        Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::default(),
        },
    ]
}

/// A mouse-wheel scroll at `pos`. A positive `delta` scrolls toward older
/// content, as a reader does when reading something already scrolled past.
pub(crate) fn wheel_at(pos: eframe::egui::Pos2, delta: f32) -> Vec<eframe::egui::Event> {
    use eframe::egui::{Event, Modifiers, MouseWheelSource, MouseWheelUnit, TouchPhase, Vec2};
    vec![
        // egui only lets a scroll area consume a wheel event while the
        // pointer is over it.
        Event::PointerMoved(pos),
        Event::MouseWheel {
            unit: MouseWheelUnit::Point,
            delta: Vec2::new(0.0, delta),
            phase: TouchPhase::Move,
            modifiers: Modifiers::default(),
            source: MouseWheelSource::Wheel,
        },
    ]
}

/// Every transcript line containing `needle` that this frame actually
/// painted *inside* the viewport, as `(y, text)` ordered top to bottom.
///
/// `needle` excludes the topic bar and nick list from being mistaken for
/// transcript content. The clip-rectangle check excludes the row or two
/// beyond each edge that renderers paint but the reader can't see — a line
/// only counts if the WHOLE of it is inside, since a row hanging half off an
/// edge is exactly what a scroll position being a row out looks like.
pub(crate) fn painted_lines(out: &eframe::egui::FullOutput, needle: &str) -> Vec<(f32, String)> {
    let mut lines: Vec<(f32, String)> = out
        .shapes
        .iter()
        .filter_map(|clipped| match &clipped.shape {
            eframe::egui::Shape::Text(text) => {
                let y = text.pos.y;
                (y >= clipped.clip_rect.top()
                    && y + text.galley.size().y <= clipped.clip_rect.bottom())
                .then(|| (y, text.galley.text().to_string()))
            }
            _ => None,
        })
        .filter(|(_, text)| text.contains(needle))
        .collect();
    lines.sort_by(|a, b| a.0.total_cmp(&b.0));
    lines
}

/// Frames until the transcript stops moving, returning the last one. egui
/// smooths a wheel event out over ~10 following frames, so this waits that
/// drift out first — otherwise a test measuring what moved next would be
/// measuring the tail of its own setup.
pub(crate) fn settle(
    app: &mut IrcApp,
    ctx: &eframe::egui::Context,
    needle: &str,
) -> eframe::egui::FullOutput {
    let mut previous = Vec::new();
    for _ in 0..40 {
        let out = channel_frame(app, ctx, Vec::new());
        let painted = painted_lines(&out, needle);
        if painted == previous && !painted.is_empty() {
            return out;
        }
        previous = painted;
    }
    panic!("the transcript never stopped moving");
}

/// A secondary-button (right-click) press+release at `pos` — opens a
/// widget's context menu.
pub(crate) fn right_click_at(pos: eframe::egui::Pos2) -> Vec<eframe::egui::Event> {
    use eframe::egui::{Event, Modifiers, PointerButton};
    vec![
        Event::PointerMoved(pos),
        Event::PointerButton {
            pos,
            button: PointerButton::Secondary,
            pressed: true,
            modifiers: Modifiers::default(),
        },
        Event::PointerButton {
            pos,
            button: PointerButton::Secondary,
            pressed: false,
            modifiers: Modifiers::default(),
        },
    ]
}

/// Right-click a row (top at `y`) to open its context menu, then click its
/// "Close" item and report whether `done(app)` became true.
///
/// Two egui quirks make this trickier than a plain click: (1) a menu opened
/// this frame is not yet interactive — `context_menu_opened()` only turns
/// true the FOLLOWING frame, once its one-time sizing pass is over, so a
/// settle frame is required first; and (2) the menu's content is inset
/// ~15px on both axes from the right-click position rather than flush
/// against it (verified empirically against this panel structure).
pub(crate) fn close_row_via_context_menu(
    app: &mut IrcApp,
    ctx: &eframe::egui::Context,
    x: f32,
    y: f32,
    done: impl Fn(&IrcApp) -> bool,
) -> bool {
    let click_y = y + 9.0; // ~row's vertical center (row height is 20px)
    sidebar_frame(app, ctx, right_click_at(eframe::egui::pos2(x, click_y)));
    sidebar_frame(app, ctx, vec![]); // let the menu's sizing pass finish
    sidebar_frame(
        app,
        ctx,
        click_at(eframe::egui::pos2(x + 15.0, click_y + 15.0)),
    );
    done(app)
}

/// A primary-button double-click (press, release, press, release) at `pos` —
/// all four land in the same frame and share one `PointerState` `time`, so
/// the second release's `time - last_click_time` is `0.0`, well under egui's
/// 0.3s double-click window with no need to fake elapsed time.
pub(crate) fn double_click_at(pos: eframe::egui::Pos2) -> Vec<eframe::egui::Event> {
    use eframe::egui::{Event, Modifiers, PointerButton};
    let button = |pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::default(),
    };
    vec![
        Event::PointerMoved(pos),
        button(true),
        button(false),
        button(true),
        button(false),
    ]
}

/// Drive one frame of a channel tab in a fixed 800x600 viewport.
pub(crate) fn channel_frame(
    app: &mut IrcApp,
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
                app.ui_channel_tab(ui, 0, 0);
            });
        },
    )
}

/// [`channel_frame`] with an explicit pass timestamp. egui's double/triple
/// click counting is timestamp-based and NOT per-widget, so a long sweep's
/// misses (each advancing the clock by a small predicted delta with the
/// `time: None` default) pile up until a real hit reads as a triple-click
/// instead of a double. Feeding each attempt a `time` far apart from the
/// last keeps every attempt's own click pair isolated.
pub(crate) fn channel_frame_at(
    app: &mut IrcApp,
    ctx: &eframe::egui::Context,
    events: Vec<eframe::egui::Event>,
    time: f64,
) -> eframe::egui::FullOutput {
    ctx.test_frame(
        eframe::egui::RawInput {
            screen_rect: Some(eframe::egui::Rect::from_min_size(
                eframe::egui::Pos2::ZERO,
                eframe::egui::vec2(800.0, 600.0),
            )),
            events,
            time: Some(time),
            ..Default::default()
        },
        |ui| {
            eframe::egui::CentralPanel::default().show(ui, |ui| {
                app.ui_channel_tab(ui, 0, 0);
            });
        },
    )
}

/// One 1000×700 frame with `body` in the central panel.
pub(crate) fn central_frame(
    ctx: &eframe::egui::Context,
    events: Vec<eframe::egui::Event>,
    mut body: impl FnMut(&mut eframe::egui::Ui),
) -> eframe::egui::FullOutput {
    use eframe::egui;
    ctx.test_frame(
        egui::RawInput {
            events,
            ..screen_input(1000.0, 700.0)
        },
        |ui| {
            egui::CentralPanel::default().show(ui, |ui| body(ui));
        },
    )
}

/// Run a dialog body the way `windows::dialog_window` does — each pass laid
/// out at the size the previous pass asked for — until the requested size
/// stops changing, and report that size plus how many passes it took. This
/// is the real feedback loop: growing a window changes the width content
/// wraps to, which changes the height it needs, exactly where a naive
/// fit-to-content oscillates forever instead of settling.
pub(crate) fn settle_dialog(
    size: &crate::windows::DialogSize,
    ui_font_size: f32,
    body: impl FnMut(&mut eframe::egui::Ui),
) -> (eframe::egui::Vec2, usize) {
    let ctx = test_ctx();
    settle_dialog_on(&ctx, size, ui_font_size, body)
}

/// [`settle_dialog`]'s loop, against a `Context` the caller already has, so
/// a test can run it more than once on the same viewport — the way the
/// Networks window keeps one native window across its picker and Add/Edit
/// Server views.
pub(crate) fn settle_dialog_on(
    ctx: &eframe::egui::Context,
    size: &crate::windows::DialogSize,
    ui_font_size: f32,
    mut body: impl FnMut(&mut eframe::egui::Ui),
) -> (eframe::egui::Vec2, usize) {
    use eframe::egui;
    let viewport = ctx.viewport_id();
    let mut last = egui::Vec2::ZERO;
    for pass in 1..=16 {
        let at = crate::windows::fitted_size(ctx, viewport, size);
        // `at` doubling as both screen size AND the OS-reported `inner_rect`
        // is the idealized case: any resize has already landed. A real
        // backend takes a frame or more to catch up — see `dialog_pass`.
        dialog_pass(ctx, size, ui_font_size, at, at, &mut body);
        let now = crate::windows::fitted_size(ctx, viewport, size);
        if now == last {
            return (now, pass);
        }
        last = now;
    }
    panic!("dialog size never settled: still moving at {last:?}");
}

/// Run one `show_and_fit` pass with the screen size and the OS-reported
/// `ViewportInfo::inner_rect` set independently, to simulate a real
/// backend's resize lag where a dialog draws against the OLD `inner_rect`
/// after `dialog_window` already asked for a smaller one. `settle_dialog_on`
/// calls this with both equal (the idealized, already-caught-up case).
pub(crate) fn dialog_pass(
    ctx: &eframe::egui::Context,
    size: &crate::windows::DialogSize,
    ui_font_size: f32,
    screen: eframe::egui::Vec2,
    reported_inner_rect: eframe::egui::Vec2,
    mut body: impl FnMut(&mut eframe::egui::Ui),
) {
    use eframe::egui;
    let mut viewports = egui::ViewportIdMap::default();
    viewports.insert(
        ctx.viewport_id(),
        egui::ViewportInfo {
            inner_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                reported_inner_rect,
            )),
            ..Default::default()
        },
    );
    let _ = ctx.test_frame(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, screen)),
            viewports,
            ..Default::default()
        },
        |ui| {
            crate::theme::apply(
                ui,
                crate::theme::Variant::Dark,
                AccentMode::default(),
                ui_font_size,
                ui_font_size,
            );
            ui.set_style(ui.ctx().global_style());
            crate::windows::show_and_fit(ui, size, &mut body);
        },
    );
}

/// Drive one frame of the network rail alone, inside a fixed-width panel
/// matching the real app's `network_rail` `SidePanel`.
pub(crate) fn rail_frame(
    app: &mut IrcApp,
    ctx: &eframe::egui::Context,
    events: Vec<eframe::egui::Event>,
) {
    let _ = ctx.test_frame(
        eframe::egui::RawInput {
            events,
            ..screen_input(800.0, 600.0)
        },
        |ui| {
            eframe::egui::Panel::left("rail_test")
                .exact_size(crate::nav::modern::RAIL_PANEL_WIDTH)
                .show(ui, |ui| {
                    app.ui_network_rail(ui);
                });
        },
    );
}

/// Times 300 headless 1000×700 frames of `body` after 20 warm-up frames and
/// prints the p50/p95/p99, for the table workloads below.
pub(crate) fn report_table_frames(label: &str, mut body: impl FnMut(&mut eframe::egui::Ui)) {
    use std::time::Instant;
    let ctx = test_ctx();
    let mut samples = Vec::new();
    for frame in 0..320 {
        let start = Instant::now();
        let output = central_frame(&ctx, Vec::new(), &mut body);
        std::hint::black_box(output);
        if frame >= 20 {
            samples.push(start.elapsed());
        }
    }
    samples.sort();
    eprintln!(
        "{label}: headless CPU frame p50 {:?}, p95 {:?}, p99 {:?}",
        samples[samples.len() / 2],
        samples[samples.len() * 95 / 100],
        samples[samples.len() * 99 / 100]
    );
}

/// Every text this frame painted that contains `needle`, clipped or not:
/// what a virtualized list must keep to about a screenful.
pub(crate) fn all_painted(out: &eframe::egui::FullOutput, needle: &str) -> Vec<String> {
    out.shapes
        .iter()
        .filter_map(|clipped| match &clipped.shape {
            eframe::egui::Shape::Text(text) if text.galley.text().contains(needle) => {
                Some(text.galley.text().to_string())
            }
            _ => None,
        })
        .collect()
}

/// Where this frame painted the first text `matches` accepts, and the clip
/// rect it was painted under — a text whose rect leaves its clip rect was
/// laid out but cut off.
pub(crate) fn painted_text(
    out: &eframe::egui::FullOutput,
    matches: impl Fn(&str) -> bool,
) -> Option<(eframe::egui::Rect, eframe::egui::Rect)> {
    out.shapes.iter().find_map(|clipped| match &clipped.shape {
        eframe::egui::Shape::Text(text) if matches(text.galley.text()) => Some((
            eframe::egui::Rect::from_min_size(text.pos, text.galley.size()),
            clipped.clip_rect,
        )),
        _ => None,
    })
}

/// A context with egui's default fonts and the dark brand theme at
/// `ui_font_size` (chat text at its 13pt default).
pub(crate) fn themed_ctx(ui_font_size: f32) -> eframe::egui::Context {
    let ctx = test_ctx();
    crate::theme::apply(
        &ctx,
        crate::theme::Variant::Dark,
        AccentMode::Brand,
        ui_font_size,
        13.0,
    );
    ctx
}

/// Drag the primary button from `start` to `end` across three channel
/// frames — press, move, release — the way a reader marks transcript text.
pub(crate) fn drag_in_channel(
    app: &mut IrcApp,
    ctx: &eframe::egui::Context,
    start: eframe::egui::Pos2,
    end: eframe::egui::Pos2,
) {
    use eframe::egui::{Event, Modifiers, PointerButton};
    let button = |pos, pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::default(),
    };
    channel_frame(
        app,
        ctx,
        vec![Event::PointerMoved(start), button(start, true)],
    );
    channel_frame(app, ctx, vec![Event::PointerMoved(end)]);
    channel_frame(app, ctx, vec![button(end, false)]);
}
