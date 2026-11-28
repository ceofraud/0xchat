//! Studio navigation: server tabs and a conversation strip across the top.
//!
//! Unlike the Modern rail and Classic tree, Studio spends the left edge on
//! the active conversation. It still delegates every state transition to
//! `IrcApp`, so unread handling, tab closing, and DCC lifetime stay shared.

use eframe::egui;
use oxchat_core::app::helpers::has_tabs;
use oxchat_core::app::*;
use oxchat_core::ids::{ChannelId, SessionId};
use oxchat_core::model::*;

use super::shared::{
    activity_badge, app_menu, apply_dialog_opens, apply_nav_actions, apply_rejoin_action,
    close_on_middle_or_menu, session_activity, DialogOpens,
};
use crate::theme::{self, SidebarBadge};
use crate::view::StudioView;

pub trait Studio {
    fn ui_studio_chrome(&mut self, view: &mut StudioView, ui: &mut egui::Ui);
}

/// The network the active tab belongs to, or `None` for an app-level view
/// such as Transfers or the XDCC browser.
fn active_network(app: &IrcApp) -> Option<SessionId> {
    match app.ui.active {
        Tab::DccChat(id) => app.dcc.chat_index(id).map(|i| app.dcc.chats[i].session),
        tab => tab_session(&tab),
    }
}

/// The network Studio is currently browsing. Conversation tabs always win;
/// app-level views retain the last network picked from the switcher.
fn selected_network(app: &IrcApp, view: &mut StudioView) -> Option<SessionId> {
    if let Some(sid) = active_network(app) {
        view.selected_network = Some(sid);
    }
    let selected = view
        .selected_network
        .filter(|sid| app.session(*sid).is_some_and(has_tabs))
        .or_else(|| app.sessions.iter().find(|s| has_tabs(s)).map(|s| s.id));
    view.selected_network = selected;
    selected
}

fn tab_context(tab: Tab) -> Option<TabContext> {
    match tab {
        Tab::Server(sid) => Some(TabContext::Server(sid)),
        Tab::ChannelList(sid) => Some(TabContext::ChannelList(sid)),
        Tab::Motd(sid) => Some(TabContext::Motd(sid)),
        Tab::Channel(sid, cid) => Some(TabContext::Channel(sid, cid)),
        Tab::Private(sid, did) => Some(TabContext::Private(sid, did)),
        Tab::Dcc => Some(TabContext::Dcc),
        Tab::DccChat(id) => Some(TabContext::DccChat(id)),
        Tab::XdccBrowser => Some(TabContext::XdccBrowser),
        Tab::Connect => None,
    }
}

fn tab_badge(app: &IrcApp, tab: Tab, pal: theme::Palette) -> SidebarBadge {
    match tab {
        Tab::Server(sid) => app
            .session(sid)
            .map_or(SidebarBadge::None, |s| activity_badge(s.activity, pal)),
        Tab::Channel(sid, cid) => app
            .session(sid)
            .and_then(|s| s.channel_by_id(cid))
            .map_or(SidebarBadge::None, |c| activity_badge(c.activity, pal)),
        Tab::Private(sid, did) => app
            .session(sid)
            .and_then(|s| s.dm_by_id(did))
            .map_or(SidebarBadge::None, |d| activity_badge(d.activity, pal)),
        Tab::Dcc | Tab::DccChat(_) => SidebarBadge::Count(app.unread_for(&tab)),
        _ => SidebarBadge::None,
    }
}

fn paint_badge(ui: &egui::Ui, response: &egui::Response, badge: SidebarBadge, pal: theme::Palette) {
    let color = match badge {
        SidebarBadge::Count(n) if n > 0 => Some(pal.danger),
        SidebarBadge::Any => Some(pal.accent),
        SidebarBadge::Dot(color) => Some(color),
        SidebarBadge::None | SidebarBadge::Count(_) => None,
    };
    if let Some(color) = color {
        ui.painter().circle_filled(
            egui::pos2(response.rect.right() - 6.0, response.rect.top() + 6.0),
            3.0,
            color,
        );
    }
}

#[derive(Clone, Copy)]
struct UtilityLayout<'a> {
    active: Tab,
    transfers_unread: usize,
    transfers_label: &'a str,
    compact_transfers: bool,
    compact_menu: bool,
    active_menu: bool,
    icons: bool,
    pal: theme::Palette,
}

/// Visible width of a toolbar button's painted glyph, and the space it plus
/// its gap take ahead of the label. Both scale with the button font so the
/// icons keep pace with the UI text size.
fn icon_extent(font_size: f32) -> f32 {
    font_size * 0.55
}

fn icon_lead(font_size: f32) -> f32 {
    font_size
}

/// A toolbar button with `icon` painted ahead of `label`, or on its own
/// when `label` is empty. The label is laid out with leading space for the
/// icon, so the button keeps egui's own sizing, fill, and hover visuals.
fn utility_button(
    ui: &mut egui::Ui,
    icon: Option<theme::FooterGlyph>,
    label: &str,
    active: bool,
    pal: theme::Palette,
) -> egui::Response {
    let font_id = egui::TextStyle::Button.resolve(ui.style());
    let size = font_id.size;
    let button = match icon {
        None => egui::Button::new(label),
        Some(_) if label.is_empty() => {
            let width = icon_extent(size) + 2.0 * ui.spacing().button_padding.x;
            egui::Button::new("").min_size(egui::vec2(width, 0.0))
        }
        Some(_) => {
            let mut job = egui::text::LayoutJob::default();
            job.append(
                label,
                icon_lead(size),
                egui::TextFormat::simple(font_id, egui::Color32::PLACEHOLDER),
            );
            egui::Button::new(job)
        }
    };
    let button = if active {
        button
            .fill(pal.sel)
            .stroke(egui::Stroke::new(1.0_f32, pal.accent))
    } else {
        button
    };
    let response = ui.add(button);
    let Some(icon) = icon else {
        return response;
    };
    let rect = response.rect;
    let center = if label.is_empty() {
        rect.center()
    } else {
        egui::pos2(
            rect.left() + ui.spacing().button_padding.x + icon_extent(size) * 0.5,
            rect.center().y,
        )
    };
    theme::paint_glyph_centered(
        ui.painter(),
        icon,
        center,
        icon_extent(size),
        ui.style().interact(&response).text_color(),
    );
    response
}

fn utility_controls(
    ui: &mut egui::Ui,
    layout: UtilityLayout<'_>,
    activate: &mut Option<Tab>,
    opens: &mut DialogOpens,
) {
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        let icon = |glyph| layout.icons.then_some(glyph);
        // Rightmost: the hamburger, opening the same menu as Modern's rail
        // tile — Identity and Settings; Networks keeps its own button.
        let menu_label = if layout.compact_menu { "" } else { "Menu" };
        let menu = utility_button(
            ui,
            Some(theme::FooterGlyph::Menu),
            menu_label,
            layout.active_menu,
            layout.pal,
        )
        .on_hover_text("Menu");
        // A fixed id: the controls sit in the top row or, with large
        // text, a stacked row of their own, and the popup must stay open
        // across that move.
        app_menu(
            &menu,
            egui::Id::unique("studio_app_menu"),
            egui::RectAlign::BOTTOM_END,
            layout.pal,
            false,
            opens,
        );
        if utility_button(
            ui,
            icon(theme::FooterGlyph::Xdcc),
            "XDCC",
            layout.active == Tab::XdccBrowser,
            layout.pal,
        )
        .clicked()
        {
            *activate = Some(Tab::XdccBrowser);
        }
        let mut transfers_response = utility_button(
            ui,
            icon(theme::FooterGlyph::Transfers),
            layout.transfers_label,
            layout.active == Tab::Dcc,
            layout.pal,
        );
        if layout.compact_transfers {
            transfers_response = transfers_response.on_hover_text(format!(
                "{} pending offers or active transfers",
                layout.transfers_unread
            ));
            paint_badge(
                ui,
                &transfers_response,
                SidebarBadge::Count(layout.transfers_unread),
                layout.pal,
            );
        }
        if transfers_response.clicked() {
            *activate = Some(Tab::Dcc);
        }
    });
}

/// Channel tabs extend the standard close menu with the same rejoin action
/// used by the other navigation shells. Keep it in one context menu: egui
/// associates one popup with a response, so attaching separate menus would
/// make one action shadow the other.
fn channel_context_menu(
    response: &egui::Response,
    sid: SessionId,
    cid: ChannelId,
    close: &mut Option<TabContext>,
    rejoin: &mut Option<(SessionId, ChannelId)>,
) {
    if response.middle_clicked() {
        *close = Some(TabContext::Channel(sid, cid));
    }
    response.context_menu(|ui| {
        if ui.button("Close").clicked() {
            *close = Some(TabContext::Channel(sid, cid));
        }
        ui.separator();
        if ui.button("Rejoin").clicked() {
            *rejoin = Some((sid, cid));
        }
    });
}

impl Studio for IrcApp {
    fn ui_studio_chrome(&mut self, view: &mut StudioView, ui: &mut egui::Ui) {
        let sid = selected_network(self, view);
        // App-level views keep the last network's conversations in the lower
        // strip, but its server tab must not look selected next to them.
        let highlighted_network = active_network(self);
        let mut activate = None;
        let mut close = None;
        let mut rejoin: Option<(SessionId, ChannelId)> = None;
        let mut opens = DialogOpens::default();
        // Build display labels before the panel borrows `self` for actions.
        // `session_label` supplies the host and "Server" fallbacks that a
        // freshly connected or unnamed saved network needs.
        let networks: Vec<(SessionId, bool, bool, String)> = (0..self.sessions.len())
            .filter(|&si| has_tabs(&self.sessions[si]))
            .map(|si| {
                let (mentioned, unread) = session_activity(&self.sessions[si]);
                (
                    self.sessions[si].id,
                    mentioned,
                    unread,
                    self.session_label(si).to_string(),
                )
            })
            .collect();
        let scroll_to_active = view.last_strip_tab != Some(self.ui.active);
        let scroll_to_network = view.last_network != sid;

        // Each server remains a tab in the top bar; overflow scrolls within
        // that strip. Utility controls stay on the right and use a second
        // row when large text leaves too little room for the server strip.
        egui::Panel::top("studio_navigation").show(ui, |ui| {
            let pal = theme::pal(ui);
            let transfers_unread = self.unread_for(&Tab::Dcc);
            let full_transfers_label = if transfers_unread > 0 {
                format!("Transfers · {transfers_unread}")
            } else {
                "Transfers".to_string()
            };
            let compact_transfers_label = if transfers_unread > 0 {
                "Transfers  "
            } else {
                "Transfers"
            };
            let font_id = egui::TextStyle::Button.resolve(ui.style());
            let [mut transfers_width, mut compact_transfers_width, mut xdcc_width, mut menu_width, mut networks_label_width] =
                ui.fonts_mut(|fonts| {
                    [
                        full_transfers_label.as_str(),
                        compact_transfers_label,
                        "XDCC",
                        "Menu",
                        "Networks",
                    ]
                    .map(|label| {
                        fonts
                            .layout_no_wrap(label.to_owned(), font_id.clone(), pal.text)
                            .size()
                            .x
                    })
                });
            let menu_icon_width = icon_extent(font_id.size);
            let spacing = ui.spacing();
            // Three controls have six horizontal paddings, two gaps among
            // them, and one gap between Transfers and the Networks button.
            let controls_width = |transfers: f32, menu: f32, xdcc: f32| {
                transfers + xdcc + menu
                    + 6.0 * spacing.button_padding.x
                    + 3.0 * spacing.item_spacing.x
            };
            let networks_button_reserve = |networks: f32| {
                networks + 2.0 * spacing.button_padding.x + spacing.item_spacing.x
            };
            let preferred_server_width = 120.0;
            // Menu always shows its hamburger, so it always carries the
            // icon's lead. The other icons are the first thing to give up
            // when space is short: the named buttons keep their words at
            // the minimum window width.
            let lead = icon_lead(font_id.size);
            menu_width += lead;
            let icons = ui.available_width()
                - controls_width(transfers_width, menu_width, xdcc_width)
                - networks_button_reserve(networks_label_width)
                - 3.0 * lead
                >= preferred_server_width;
            if icons {
                for width in [
                    &mut transfers_width,
                    &mut compact_transfers_width,
                    &mut xdcc_width,
                    &mut networks_label_width,
                ] {
                    *width += lead;
                }
            }
            let mut controls_width = controls_width(transfers_width, menu_width, xdcc_width);
            let networks_button_reserve = networks_button_reserve(networks_label_width);
            // At the minimum window width, large UI text can squeeze the
            // selected server down to an unreadable sliver. Keep the other
            // two destinations named and show Menu as its bare hamburger.
            let compact_menu = ui.available_width() - controls_width - networks_button_reserve
                < preferred_server_width;
            if compact_menu {
                controls_width -= menu_width - menu_icon_width;
            }
            // A growing transfer count must not push the selected server
            // out of view. The dot keeps its activity visible in this case.
            let compact_transfers = ui.available_width() - controls_width - networks_button_reserve
                < preferred_server_width
                && transfers_unread > 0;
            if compact_transfers {
                controls_width -= transfers_width - compact_transfers_width;
            }
            // Keep the full Networks label and a useful server viewport even
            // at the largest UI text size. The utilities can occupy another
            // row in this top panel when compact labels still will not fit.
            let stack_utilities = ui.available_width() - controls_width - networks_button_reserve
                < preferred_server_width;
            let inline_transfers_label = if compact_transfers {
                compact_transfers_label
            } else {
                &full_transfers_label
            };
            let inline_utilities = UtilityLayout {
                active: self.ui.active,
                transfers_unread,
                transfers_label: inline_transfers_label,
                compact_transfers,
                compact_menu,
                active_menu: self.ui.identity_open || self.ui.prefs_open,
                icons,
                pal,
            };
            const TOOLBAR_PAD_Y: f32 = 3.0;
            ui.add_space(TOOLBAR_PAD_Y);
            let upper_row = ui.horizontal(|ui| {
                let reserved_controls = if stack_utilities { 0.0 } else { controls_width };
                let server_width =
                    (ui.available_width() - reserved_controls - networks_button_reserve).max(88.0);
                ui.allocate_ui_with_layout(
                    egui::vec2(server_width, ui.spacing().interact_size.y),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        egui::ScrollArea::horizontal()
                            .id_salt("studio_server_strip")
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    if networks.is_empty() {
                                        ui.weak("No servers");
                                    }
                                    for (network_id, mentioned, unread, label) in &networks {
                                        let badge = if *mentioned {
                                            SidebarBadge::Dot(pal.danger)
                                        } else if *unread {
                                            SidebarBadge::Dot(pal.accent)
                                        } else {
                                            SidebarBadge::None
                                        };
                                        let label = if badge == SidebarBadge::None {
                                            label.clone()
                                        } else {
                                            format!("{label}  ")
                                        };
                                        let response =
                                            crate::theme::selectable(ui, Some(*network_id) == highlighted_network, label);
                                        paint_badge(ui, &response, badge, pal);
                                        if scroll_to_network && Some(*network_id) == sid {
                                            response.scroll_to_me(Some(egui::Align::Center));
                                        }
                                        if response.clicked() {
                                            view.selected_network = Some(*network_id);
                                            activate = Some(Tab::Server(*network_id));
                                        }
                                        close_on_middle_or_menu(
                                            &response,
                                            TabContext::Server(*network_id),
                                            &mut close,
                                        );
                                    }
                                });
                            });
                    },
                );
                if utility_button(
                    ui,
                    icons.then_some(theme::FooterGlyph::Networks),
                    "Networks",
                    false,
                    pal,
                )
                    .clicked()
                {
                    opens.networks = true;
                }
                if !stack_utilities {
                    utility_controls(ui, inline_utilities, &mut activate, &mut opens);
                }
            });
            let upper_band_center = if stack_utilities {
                ui.horizontal(|ui| {
                    utility_controls(
                        ui,
                        UtilityLayout {
                            transfers_label: &full_transfers_label,
                            compact_transfers: false,
                            compact_menu: false,
                            ..inline_utilities
                        },
                        &mut activate,
                        &mut opens,
                    );
                })
                .response
                .rect
                .center()
                .y
            } else {
                upper_row.response.rect.center().y
            };
            ui.add_space(TOOLBAR_PAD_Y);
            ui.add_space(1.0);
            let lower_row = egui::ScrollArea::horizontal()
                .id_salt("studio_conversation_strip")
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let Some(sid) = sid else {
                            ui.weak("Connect to a network to start a conversation");
                            return;
                        };
                        let Some(si) = self.session_index(sid) else {
                            return;
                        };
                        let s = &self.sessions[si];
                        let mut tabs = vec![(Tab::Server(sid), "Server".to_string())];
                        if s.channel_list_open {
                            tabs.push((Tab::ChannelList(sid), "Channel list".to_string()));
                        }
                        if s.motd_open {
                            tabs.push((Tab::Motd(sid), "MOTD".to_string()));
                        }
                        tabs.extend(
                            s.channels
                                .iter()
                                .map(|c| (Tab::Channel(sid, c.id), c.name.clone())),
                        );
                        tabs.extend(
                            s.dms
                                .iter()
                                .map(|d| (Tab::Private(sid, d.id), format!("@{}", d.nick))),
                        );
                        tabs.extend(
                            self.dcc
                                .chats
                                .iter()
                                .filter(|c| c.session == sid)
                                .map(|c| (Tab::DccChat(c.id), format!("{} (chat)", c.peer))),
                        );
                        for (tab, mut label) in tabs {
                            let badge = tab_badge(self, tab, pal);
                            // Give the painted dot room only when it appears.
                            if !matches!(badge, SidebarBadge::None | SidebarBadge::Count(0)) {
                                label.push_str("  ");
                            }
                            let active = self.ui.active == tab;
                            let response = crate::theme::selectable(ui, active, label);
                            paint_badge(ui, &response, badge, pal);
                            if active && scroll_to_active {
                                response.scroll_to_me(Some(egui::Align::Center));
                            }
                            if response.clicked() {
                                activate = Some(tab);
                            }
                            if let Tab::Channel(channel_sid, cid) = tab {
                                channel_context_menu(
                                    &response,
                                    channel_sid,
                                    cid,
                                    &mut close,
                                    &mut rejoin,
                                );
                            } else if let Some(context) = tab_context(tab) {
                                close_on_middle_or_menu(&response, context, &mut close);
                            }
                        }
                    })
                });
            // A small extra inset balances the rasterized panel and tab edges
            // at 2x pixel scale.
            ui.add_space(-2.25);
            // The usual hairline lands at the next layout cursor, which is
            // visibly closer to the lower row. Place it halfway between the
            // centers of the two bands so their padding reads evenly.
            let divider_y = (upper_band_center + lower_row.inner.response.rect.center().y) * 0.5;
            ui.painter().hline(
                upper_row.response.rect.x_range(),
                divider_y,
                egui::Stroke::new(1.0_f32, pal.border),
            );
        });
        view.last_network = sid;
        view.last_strip_tab = Some(self.ui.active);

        apply_dialog_opens(self, opens);
        apply_nav_actions(self, activate, close);
        apply_rejoin_action(self, rejoin);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::helpers::TestFrame as _;
    use crate::test_support::{click_at, painted_text, screen_input, test_ctx, themed_ctx};

    /// Where `label` (the whole text) was painted.
    fn text_rect(output: &egui::FullOutput, label: &str) -> Option<egui::Rect> {
        painted_text(output, |text| text == label).map(|(rect, _)| rect)
    }

    /// One frame of the Studio chrome alone, and the rect it leaves for
    /// the conversation below it.
    fn chrome_frame(
        app: &mut IrcApp,
        view: &mut StudioView,
        ctx: &egui::Context,
        input: egui::RawInput,
    ) -> (egui::FullOutput, egui::Rect) {
        let mut below = egui::Rect::NOTHING;
        let output = ctx.test_frame(input, |ui| {
            app.ui_studio_chrome(view, ui);
            below = ui.available_rect_before_wrap();
        });
        (output, below)
    }

    fn divider_y(output: &egui::FullOutput) -> f32 {
        output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::LineSegment { points, .. }
                    if points[0].x > 0.0 && points[0].x < 12.0 && points[1].x > 450.0 =>
                {
                    Some(points[0].y)
                }
                _ => None,
            })
            .expect("divider between the Studio bands")
    }

    fn assert_toolbar_outer_spacing(
        output: &egui::FullOutput,
        first_button: &str,
        last_button: &str,
        button_padding_y: f32,
    ) {
        let text_rect = |label| text_rect(output, label).expect("toolbar button label");
        let top_gap = text_rect(first_button).top() - button_padding_y;
        let bottom_gap = divider_y(output) - text_rect(last_button).bottom() - button_padding_y;
        assert!(
            top_gap >= 4.0,
            "toolbar needs visible top padding: {top_gap}"
        );
        assert!(
            (top_gap - bottom_gap).abs() <= 1.0,
            "toolbar padding differs: top {top_gap}, bottom {bottom_gap}"
        );
    }

    fn assert_divider_centered(output: &egui::FullOutput, upper: &str, lower: &str) {
        let text_center = |needle: &str| {
            painted_text(output, |text| text.contains(needle))
                .expect("both bands should have labels")
                .0
                .center()
                .y
        };
        let divider = divider_y(output);
        let midpoint = (text_center(upper) + text_center(lower)) * 0.5;
        assert!(
            (divider - midpoint).abs() < 0.6,
            "divider at {divider} is not centered between band labels at {midpoint}"
        );
    }

    fn assert_conversation_outer_spacing(
        output: &egui::FullOutput,
        below: egui::Rect,
        tab_label: &str,
    ) {
        let tab_text = text_rect(output, tab_label).expect("conversation tab label");
        let badge = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Rect(rect) if rect.rect.contains_rect(tab_text) => Some(rect.rect),
                _ => None,
            })
            .min_by(|a, b| a.area().total_cmp(&b.area()))
            .expect("selected conversation tab badge");
        let top_gap = badge.top() - divider_y(output);
        // less the 1pt separator line the panel reserves above `below`
        let bottom_gap = below.top() - 1.0 - badge.bottom();
        // slightly more room below than above (see the `add_space` after the
        // lower row), but never a full point more
        let bottom_bias = bottom_gap - top_gap;
        assert!(
            bottom_bias > 0.0 && bottom_bias <= 1.0,
            "conversation bar edge spacing differs: top {top_gap}, bottom {bottom_gap}"
        );
    }

    #[test]
    fn studio_uses_the_active_network_and_renders_a_channel_strip() {
        let mut app = IrcApp::for_test();
        app.ui.nav_style = oxchat_core::config::NavStyle::Studio;
        app.sessions[0].connected = true;
        app.ensure_channel("#studio", "tester");
        let sid = app.sessions[0].id;
        app.activate_tab(Tab::Channel(sid, app.sessions[0].channels[0].id));

        let mut view = StudioView::default();
        assert_eq!(selected_network(&app, &mut view), Some(sid));

        let ctx = themed_ctx(13.0);
        ctx.set_pixels_per_point(2.0);
        let _ = chrome_frame(&mut app, &mut view, &ctx, egui::RawInput::default());
        let (output, below) = chrome_frame(&mut app, &mut view, &ctx, egui::RawInput::default());
        assert_conversation_outer_spacing(&output, below, "#studio");
        assert_eq!(
            app.ui.active,
            Tab::Channel(sid, app.sessions[0].channels[0].id)
        );
    }

    #[test]
    fn studio_keeps_server_and_utilities_visible_at_minimum_width() {
        let mut app = IrcApp::for_test();
        app.sessions[0].name = "Long network".into();
        app.sessions[0].connected = true;
        let mut view = StudioView::default();
        let ctx = themed_ctx(13.0);
        let input = || screen_input(480.0, 360.0);
        let _ = chrome_frame(&mut app, &mut view, &ctx, input());
        let (output, below) = chrome_frame(&mut app, &mut view, &ctx, input());
        // the first text containing `needle`, if its clip rect didn't cut it off
        let text_rect = |needle: &str| {
            painted_text(&output, |text| text.contains(needle))
                .and_then(|(rect, clip)| clip.contains_rect(rect).then_some(rect))
        };
        for control in ["Long network", "Networks", "Transfers", "XDCC", "Menu"] {
            assert!(
                text_rect(control).is_some(),
                "{control} is clipped at 480 px"
            );
        }
        assert!(self::text_rect(&output, "Long network").is_some());
        assert!(text_rect("Long network").unwrap().left() < text_rect("Transfers").unwrap().left());
        assert!(text_rect("Transfers").unwrap().left() < text_rect("XDCC").unwrap().left());
        assert!(text_rect("XDCC").unwrap().left() < text_rect("Menu").unwrap().left());
        let networks_gap =
            text_rect("Transfers").unwrap().left() - text_rect("Networks").unwrap().right();
        let utility_gap =
            text_rect("XDCC").unwrap().left() - text_rect("Transfers").unwrap().right();
        assert!(
            (networks_gap - utility_gap).abs() <= 1.0,
            "Networks gap ({networks_gap}) should match the utility gap ({utility_gap})"
        );
        assert_eq!(
            text_rect("Networks").unwrap().center().y,
            text_rect("Menu").unwrap().center().y,
            "the two buttons should share the same baseline"
        );
        assert_divider_centered(&output, "Long network", "Server");
        assert_conversation_outer_spacing(&output, below, "Server");
        assert_toolbar_outer_spacing(
            &output,
            "Networks",
            "Networks",
            ctx.global_style().spacing.button_padding.y,
        );
        for removed in ["Jump", "More", "+"] {
            assert!(
                painted_text(&output, |text| text.contains(removed)).is_none(),
                "{removed} should no longer be shown"
            );
        }

        let transfers = text_rect("Transfers").unwrap().center();
        let click = egui::RawInput {
            events: click_at(transfers),
            ..input()
        };
        let _ = chrome_frame(&mut app, &mut view, &ctx, click);
        assert_eq!(app.ui.active, Tab::Dcc);

        let networks = text_rect("Networks").unwrap().center();
        let click = egui::RawInput {
            events: click_at(networks),
            ..input()
        };
        let _ = chrome_frame(&mut app, &mut view, &ctx, click);
        assert!(app.ui.networks_open);
    }

    #[test]
    fn studio_keeps_utilities_visible_with_large_ui_text() {
        let mut app = IrcApp::for_test();
        app.sessions[0].name = "Network".into();
        app.sessions[0].connected = true;
        app.dcc.pending_offers.push(oxchat_core::dcc::DccOffer {
            id: oxchat_core::ids::DccOfferId::new(0),
            session: app.sessions[0].id,
            peer: "tester".into(),
            kind: oxchat_core::dcc::DccOfferKind::Chat,
            ip: std::net::Ipv4Addr::LOCALHOST,
            port: 1234,
            token: None,
        });
        let mut view = StudioView::default();
        let ctx = themed_ctx(24.0);
        let input = || screen_input(480.0, 360.0);
        let _ = chrome_frame(&mut app, &mut view, &ctx, input());
        let (output, below) = chrome_frame(&mut app, &mut view, &ctx, input());
        assert_divider_centered(&output, "Transfers", "Server");
        assert_conversation_outer_spacing(&output, below, "Server");
        assert_toolbar_outer_spacing(
            &output,
            "Networks",
            "Menu",
            ctx.global_style().spacing.button_padding.y,
        );
        let label_y = |needle: &str| {
            painted_text(&output, |text| text.contains(needle))
                .expect("Studio label")
                .0
                .center()
                .y
        };
        assert!(label_y("Network") < label_y("Transfers"));
        for needle in ["Network", "Networks", "Transfers · 1", "XDCC", "Menu"] {
            let visible = painted_text(&output, |text| text == needle)
                .is_some_and(|(rect, clip)| clip.contains_rect(rect));
            assert!(visible, "{needle} is clipped with large UI text");
        }
        let click_label = |output: &egui::FullOutput, label: &str| egui::RawInput {
            events: click_at(
                text_rect(output, label)
                    .unwrap_or_else(|| panic!("{label} not shown"))
                    .center(),
            ),
            ..input()
        };
        // Settings lives in the hamburger menu, opened from the stacked
        // utility row.
        let _ = chrome_frame(&mut app, &mut view, &ctx, click_label(&output, "Menu"));
        let (output, _) = chrome_frame(&mut app, &mut view, &ctx, input());
        let _ = chrome_frame(&mut app, &mut view, &ctx, click_label(&output, "Settings"));
        assert!(app.ui.prefs_open);
    }

    #[test]
    fn studio_utility_buttons_show_icons_when_there_is_room() {
        let mut app = IrcApp::for_test();
        app.sessions[0].name = "Long network".into();
        app.sessions[0].connected = true;
        let mut view = StudioView::default();
        let ctx = themed_ctx(13.0);
        let mut label_indents = |width: f32| {
            let input = || screen_input(width, 360.0);
            let _ = chrome_frame(&mut app, &mut view, &ctx, input());
            let (output, _) = chrome_frame(&mut app, &mut view, &ctx, input());
            ["Networks", "Transfers", "XDCC", "Menu"].map(|label| {
                output
                    .shapes
                    .iter()
                    .find_map(|shape| match &shape.shape {
                        egui::Shape::Text(text) if text.galley.text() == label => {
                            Some(text.galley.rows[0].glyphs[0].pos.x)
                        }
                        _ => None,
                    })
                    .expect("toolbar button label")
            })
        };
        // Each label is indented past the glyph painted ahead of it...
        assert!(label_indents(800.0).iter().all(|&x| x >= icon_lead(13.0)));
        // ...until the words need that room. Around the 480pt minimum window
        // width it depends on the platform's spacing and the font's metrics
        // (Linux keeps its icons there), so check comfortably below it.
        // Menu is the exception: it keeps its hamburger at every width.
        let narrow = label_indents(450.0);
        assert!(narrow[..3].iter().all(|&x| x == 0.0));
        assert!(narrow[3] >= icon_lead(13.0));
    }

    #[test]
    fn choosing_a_server_tab_switches_networks() {
        let mut app = IrcApp::for_test();
        app.sessions[0].name = "First".into();
        app.sessions[0].connected = true;
        let second = app.alloc_session_id();
        let mut session = oxchat_core::session::ServerSession::new(
            second,
            "Second".into(),
            "irc.second.test".into(),
            "6667".into(),
            false,
            oxchat_core::conn::Identity {
                nick: "tester".into(),
                username: "tester".into(),
                realname: "Tester".into(),
                password: String::new(),
                account: String::new(),
            },
            false,
        );
        session.connected = true;
        app.sessions.push(session);
        app.activate_tab(Tab::Server(app.sessions[0].id));
        let mut view = StudioView::default();
        let ctx = test_ctx();
        let input = || screen_input(800.0, 600.0);
        let _ = chrome_frame(&mut app, &mut view, &ctx, input());
        let (output, _) = chrome_frame(&mut app, &mut view, &ctx, input());
        let (server, _) = painted_text(&output, |text| text.contains("Second"))
            .expect("the top bar should show every server");
        let click = egui::RawInput {
            events: click_at(server.left_center() + egui::vec2(8.0, 0.0)),
            ..input()
        };
        let _ = chrome_frame(&mut app, &mut view, &ctx, click);
        assert_eq!(app.ui.active, Tab::Server(second));
        assert_eq!(view.selected_network, Some(second));
    }

    #[test]
    fn app_level_views_do_not_highlight_the_server_tab() {
        let mut app = IrcApp::for_test();
        app.sessions[0].name = "Network".into();
        app.sessions[0].connected = true;
        let sid = app.sessions[0].id;
        let mut view = StudioView::default();
        let ctx = test_ctx();
        let selection = ctx.global_style().visuals.selection.bg_fill;
        let mut server_selected = |app: &mut IrcApp| {
            let _ = chrome_frame(app, &mut view, &ctx, egui::RawInput::default());
            let (output, _) = chrome_frame(app, &mut view, &ctx, egui::RawInput::default());
            let label = text_rect(&output, "Network").expect("server tab label");
            output.shapes.iter().any(|shape| {
                matches!(&shape.shape, egui::Shape::Rect(rect)
                    if rect.fill == selection && rect.rect.contains_rect(label))
            })
        };

        app.activate_tab(Tab::Server(sid));
        assert!(server_selected(&mut app));
        for view_tab in [Tab::XdccBrowser, Tab::Dcc] {
            app.activate_tab(view_tab);
            assert!(
                !server_selected(&mut app),
                "{view_tab:?} left the server selected"
            );
        }
        // The lower strip still belongs to the last network.
        assert_eq!(view.selected_network, Some(sid));
    }
}
