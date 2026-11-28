//! Modal dialog bodies (Identity, Networks/Servers, Settings) and the
//! open/close triggers for them.

use eframe::egui;
use oxchat_core::app::*;
use oxchat_core::config::*;

use crate::theme::{self};

/// The Settings modal's active category. This belongs to the egui frontend:
/// it controls temporary dialog navigation, not an IRC or persisted setting.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SettingsTab {
    #[default]
    Appearance,
    Chat,
    Files,
}

impl SettingsTab {
    const ALL: [Self; 3] = [Self::Appearance, Self::Chat, Self::Files];

    const fn label(self) -> &'static str {
        match self {
            Self::Appearance => "Appearance",
            Self::Chat => "Chat",
            Self::Files => "Files",
        }
    }
}

/// A dialog body's top-level scroll area: the usual width-filling vertical
/// `ScrollArea`, plus the report that lets the window grow to its content
/// instead of silently clipping it — see [`crate::windows::report_unfit`].
///
/// Every dialog body in this file is wrapped in one of these, so a window
/// stays usable when dragged short *and* sizes itself to the text when the
/// UI font changes.
fn fitting_scroll<R>(ui: &mut egui::Ui, id_salt: &str, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let out = egui::ScrollArea::vertical()
        .id_salt(id_salt)
        .auto_shrink([false, true])
        .show(ui, add);
    // Height only: horizontal scrolling is off, so the content is already
    // wrapped to the width it was given and `content_size.x` says nothing
    // about how much wider it would rather be. Width growth comes from
    // `ui.min_rect()` instead, which unwrappable rows (the Settings tab
    // strip, a long form label) do push past the window edge.
    let unfit = (out.content_size.y - out.inner_rect.height()).max(0.0);
    crate::windows::report_unfit(ui.ctx(), egui::vec2(0.0, unfit));
    out.inner
}

/// A two-column key/value form grid — every dialog form in this file (the
/// global identity, the per-server edit form, and all three Settings tabs)
/// uses this exact shape.
fn form_grid(ui: &mut egui::Ui, id_salt: &str, content: impl FnOnce(&mut egui::Ui)) {
    egui::Grid::new(id_salt)
        .num_columns(2)
        .spacing([12.0, 8.0])
        .show(ui, content);
}

/// Which button of a [`save_cancel_row`] was clicked, if either was.
#[derive(Clone, Copy, PartialEq, Eq)]
enum SaveOrCancel {
    Save,
    Cancel,
}

/// The Save/Cancel button row every dialog body ends with: an accent-filled
/// primary "Save" and a plain "Cancel", side by side. Returns which one was
/// clicked (`None` on every other frame) rather than taking an on-click
/// closure per button: each call site's own side effects (persisting,
/// closing the dialog, resetting a picker) need `&mut self`, and two
/// closures each independently capturing it can't coexist as live
/// arguments to one call.
fn save_cancel_row(ui: &mut egui::Ui) -> Option<SaveOrCancel> {
    let mut clicked = None;
    ui.horizontal(|ui| {
        let pal = theme::pal(ui);
        if ui.add(theme::primary_button(pal, "Save")).clicked() {
            clicked = Some(SaveOrCancel::Save);
        }
        if ui.button("Cancel").clicked() {
            clicked = Some(SaveOrCancel::Cancel);
        }
    });
    clicked
}

pub trait Dialogs {
    fn ui_identity_modal(&mut self, ui: &mut egui::Ui);
    fn ui_networks_modal(&mut self, ui: &mut egui::Ui);
    fn ui_networks_modal_inner(&mut self, ui: &mut egui::Ui);
    fn ui_server_list(&mut self, ui: &mut egui::Ui);
    fn ui_server_form(&mut self, ui: &mut egui::Ui);
    fn ui_prefs_modal(&mut self, ui: &mut egui::Ui, tab: &mut SettingsTab);
    fn ui_prefs_modal_inner(&mut self, ui: &mut egui::Ui, tab: SettingsTab) -> bool;
}

impl Dialogs for IrcApp {
    // open_identity_modal, open_networks_modal, close_modals and
    // resolve_dialog_open are pure flag transitions with no rendering —
    // they now live in `oxchat_core::app::modals`. mark_identity_configured
    // is likewise pure state and lives in `oxchat_core::app::servers`
    // next to `save_settings`.

    /// The Identity dialog body: the global nick/username/realname/password
    /// used by every server that doesn't override it. Shown inside the
    /// modal window opened by [`IrcApp::open_identity_modal`]. Fields save
    /// as you type (like the Settings dialog); Save/Cancel just give a
    /// visible confirmation and a way to leave, matching the Server
    /// form's button row.
    fn ui_identity_modal(&mut self, ui: &mut egui::Ui) {
        let ident_changed = fitting_scroll(ui, "identity_modal_scroll", |ui| {
            theme::card_filling_width(ui, |ui| {
                ui.weak("Used by every server, unless a server's \"override\" is checked.");
                ui.add_space(6.0);
                let mut ident_changed = false;
                let field_w = (ui.available_width() - 90.0).max(160.0);
                form_grid(ui, "global_identity_grid", |ui| {
                    ui.label("nick");
                    ident_changed |= ui
                        .add(
                            egui::TextEdit::singleline(&mut self.nick)
                                .desired_width(field_w)
                                .hint_text("e.g. kestrel"),
                        )
                        .changed();
                    ui.end_row();

                    ui.label("username");
                    ident_changed |= ui
                        .add(
                            egui::TextEdit::singleline(&mut self.username)
                                .desired_width(field_w)
                                .hint_text("e.g. guest"),
                        )
                        .changed();
                    ui.end_row();

                    ui.label("realname");
                    ident_changed |= ui
                        .add(
                            egui::TextEdit::singleline(&mut self.realname)
                                .desired_width(field_w)
                                .hint_text("e.g. Jane Doe"),
                        )
                        .changed();
                    ui.end_row();

                    ui.label("password");
                    ident_changed |= ui
                        .add(
                            egui::TextEdit::singleline(&mut self.password)
                                .desired_width(field_w)
                                .password(true)
                                .hint_text("server password (PASS, §3.1.1)"),
                        )
                        .changed();
                    ui.end_row();

                    ui.label("account");
                    ident_changed |= ui
                        .add(
                            egui::TextEdit::singleline(&mut self.account)
                                .desired_width(field_w)
                                .hint_text("SASL login, if not your nick"),
                        )
                        .changed();
                    ui.end_row();
                });
                ident_changed
            })
        });
        if ident_changed {
            // Debounced, not written per keystroke: each write clones the
            // server list and the remembered-channel map, re-serialises the
            // whole file and fsyncs it.
            self.settings_dirty = true;
        }
        ui.add_space(8.0);
        match save_cancel_row(ui) {
            Some(SaveOrCancel::Save) => {
                self.mark_identity_configured();
                self.save_settings();
                self.ui.identity_open = false;
            }
            Some(SaveOrCancel::Cancel) => {
                self.ui.identity_open = false;
            }
            None => {}
        }
    }

    /// The Networks dialog body: the Servers picker view (a saved-server
    /// dropdown plus Connect/Add/Edit/Remove) when no edit is in progress,
    /// or the Add/Edit Server form when one is. Shown inside the modal
    /// window opened by [`IrcApp::open_networks_modal`], wrapped in a
    /// scroll area so everything stays reachable if the window is resized
    /// short.
    fn ui_networks_modal(&mut self, ui: &mut egui::Ui) {
        fitting_scroll(ui, "networks_modal_scroll", |ui| {
            self.ui_networks_modal_inner(ui);
        });
    }

    fn ui_networks_modal_inner(&mut self, ui: &mut egui::Ui) {
        if self.server_edit.is_some() {
            self.ui_server_form(ui);
        } else {
            self.ui_server_list(ui);
        }
    }

    /// The Servers picker view: a status-chip strip over every saved
    /// server, a dropdown (with the Quick Connect toggle beside it) over
    /// the same list, a status line for the selected one, and
    /// Connect/Add/Edit/Remove underneath.
    fn ui_server_list(&mut self, ui: &mut egui::Ui) {
        let pal = crate::theme::pal(ui);
        let selected = self.active_server_index();

        // One pill per saved server, wrapping to further rows rather than
        // overflowing (`horizontal_wrapped`). Clicking one connects to it
        // straight away — the same effect as selecting it and pressing
        // Connect — except when it's already connected, where there's
        // nothing to connect and the click just selects it instead (a
        // second connect would spawn a duplicate session: `do_connect`
        // only reuses a *disconnected* session for the same address).
        if !self.servers.is_empty() {
            theme::card_filling_width(ui, |ui| {
                ui.strong("Quick Access");
                ui.add_space(8.0);
                let mut clicked_chip: Option<usize> = None;
                ui.horizontal_wrapped(|ui| {
                    for (i, srv) in self.servers.iter().enumerate() {
                        let connected = self.saved_server_connected(i);
                        let dot_color = theme::connection_dot_color(pal, connected);
                        let resp =
                            theme::server_chip(ui, pal, &srv.name, dot_color, selected == Some(i))
                                .on_hover_text(format!(
                                    "{}:{}  ·  {}  ·  {}",
                                    srv.host,
                                    srv.port,
                                    if srv.tls { "TLS" } else { "plain" },
                                    if connected {
                                        "connected"
                                    } else {
                                        "not connected — click to connect"
                                    },
                                ));
                        if resp.clicked() {
                            clicked_chip = Some(i);
                        }
                    }
                });
                if let Some(i) = clicked_chip {
                    self.ui.confirm_remove_server = false;
                    if self.saved_server_connected(i) {
                        self.active_server = Some(i);
                    } else {
                        self.connect_to_server(i);
                        self.ui.networks_open = false;
                    }
                }
            });
            ui.add_space(8.0);
        }
        // Re-read after the chip strip: a click just above may have changed
        // `self.active_server`, and the dropdown below must start from that
        // — using the stale `selected` from the top of this function would
        // make its own "did the selection change" check below see the
        // click as a stale-vs-current mismatch and immediately revert it.
        let selected = self.active_server_index();

        theme::card_filling_width(ui, |ui| {
            ui.strong("Servers");
            ui.add_space(8.0);
            if self.servers.is_empty() {
                ui.horizontal(|ui| {
                    ui.weak("No servers saved yet — press Add.");
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if theme::icon_toggle_button(
                            ui,
                            22.0,
                            theme::paint_signal_glyph,
                            "Quick Connect",
                            self.ui.quick_connect_open,
                        )
                        .clicked()
                        {
                            self.ui.quick_connect_open = !self.ui.quick_connect_open;
                        }
                    });
                });
            } else {
                let mut sel = selected.unwrap_or(0);
                let selected_label = self
                    .servers
                    .get(sel)
                    .map(|s| s.name.clone())
                    .unwrap_or_default();
                ui.horizontal(|ui| {
                    // The toggle sits directly right of the dropdown, same
                    // height, ~8px gap — its own width plus the gap comes
                    // out of the dropdown's before either is laid out, so
                    // the row never overflows the card.
                    const TOGGLE: f32 = 22.0;
                    let width = (ui.available_width() - TOGGLE - 8.0).max(80.0);
                    egui::ComboBox::from_id_salt("server_picker")
                        .selected_text(selected_label)
                        .width(width)
                        .show_ui(ui, |ui| {
                            for (i, srv) in self.servers.iter().enumerate() {
                                ui.selectable_value(&mut sel, i, &srv.name);
                            }
                        });
                    if theme::icon_toggle_button(
                        ui,
                        TOGGLE,
                        theme::paint_signal_glyph,
                        "Quick Connect",
                        self.ui.quick_connect_open,
                    )
                    .clicked()
                    {
                        self.ui.quick_connect_open = !self.ui.quick_connect_open;
                    }
                });
                if Some(sel) != self.active_server {
                    self.active_server = Some(sel);
                    self.ui.confirm_remove_server = false;
                }
                if let Some(srv) = self.servers.get(sel) {
                    let connected_now = self.saved_server_connected(sel);
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        let dot_color = theme::connection_dot_color(pal, connected_now);
                        theme::dot(ui, dot_color);
                        let mut summary = format!(
                            "{}:{}  ·  {}  ·  {}",
                            srv.host,
                            srv.port,
                            if srv.tls { "TLS" } else { "plain" },
                            if connected_now {
                                "connected"
                            } else {
                                "not connected"
                            },
                        );
                        if srv.auto_connect {
                            summary.push_str("  ·  auto-connect");
                        }
                        ui.weak(summary);
                    });
                }
            }

            if self.ui.quick_connect_open {
                ui.add_space(10.0);
                theme::hairline(ui, pal);
                ui.add_space(8.0);
                ui_quick_connect_panel(self, ui, pal);
            }
        });
        ui.add_space(8.0);

        let has_selection = !self.servers.is_empty();

        if self.ui.confirm_remove_server {
            // In place of the normal row, not a separate window — a second
            // click-through window here would risk the same "steals focus
            // from the field underneath" class of bug already fixed for the
            // input bar, for no real benefit on a one-line confirmation.
            let name = self
                .active_server_index()
                .and_then(|i| self.servers.get(i))
                .map(|s| s.name.clone())
                .unwrap_or_default();
            ui.label(format!("Remove \"{name}\"? This can't be undone."));
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if ui.add(theme::quiet_danger_button(pal, "Remove")).clicked() {
                    if let Some(i) = self.active_server_index() {
                        self.delete_server(i);
                        self.save_settings();
                    }
                    self.ui.confirm_remove_server = false;
                }
                if ui.button("Cancel").clicked() {
                    self.ui.confirm_remove_server = false;
                }
            });
            return;
        }

        if self.ui.confirm_xdcc_presets {
            // inline, like the Remove confirmation above
            let names: Vec<&str> = oxchat_core::app::XDCC_PRESETS
                .iter()
                .map(|&(name, _, _)| name)
                .collect();
            ui.label(format!(
                "Prepopulate the server list with XDCC servers ({})? \
                 Each joins its XDCC channels on connect; servers you \
                 already saved are left alone.",
                names.join(", ")
            ));
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if ui.add(theme::primary_button(pal, "Add servers")).clicked() {
                    let added = self.add_xdcc_presets();
                    if added > 0 {
                        self.save_settings();
                    }
                    let text = match added {
                        0 => "The XDCC servers are already in the list".to_string(),
                        1 => "Added 1 XDCC server".to_string(),
                        n => format!("Added {n} XDCC servers"),
                    };
                    self.notify(oxchat_core::model::NoticeKind::Info, text);
                    self.ui.confirm_xdcc_presets = false;
                }
                if ui.button("Cancel").clicked() {
                    self.ui.confirm_xdcc_presets = false;
                }
            });
            return;
        }

        let already_connected = self
            .active_server_index()
            .is_some_and(|i| self.saved_server_connected(i));
        let mut action: Option<NetworkListAction> = None;
        ui.horizontal(|ui| {
            if ui
                .add_enabled(
                    has_selection && !already_connected,
                    theme::primary_button(pal, "Connect"),
                )
                .on_hover_text("Connect to the selected server")
                .clicked()
            {
                action = Some(NetworkListAction::Connect);
            }
            if ui.button("Cancel").clicked() {
                action = Some(NetworkListAction::Cancel);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add_enabled(has_selection, theme::quiet_danger_button(pal, "Remove"))
                    .on_hover_text("Remove the selected server")
                    .clicked()
                {
                    action = Some(NetworkListAction::Remove);
                }
                if ui
                    .add_enabled(has_selection, egui::Button::new("Edit"))
                    .clicked()
                {
                    action = Some(NetworkListAction::Edit);
                }
                let add = ui.button("Add");
                if add.clicked() {
                    action = Some(NetworkListAction::Add);
                }
                // right-to-left: added after Add, so it sits left of it,
                // square at Add's height; amber, as it adds a batch at once
                let warning = pal.warning;
                if theme::icon_button(
                    ui,
                    add.rect.height(),
                    |painter, rect, _| theme::paint_list_add_glyph(painter, rect, warning),
                    "Prepopulate with XDCC servers",
                )
                .clicked()
                {
                    action = Some(NetworkListAction::XdccPresets);
                }
            });
        });
        match action {
            Some(NetworkListAction::Connect) => self.connect_selected_server(),
            Some(NetworkListAction::Add) => self.begin_server_edit(None),
            Some(NetworkListAction::Edit) => {
                let idx = self.active_server_index();
                self.begin_server_edit(idx);
            }
            Some(NetworkListAction::Remove) => {
                self.ui.confirm_remove_server = true;
            }
            Some(NetworkListAction::Cancel) => {
                self.ui.networks_open = false;
            }
            Some(NetworkListAction::XdccPresets) => {
                self.ui.confirm_remove_server = false;
                self.ui.confirm_xdcc_presets = true;
            }
            None => {}
        }
    }

    /// The Add/Edit Server view: the Basic info / Identity / Behavior form,
    /// with Save (commit to the list, returning to the picker) and Cancel
    /// (discard, returning to the picker).
    fn ui_server_form(&mut self, ui: &mut egui::Ui) {
        let pal = theme::pal(ui);
        theme::card_filling_width(ui, |ui| {
            let Some(edit) = &mut self.server_edit else {
                return;
            };
            ui.strong(if self.editing_index.is_some() {
                "Edit Server"
            } else {
                "Add Server"
            });
            ui.add_space(6.0);
            form_grid(ui, "server_edit_grid", |ui| {
                theme::caption(ui, pal, "Basic info");
                ui.label("");
                ui.end_row();

                ui.label("name");
                ui.add(
                    egui::TextEdit::singleline(&mut edit.name)
                        .desired_width(240.0)
                        .hint_text("e.g. Libera Chat"),
                );
                ui.end_row();

                ui.label("host:port");
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut edit.host)
                            .desired_width(170.0)
                            .hint_text("irc.libera.chat"),
                    );
                    ui.label(":");
                    ui.add(egui::TextEdit::singleline(&mut edit.port).desired_width(56.0));
                    ui.checkbox(&mut edit.tls, "TLS");
                });
                ui.end_row();

                ui.label("certificate");
                ui.add_enabled(
                    edit.tls,
                    egui::Checkbox::new(&mut edit.require_valid_cert, "must be valid"),
                )
                .on_hover_text(
                    "Refuse to connect when the server's certificate doesn't verify. \
                     Unchecked, 0xchat connects without verification and says so, \
                     but never sends the password or SASL login over that link.",
                );
                ui.end_row();

                ui.label("auto-join");
                ui.add(
                    egui::TextEdit::singleline(&mut edit.auto_join)
                        .desired_width(240.0)
                        .hint_text("#general, #linux"),
                );
                ui.end_row();

                theme::caption(ui, pal, "Identity");
                ui.label("");
                ui.end_row();

                ui.label("identity");
                ui.checkbox(&mut edit.override_identity, "override the global identity").on_hover_text(
                    "When checked, this server uses its own nick, username, realname, password and account below; unchecked uses the global identity.",
                );
                ui.end_row();

                let override_on = edit.override_identity;
                ui.label("nick");
                ui.add_enabled(
                    override_on,
                    egui::TextEdit::singleline(&mut edit.nick)
                        .desired_width(240.0)
                        .hint_text("e.g. kestrel"),
                );
                ui.end_row();

                ui.label("username");
                ui.add_enabled(
                    override_on,
                    egui::TextEdit::singleline(&mut edit.username)
                        .desired_width(240.0)
                        .hint_text("e.g. guest"),
                );
                ui.end_row();

                ui.label("realname");
                ui.add_enabled(
                    override_on,
                    egui::TextEdit::singleline(&mut edit.realname)
                        .desired_width(240.0)
                        .hint_text("e.g. Jane Doe"),
                );
                ui.end_row();

                ui.label("password");
                ui.add_enabled(
                    override_on,
                    egui::TextEdit::singleline(&mut edit.password)
                        .desired_width(240.0)
                        .password(true)
                        .hint_text("server password (PASS, §3.1.1)"),
                );
                ui.end_row();

                ui.label("account");
                ui.add_enabled(
                    override_on,
                    egui::TextEdit::singleline(&mut edit.account)
                        .desired_width(240.0)
                        .hint_text("SASL login, if not your nick"),
                );
                ui.end_row();

                theme::caption(ui, pal, "NickServ");
                ui.label("");
                ui.end_row();

                ui.label("NickServ password");
                ui.add(
                    egui::TextEdit::singleline(&mut edit.nickserv_password)
                        .desired_width(240.0)
                        .password(true)
                        .hint_text("sent as IDENTIFY after connecting"),
                )
                .on_hover_text(
                    "Saved encrypted. Channels to join wait until NickServ confirms, so ones that need a registered nick let you in.",
                );
                ui.end_row();

                ui.label("NickServ account");
                ui.add(
                    egui::TextEdit::singleline(&mut edit.nickserv_account)
                        .desired_width(240.0)
                        .hint_text("if not your nick"),
                );
                ui.end_row();

                theme::caption(ui, pal, "Behavior");
                ui.label("");
                ui.end_row();

                ui.label("auto-reconnect");
                ui.checkbox(&mut edit.auto_reconnect, "").on_hover_text(
                    "Reconnect automatically after a dropped connection and rejoin open channels",
                );
                ui.end_row();

                ui.label("auto-connect");
                ui.checkbox(&mut edit.auto_connect, "")
                    .on_hover_text("Connect to this server automatically when 0xchat starts");
                ui.end_row();
            });
        });
        ui.add_space(8.0);
        let mut save = false;
        let mut cancel = false;
        match save_cancel_row(ui) {
            Some(SaveOrCancel::Save) => save = true,
            Some(SaveOrCancel::Cancel) => cancel = true,
            None => {}
        }
        if save {
            if self.apply_server_edit() {
                self.save_settings();
            } else {
                // Visible feedback: the status bar is where the user is
                // looking while on the Servers tab.
                self.status =
                "A server needs at least a host (plus a nickname when overriding the global identity).".into();
            }
        } else if cancel {
            self.cancel_server_edit();
        }
    }

    /// The Settings dialog body. Its category selection remains temporary
    /// frontend state, while each setting keeps its existing immediate-save
    /// behavior.
    fn ui_prefs_modal(&mut self, ui: &mut egui::Ui, tab: &mut SettingsTab) {
        // polled whichever tab is showing: the picker is its own window
        let picked = folder_pick(ui.ctx())
            .lock()
            .is_ok_and(|mut pick| pick.apply(&mut self.dcc.download_dir));
        if picked {
            self.save_settings();
        }

        ui.horizontal(|ui| {
            for candidate in SettingsTab::ALL {
                if crate::theme::selectable(ui, *tab == candidate, candidate.label()).clicked() {
                    *tab = candidate;
                }
            }
        });
        theme::hairline(ui, theme::pal(ui));

        let changed = fitting_scroll(ui, "prefs_modal_scroll", |ui| {
            self.ui_prefs_modal_inner(ui, *tab)
        });
        if changed {
            self.save_settings();
        }

        ui.add_space(8.0);
        match save_cancel_row(ui) {
            Some(SaveOrCancel::Save) => {
                self.save_settings();
                self.ui.prefs_open = false;
            }
            Some(SaveOrCancel::Cancel) => {
                self.ui.prefs_open = false;
            }
            None => {}
        }
    }

    fn ui_prefs_modal_inner(&mut self, ui: &mut egui::Ui, tab: SettingsTab) -> bool {
        let pal = theme::pal(ui);
        theme::card_filling_width(ui, |ui| {
            match tab {
                SettingsTab::Appearance => {
                    let mut changed = false;
                    form_grid(ui, "prefs_appearance_grid", |ui| {
                        ui.label("Theme");
                        ui.horizontal(|ui| {
                            for mode in ThemeMode::ALL {
                                if crate::theme::selectable(
                                    ui,
                                    self.ui.theme_mode == mode,
                                    mode.label(),
                                )
                                .clicked()
                                {
                                    self.ui.theme_mode = mode;
                                    changed = true;
                                }
                            }
                        });
                        ui.end_row();

                        ui.label("Default Dark Theme");
                        egui::ComboBox::from_id_salt("prefs_dark_theme")
                            .selected_text(self.ui.dark_theme.label())
                            .width(220.0)
                            .show_ui(ui, |ui| {
                                for dark in DarkTheme::ALL {
                                    if crate::theme::selectable(
                                        ui,
                                        self.ui.dark_theme == dark,
                                        dark.label(),
                                    )
                                    .clicked()
                                    {
                                        self.ui.dark_theme = dark;
                                        changed = true;
                                    }
                                }
                            })
                            .response
                            .on_hover_text(
                                "Which dark palette \"Dark\" — and \"System\" on a \
                                         dark OS — uses. Picking \"Darcula\" as the Theme \
                                         above pins Darcula regardless",
                            );
                        ui.end_row();

                        ui.label("Accent");
                        ui.horizontal(|ui| {
                            for mode in AccentMode::ALL {
                                if crate::theme::selectable(
                                    ui,
                                    self.ui.accent_mode == mode,
                                    mode.label(),
                                )
                                .clicked()
                                {
                                    self.ui.accent_mode = mode;
                                    changed = true;
                                }
                            }
                        })
                        .response
                        .on_hover_text(
                            "Darcula keeps its own accent for \"Match system accent\" \
                                     (its blue is imported as-is); \"0xchat copper\" still \
                                     applies, tuned to stay legible on Darcula",
                        );
                        ui.end_row();

                        ui.label("Transcript");
                        ui.horizontal(|ui| {
                            for density in TranscriptDensity::ALL {
                                if crate::theme::selectable(
                                    ui,
                                    self.ui.transcript_density == density,
                                    density.label(),
                                )
                                .clicked()
                                {
                                    self.ui.transcript_density = density;
                                    changed = true;
                                }
                            }
                        })
                        .response
                        .on_hover_text(
                            "Modern groups messages by author with day dividers; \
                                     Classic is one line per message",
                        );
                        ui.end_row();

                        ui.label("Navigation");
                        ui.horizontal(|ui| {
                            for style in NavStyle::ALL {
                                if crate::theme::selectable(
                                    ui,
                                    self.ui.nav_style == style,
                                    style.label(),
                                )
                                .clicked()
                                {
                                    self.ui.nav_style = style;
                                    changed = true;
                                }
                            }
                        })
                        .response
                        .on_hover_text(
                            "Modern is a network rail with a separate channel column; \
                                     Classic is a single sidebar tree; Studio puts server \
                                     and conversation tabs across the top",
                        );
                        ui.end_row();

                        ui.label("App font");
                        changed |= font_picker(
                            ui,
                            "prefs_ui_font",
                            &mut self.ui.ui_font,
                            &mut self.ui.ui_font_size,
                        );
                        ui.end_row();

                        ui.label("Chat font");
                        changed |= font_picker(
                            ui,
                            "prefs_chat_font",
                            &mut self.ui.chat_font,
                            &mut self.ui.chat_font_size,
                        );
                        ui.end_row();

                        ui.label("");
                        // `.font(..)` rather than `.family(..)`: it
                        // goes through `fonts::chat_font`, which
                        // falls back to `TextStyle::Monospace`
                        // instead of requesting the bare `chat`
                        // family directly — safe even on the one
                        // frame between a pick and the next
                        // `fonts::install` re-registering it (see
                        // `fonts::chat_ready`).
                        let chat_font_id = crate::fonts::chat_font(ui.style());
                        ui.label(
                            egui::RichText::new("The quick brown fox jumps over the lazy dog")
                                .font(chat_font_id),
                        );
                        ui.end_row();

                        ui.label("Sidebar");
                        changed |= ui.checkbox(&mut self.ui.sidebar_open, "Shown").changed();
                        ui.end_row();

                        ui.label("Nick list");
                        changed |= ui.checkbox(&mut self.ui.show_users, "Shown").changed();
                        ui.end_row();
                    });
                    changed
                }
                SettingsTab::Chat => {
                    let mut changed = false;
                    form_grid(ui, "prefs_chat_grid", |ui| {
                        ui.label("Server PINGs");
                        changed |= ui
                            .checkbox(&mut self.ui.show_pings, "Show in server view")
                            .changed();
                        ui.end_row();

                        ui.label("MOTD");
                        ui.vertical(|ui| {
                            let prev = self.ui.motd_display;
                            ui.radio_value(
                                &mut self.ui.motd_display,
                                MotdDisplay::Panel,
                                "Block at top of server tab",
                            );
                            ui.radio_value(
                                &mut self.ui.motd_display,
                                MotdDisplay::Tab,
                                "Separate MOTD tab",
                            );
                            ui.radio_value(
                                &mut self.ui.motd_display,
                                MotdDisplay::Inline,
                                "In the server text",
                            );
                            if self.ui.motd_display != prev {
                                for session in &mut self.sessions {
                                    session.motd_open = self.ui.motd_display == MotdDisplay::Tab
                                        && !session.motd.is_empty();
                                }
                                changed = true;
                            }
                        });
                        ui.end_row();

                        ui.label("Timestamps");
                        ui.horizontal(|ui| {
                            changed |= ui
                                .radio_value(&mut self.ui.time_display, TimeDisplay::Off, "Off")
                                .changed();
                            changed |= ui
                                .radio_value(&mut self.ui.time_display, TimeDisplay::Short, "HH:MM")
                                .changed();
                            changed |= ui
                                .radio_value(
                                    &mut self.ui.time_display,
                                    TimeDisplay::Seconds,
                                    "HH:MM:SS",
                                )
                                .changed();
                        });
                        ui.end_row();

                        ui.label("Channels");
                        changed |= ui
                            .checkbox(
                                &mut self.ui.auto_rejoin,
                                "Automatically rejoin previous channels",
                            )
                            .changed();
                        ui.end_row();

                        ui.label("Channel history");
                        ui.vertical(|ui| {
                            changed |= ui
                                .checkbox(
                                    &mut self.ui.save_channel_history,
                                    "Save recent channel messages",
                                )
                                .changed();
                            ui.add_enabled_ui(self.ui.save_channel_history, |ui| {
                                ui.horizontal(|ui| {
                                    ui.label("Keep");
                                    changed |= ui
                                        .add(
                                            egui::DragValue::new(
                                                &mut self.ui.channel_history_lines,
                                            )
                                            .range(
                                                1..=oxchat_core::transcript::MAX_TRANSCRIPT_LINES,
                                            )
                                            .suffix(" lines per channel"),
                                        )
                                        .changed();
                                });
                            });
                        });
                        ui.end_row();
                    });
                    changed
                }
                SettingsTab::Files => {
                    let mut changed = false;
                    form_grid(ui, "prefs_files_grid", |ui| {
                        ui.label("Downloads");
                        ui.horizontal(|ui| {
                            // Right-to-left so the button claims its width
                            // first and stays on screen; the label (added
                            // second, so it lands to the button's left)
                            // truncates into whatever space is left rather
                            // than pushing the button out of view when the
                            // path is long. That leftover space is then
                            // handed to a left-to-right child ui sized to
                            // exactly fill it, so a short path starts at the
                            // left edge (next to "Downloads") instead of
                            // sitting flush against the button.
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    let pick = folder_pick(ui.ctx());
                                    let Ok(mut pick) = pick.lock() else { return };
                                    let choose = ui
                                        .add_enabled(
                                            !pick.is_pending(),
                                            egui::Button::new("Choose…"),
                                        )
                                        .clicked();
                                    if choose {
                                        pick.start(ui.ctx(), &self.dcc.download_dir);
                                    }
                                    let dir = self.dcc.download_dir.display().to_string();
                                    let remaining =
                                        egui::vec2(ui.available_width(), ui.available_height());
                                    ui.allocate_ui_with_layout(
                                        remaining,
                                        egui::Layout::left_to_right(egui::Align::Center),
                                        |ui| {
                                            ui.add(
                                                egui::Label::new(
                                                    egui::RichText::new(&dir)
                                                        .monospace()
                                                        .color(pal.text_muted),
                                                )
                                                .truncate(),
                                            )
                                            .on_hover_text(&dir);
                                        },
                                    );
                                },
                            );
                        });
                        ui.end_row();

                        ui.label("Download history");
                        ui.vertical(|ui| {
                            changed |= ui
                                .checkbox(
                                    &mut self.dcc.track_downloads,
                                    "Keep a record of downloaded files",
                                )
                                .changed();
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(
                                        "Lets 0xchat recognize when an XDCC pack you're \
                                         requesting was already downloaded, and ask before \
                                         getting it again.",
                                    )
                                    .small()
                                    .color(pal.text_muted),
                                )
                                .wrap(),
                            );
                        });
                        ui.end_row();

                        ui.label("XDCC Browser");
                        ui.vertical(|ui| {
                            changed |= ui
                                .checkbox(
                                    &mut self.ui.save_xdcc_packs,
                                    "Save collected packs between sessions",
                                )
                                .changed();
                            ui.horizontal(|ui| {
                                changed |= ui
                                    .checkbox(&mut self.ui.xdcc_cleanup, "Remove packs unseen for")
                                    .on_hover_text(
                                        "Packs a bot hasn't announced again in that time are \
                                         dropped from the browser.",
                                    )
                                    .changed();
                                ui.add_enabled_ui(self.ui.xdcc_cleanup, |ui| {
                                    changed |= ui
                                        .add(
                                            egui::DragValue::new(&mut self.ui.xdcc_cleanup_after)
                                                .range(1..=999),
                                        )
                                        .changed();
                                    use oxchat_core::config::RetentionUnit;
                                    // just wide enough for "hours"
                                    egui::ComboBox::from_id_salt("xdcc_cleanup_unit")
                                        .width(64.0)
                                        .selected_text(self.ui.xdcc_cleanup_unit.label())
                                        .show_ui(ui, |ui| {
                                            for unit in RetentionUnit::ALL {
                                                if crate::theme::selectable(
                                                    ui,
                                                    self.ui.xdcc_cleanup_unit == unit,
                                                    unit.label(),
                                                )
                                                .clicked()
                                                {
                                                    self.ui.xdcc_cleanup_unit = unit;
                                                    changed = true;
                                                }
                                            }
                                        });
                                });
                            });
                        });
                        ui.end_row();

                        ui.label("Incoming transfers");
                        ui.vertical(|ui| {
                                    changed |= ui
                                        .checkbox(&mut self.dcc.auto_accept, "Automatically accept")
                                        .changed();
                                    if self.dcc.auto_accept {
                                        ui.add(
                                            egui::Label::new(
                                                egui::RichText::new(
                                                    "⚠ Caution: incoming file offers — from anyone, \
                                                     including strangers or unsolicited requests — are \
                                                     accepted and saved to your downloads folder without \
                                                     asking. Chat offers, files over 64 GB and offers that \
                                                     would connect to a local-network address still wait \
                                                     for you. Only enable \
                                                     this if you trust the peers and bots you exchange files with.",
                                                )
                                                .small()
                                                .color(pal.warning),
                                            )
                                            .wrap(),
                                        );
                                    }
                                });
                        ui.end_row();

                        use oxchat_core::dcc::{
                            parse_dcc_address, parse_port_range, AdvertisedFrom,
                        };
                        let note = |ui: &mut egui::Ui, text: String, color| {
                            ui.add(
                                egui::Label::new(egui::RichText::new(text).small().color(color))
                                    .wrap(),
                            );
                        };

                        ui.label("DCC address");
                        ui.vertical(|ui| {
                            // debounced like the Identity fields, not a
                            // save (and "settings saved" line) per keystroke
                            if ui
                                .add(
                                    egui::TextEdit::singleline(&mut self.dcc.address_setting)
                                        .desired_width(160.0)
                                        .hint_text("automatic"),
                                )
                                .changed()
                            {
                                self.settings_dirty = true;
                            }
                            if parse_dcc_address(&self.dcc.address_setting).is_err() {
                                note(ui, "Not an IPv4 address; ignored.".into(), pal.warning);
                            }
                            let (ip, from) = self.dcc.advertised_ip();
                            let from = match from {
                                AdvertisedFrom::Setting => "as set above",
                                AdvertisedFrom::Server => "as the IRC server sees you",
                                AdvertisedFrom::Local => "this computer's own address",
                            };
                            note(
                                ui,
                                format!("Chat and file offers advertise {ip} ({from})."),
                                pal.text_muted,
                            );
                        });
                        ui.end_row();

                        ui.label("DCC ports");
                        ui.vertical(|ui| {
                            // debounced like the Identity fields, not a
                            // save (and "settings saved" line) per keystroke
                            if ui
                                .add(
                                    egui::TextEdit::singleline(&mut self.dcc.port_setting)
                                        .desired_width(160.0)
                                        .hint_text("any, e.g. 5000-5010"),
                                )
                                .changed()
                            {
                                self.settings_dirty = true;
                            }
                            if parse_port_range(&self.dcc.port_setting).is_err() {
                                note(
                                    ui,
                                    "Not a port or range; any free port is used.".into(),
                                    pal.warning,
                                );
                            }
                            note(
                                ui,
                                "Behind a router, forward these ports to this computer so \
                                 peers can connect to your offers."
                                    .into(),
                                pal.text_muted,
                            );
                        });
                        ui.end_row();
                    });
                    changed
                }
            }
        })
    }
}

/// The Quick Connect inline panel: the address input and its Connect
/// button, the live TLS/port badge, the helper text, and the known-network
/// suggestion list — shown below the server dropdown, inside the same
/// Servers card, while `app.ui.quick_connect_open` is set.
///
/// A free function taking `&mut IrcApp` rather than a `Dialogs` trait method
/// or an inherent method on `IrcApp` (which the orphan rule blocks from this
/// crate): it's a sub-part of [`Dialogs::ui_server_list`]'s body, not a
/// dialog of its own, the same relationship [`font_picker`] has to the
/// Settings dialog it's a row of.
fn ui_quick_connect_panel(app: &mut IrcApp, ui: &mut egui::Ui, pal: theme::Palette) {
    use oxchat_core::quick_connect;

    let label_resp = ui.label(
        egui::RichText::new("Quick connect address")
            .small()
            .color(pal.text_muted),
    );
    ui.add_space(4.0);
    // The Connect button's enabled state is derived from
    // `app.ui.quick_connect_input` *after* the `TextEdit` below has had a
    // chance to mutate it this frame — reading it beforehand would show the
    // button one frame stale, off by exactly the keystroke that just landed.
    let (parsed, connect_clicked) = ui
        .horizontal(|ui| {
            const CONNECT_W: f32 = 92.0;
            let input_w = (ui.available_width() - CONNECT_W - 8.0).max(120.0);
            ui.add(
                egui::TextEdit::singleline(&mut app.ui.quick_connect_input)
                    .desired_width(input_w)
                    .hint_text("ircs://host:port or host:port"),
            )
            .labelled_by(label_resp.id);
            let parsed = quick_connect::parse_address(&app.ui.quick_connect_input);
            let clicked = ui
                .add_enabled(parsed.is_some(), theme::primary_button(pal, "Connect"))
                .on_hover_text("Connect to this address")
                .clicked();
            (parsed, clicked)
        })
        .inner;
    ui.add_space(4.0);
    ui.label(
        egui::RichText::new("Paste a full address — a plain host defaults to TLS on 6697.")
            .small()
            .color(pal.text_faint),
    );
    ui.add_space(8.0);

    match &parsed {
        Some(addr) => {
            let (color, word) = if addr.tls {
                (pal.success, "TLS")
            } else {
                (pal.warning, "Plaintext")
            };
            theme::status_badge(ui, pal, color, &format!("{word} · {}", addr.port));
        }
        None => theme::status_badge(ui, pal, pal.text_faint, "Awaiting address"),
    }

    if connect_clicked {
        if let Some(addr) = parsed {
            app.quick_connect(&addr);
        }
    }
}

/// One "family + size" Settings row: a filterable font-family combo box
/// (backed by [`crate::fonts::with_catalog`], which loads the system font
/// list lazily in the background) plus a size `DragValue`. Returns whether
/// `choice`/`size` changed. Shared between the "App font" and "Chat font"
/// rows — `id_salt` keeps their otherwise-identical widget ids apart.
///
/// The combo box's options are read from the shared catalog while `self` is
/// mutably borrowed by the Settings dialog's closures; following the
/// established pattern (the server picker in `ui_networks_modal_inner`, the
/// XDCC network filter in `tabs/xdcc.rs`), a pick is written into a local
/// and applied only after the combo box's closure returns.
fn font_picker(
    ui: &mut egui::Ui,
    id_salt: &str,
    choice: &mut Option<FontChoice>,
    size: &mut f32,
) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        let combo_id = ui.scope_id().with(id_salt);
        let filter_id = combo_id.with("filter");
        let selected_label = choice
            .as_ref()
            .map_or_else(|| "System default".to_string(), |c| c.family.clone());

        // `Some(None)` clears the choice back to "System default";
        // `Some(Some(fc))` sets it to a newly resolved `FontChoice`.
        let mut picked: Option<Option<FontChoice>> = None;
        // Typing is how you find a family in a list of several hundred, so
        // the filter field takes the keyboard the moment the popup opens —
        // on that frame only, or it would steal focus back from whatever
        // the user clicked next inside the popup.
        let mut latch = crate::helpers::OpenLatch::begin(ui, combo_id.with("was_open"));
        let loaded = crate::fonts::with_catalog(|entries, db| {
            let mut filter = ui.data_mut(|d| d.get_temp::<String>(filter_id).unwrap_or_default());
            egui::ComboBox::from_id_salt(combo_id)
                .selected_text(selected_label.clone())
                .width(220.0)
                .show_ui(ui, |ui| {
                    let just_opened = latch.entered();
                    if just_opened {
                        // The popup opens with the list unfiltered: a stale
                        // needle from the last time it was open would hide
                        // the very family the user is looking at. Cleared
                        // before the field is built, so the old text never
                        // shows for a frame.
                        filter.clear();
                    }
                    let filter_resp = ui.add(
                        egui::TextEdit::singleline(&mut filter)
                            .hint_text("Filter…")
                            .desired_width(f32::INFINITY),
                    );
                    if just_opened {
                        filter_resp.request_focus();
                    }
                    if crate::theme::selectable(ui, choice.is_none(), "System default").clicked() {
                        picked = Some(None);
                    }
                    let needle = filter.to_lowercase();
                    egui::ScrollArea::vertical()
                        .max_height(220.0)
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            for entry in entries {
                                if !needle.is_empty()
                                    && !oxchat_core::format::contains_fold(&entry.family, &needle)
                                {
                                    continue;
                                }
                                let label = if entry.monospaced {
                                    format!("{} (mono)", entry.family)
                                } else {
                                    entry.family.clone()
                                };
                                let is_selected =
                                    choice.as_ref().is_some_and(|c| c.family == entry.family);
                                if crate::theme::selectable(ui, is_selected, label).clicked() {
                                    picked =
                                        Some(Some(crate::fonts::choice_for(db, &entry.family)));
                                }
                            }
                        });
                });
            ui.data_mut(|d| d.insert_temp(filter_id, filter));
        });
        // Outside `with_catalog`: the latch must also be updated on frames
        // where the catalog is still scanning and no combo box was drawn at
        // all, or the popup would look permanently open to the next frame.
        latch.end(ui);
        if loaded.is_none() {
            if crate::fonts::catalog_failed() {
                ui.weak("Installed fonts could not be listed.");
            } else {
                ui.weak("Scanning fonts…");
                ui.ctx().request_repaint();
            }
        }

        if let Some(pick) = picked {
            *choice = pick;
            changed = true;
        }

        changed |= ui
            .add(egui::DragValue::new(size).range(9.0..=24.0).suffix(" px"))
            .changed();

        // Bold/italic have nowhere to resolve against for "System default"
        // (`add_os_ui_font` just reads a fixed OS path, no family to query a
        // weight/style variant of), so the toggles only appear once a
        // specific font is chosen.
        if let Some(fc) = choice.as_mut() {
            changed |= ui.checkbox(&mut fc.bold, "Bold").changed();
            changed |= ui.checkbox(&mut fc.italic, "Italic").changed();
        }
    });
    changed
}

/// A download-folder pick in progress. The OS dialog is asynchronous, so
/// the event loop keeps running while it's open. The old blocking picker
/// stopped every connection's event queue from draining, and a busy
/// channel could fill one in that time and drop the connection.
#[derive(Default)]
struct FolderPick {
    /// Delivers the folder picked, or `None` for a cancelled dialog.
    pending: Option<std::sync::mpsc::Receiver<Option<std::path::PathBuf>>>,
}

type SharedFolderPick = std::sync::Arc<std::sync::Mutex<FolderPick>>;

crate::helpers::cached_id! {
    fn folder_pick_id() => "0xchat_download_folder_pick";
}

/// The Settings dialog's folder pick, kept in `ctx` alongside the
/// frontend's other per-dialog state.
fn folder_pick(ctx: &egui::Context) -> SharedFolderPick {
    ctx.data_mut(|d| {
        d.get_temp_mut_or_default::<SharedFolderPick>(folder_pick_id())
            .clone()
    })
}

impl FolderPick {
    fn is_pending(&self) -> bool {
        self.pending.is_some()
    }

    /// Open the picker at `from`. The dialog is created here, on the UI
    /// thread, which macOS requires (there it's a sheet on the key
    /// window); a helper thread waits for it and wakes the UI once it
    /// closes. Windows and the Linux desktop portal run the dialog on a
    /// thread of rfd's own.
    fn start(&mut self, ctx: &egui::Context, from: &std::path::Path) {
        let dialog = rfd::AsyncFileDialog::new()
            .set_directory(from)
            .pick_folder();
        let (tx, rx) = std::sync::mpsc::channel();
        let ctx = ctx.clone();
        let waiter = std::thread::Builder::new()
            .name("folder-pick".into())
            .spawn(move || {
                let picked = pollster::block_on(dialog).map(|folder| folder.path().to_path_buf());
                let _ = tx.send(picked);
                // the Settings window is drawn inside the root's frame
                ctx.request_repaint_of(egui::ViewportId::ROOT);
            });
        if waiter.is_ok() {
            self.pending = Some(rx);
        }
    }

    /// Once the dialog has closed on a folder, make it `dir`. Returns
    /// whether `dir` changed.
    fn apply(&mut self, dir: &mut std::path::PathBuf) -> bool {
        use std::sync::mpsc::TryRecvError;
        let Some(pending) = &self.pending else {
            return false;
        };
        let picked = match pending.try_recv() {
            Err(TryRecvError::Empty) => return false,
            // the waiting thread is gone without an answer
            Err(TryRecvError::Disconnected) => None,
            Ok(picked) => picked,
        };
        self.pending = None;
        match picked {
            Some(folder) if folder != *dir => {
                *dir = folder;
                true
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod folder_pick_tests {
    use super::FolderPick;
    use std::path::PathBuf;
    use std::sync::mpsc;

    fn waiting() -> (FolderPick, mpsc::Sender<Option<PathBuf>>) {
        let (tx, rx) = mpsc::channel();
        (FolderPick { pending: Some(rx) }, tx)
    }

    #[test]
    fn a_picked_folder_becomes_the_download_dir_once_the_dialog_closes() {
        let mut dir = PathBuf::from("/old");
        let (mut pick, tx) = waiting();
        assert!(!pick.apply(&mut dir), "nothing picked yet");
        assert!(pick.is_pending(), "still waiting: Choose… stays disabled");

        tx.send(Some(PathBuf::from("/new"))).unwrap();
        assert!(pick.apply(&mut dir));
        assert_eq!(dir, PathBuf::from("/new"));
        assert!(!pick.is_pending());
        assert!(!pick.apply(&mut dir), "applied once");
    }

    #[test]
    fn a_cancelled_or_abandoned_pick_leaves_the_download_dir_alone() {
        let mut dir = PathBuf::from("/old");
        let (mut pick, tx) = waiting();
        tx.send(None).unwrap();
        assert!(!pick.apply(&mut dir));
        assert!(!pick.is_pending());

        let (mut pick, tx) = waiting();
        drop(tx);
        assert!(!pick.apply(&mut dir));
        assert!(
            !pick.is_pending(),
            "a vanished waiter must not disable Choose… for good"
        );

        let (mut pick, tx) = waiting();
        tx.send(Some(dir.clone())).unwrap();
        assert!(
            !pick.apply(&mut dir),
            "the same folder again changes nothing"
        );
        assert_eq!(dir, PathBuf::from("/old"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::*;

    fn sample_server(name: &str, host: &str, nick: &str) -> ServerEntry {
        ServerEntry {
            name: name.into(),
            nick: nick.into(),
            username: "u".into(),
            realname: "R".into(),
            password: String::new(),
            account: String::new(),
            host: host.into(),
            port: "6667".into(),
            tls: false,
            require_valid_cert: false,
            auto_reconnect: false,
            auto_join: String::new(),
            override_identity: true,
            auto_connect: false,
            nickserv_password: String::new(),
            nickserv_account: String::new(),
        }
    }

    /// egui 0.29 regression guard: the Add/Edit Server form's card must not grow
    /// past the visible Ui.
    #[test]
    fn networks_form_view_fits_the_visible_area() {
        use std::cell::Cell;
        let min_bottom = Cell::new(f32::NAN);
        let clip_bottom = Cell::new(f32::NAN);
        eframe::egui::__run_test_ui(|ui| {
            let mut app = IrcApp::for_test();
            app.servers = vec![sample_server("Lib", "irc.libera.chat", "miky")];
            app.active_server = Some(0);
            app.server_edit = Some(ServerEntry::default());
            app.ui_networks_modal(ui);
            min_bottom.set(ui.min_rect().bottom());
            clip_bottom.set(ui.clip_rect().bottom());
        });
        let min = min_bottom.get();
        let clip = clip_bottom.get();
        assert!(
            min.is_finite() && min <= clip,
            "content ends at y={min} but the visible area ends at y={clip} — \
         the form grew past the visible area"
        );
    }

    /// The Servers picker view (dropdown + status line + button row) lays
    /// out headlessly without panicking.
    #[test]
    fn networks_modal_list_view_renders_without_panic() {
        eframe::egui::__run_test_ui(|ui| {
            let mut app = IrcApp::for_test();
            app.servers = vec![sample_server("Lib", "irc.libera.chat", "miky")];
            app.active_server = Some(0);
            app.server_edit = None;
            app.ui_networks_modal(ui);
        });
    }

    /// The XDCC preset confirmation replaces the button row and lays out
    /// headlessly without panicking.
    #[test]
    fn networks_modal_xdcc_confirmation_renders_without_panic() {
        eframe::egui::__run_test_ui(|ui| {
            let mut app = IrcApp::for_test();
            app.ui.confirm_xdcc_presets = true;
            app.ui_networks_modal(ui);
        });
    }

    /// The Servers picker view with no saved servers (empty-state label,
    /// Connect/Edit/Remove disabled) lays out headlessly without panicking.
    #[test]
    fn networks_modal_empty_list_renders_without_panic() {
        eframe::egui::__run_test_ui(|ui| {
            let mut app = IrcApp::for_test();
            app.servers = vec![];
            app.server_edit = None;
            app.ui_networks_modal(ui);
        });
    }

    /// The Identity dialog (global nick/username/realname/password) lays
    /// out headlessly without panicking.
    #[test]
    fn identity_modal_renders_without_panic() {
        eframe::egui::__run_test_ui(|ui| {
            let mut app = IrcApp::for_test();
            app.nick = "globnick".into();
            app.username = "globuser".into();
            app.realname = "Global User".into();
            app.password = "s3cret".into();
            app.ui_identity_modal(ui);
        });
    }

    /// Every Settings category lays out headlessly, including the caution block
    /// shown for automatic transfers.
    #[test]
    fn prefs_modal_renders_without_panic() {
        for tab in [
            SettingsTab::Appearance,
            SettingsTab::Chat,
            SettingsTab::Files,
        ] {
            eframe::egui::__run_test_ui(|ui| {
                let mut app = IrcApp::for_test();
                app.dcc.auto_accept = tab == SettingsTab::Files;
                let mut selected = tab;
                app.ui_prefs_modal(ui, &mut selected);
            });
        }
    }

    /// Remove arms `confirm_remove_server`, which swaps the picker's button row
    /// for a "Remove '<name>'?" prompt. Rendering the prompt must not itself
    /// delete anything — only clicking its own Remove button does.
    #[test]
    fn remove_server_requires_confirmation_before_deleting() {
        let mut app = IrcApp::for_test();
        app.servers.push(sample_server("A", "a.test", "a"));
        app.active_server = Some(0);
        app.ui.confirm_remove_server = true;
        // __run_test_ui requires `Fn`, not `FnMut`, hence the RefCell.
        let app_cell = std::cell::RefCell::new(app);
        eframe::egui::__run_test_ui(|ui| {
            app_cell.borrow_mut().ui_server_list(ui);
        });
        let mut app = app_cell.into_inner();
        assert_eq!(
            app.servers.len(),
            1,
            "merely showing the confirmation prompt deleted the server"
        );
        assert!(
            app.ui.confirm_remove_server,
            "the prompt renders itself, so the flag should still be armed"
        );

        // Closing the dialog (X button / Escape / backdrop) must not leave
        // a stale confirmation armed for next time it's opened.
        app.close_modals();
        assert!(!app.ui.confirm_remove_server);
    }

    /// At the default UI font the Settings dialog stays at its tuned size; at
    /// the largest font offered (24) it must grow instead of clipping content.
    #[test]
    fn settings_window_grows_with_the_ui_font() {
        let size = crate::windows::DialogSize {
            default: [482.0, 402.0],
            min: [360.0, 300.0],
            resizable: true,
        };
        let mut tab = SettingsTab::Appearance;
        let mut app = IrcApp::for_test();
        let (small, _) = settle_dialog(&size, 13.0, |ui| app.ui_prefs_modal(ui, &mut tab));

        let mut tab = SettingsTab::Appearance;
        let mut app = IrcApp::for_test();
        let (large, _) = settle_dialog(&size, 24.0, |ui| app.ui_prefs_modal(ui, &mut tab));

        assert_eq!(
            small,
            eframe::egui::vec2(482.0, 402.0),
            "at the default font the tuned size already fits, so nothing should move"
        );
        assert!(
            large.x > small.x && large.y > small.y,
            "at a 24px UI font the dialog must outgrow its 482x402 default, got {large:?}"
        );
    }

    /// Switching Settings to the Files tab keeps the window's height: the tab
    /// fits in the size the Appearance tab settled on.
    #[test]
    fn settings_files_tab_fits_without_growing_the_window() {
        let size = crate::windows::DialogSize {
            default: [482.0, 402.0],
            min: [360.0, 300.0],
            resizable: true,
        };
        let ctx = test_ctx();
        let mut app = IrcApp::for_test();
        let mut tab = SettingsTab::Appearance;
        let (appearance, _) =
            settle_dialog_on(&ctx, &size, 13.0, |ui| app.ui_prefs_modal(ui, &mut tab));
        let mut tab = SettingsTab::Files;
        let (files, _) = settle_dialog_on(&ctx, &size, 13.0, |ui| app.ui_prefs_modal(ui, &mut tab));
        assert_eq!(files, appearance, "the Files tab grew the window");
    }

    /// Every dialog body settles on a size rather than oscillating between two
    /// of them, at every font size the picker allows.
    #[test]
    fn every_dialog_window_settles_at_every_font_size() {
        let cases: [(&str, crate::windows::DialogSize); 4] = [
            (
                "identity",
                crate::windows::DialogSize {
                    default: [420.0, 220.0],
                    min: [320.0, 200.0],
                    resizable: true,
                },
            ),
            (
                "networks",
                crate::windows::DialogSize {
                    default: [400.0, 255.0],
                    min: [320.0, 150.0],
                    resizable: true,
                },
            ),
            (
                "server_form",
                crate::windows::DialogSize {
                    default: [460.0, 634.0],
                    min: [380.0, 360.0],
                    resizable: true,
                },
            ),
            (
                "settings",
                crate::windows::DialogSize {
                    default: [482.0, 402.0],
                    min: [360.0, 300.0],
                    resizable: true,
                },
            ),
        ];
        for (name, size) in &cases {
            for font in [9.0f32, 13.0, 18.0, 24.0] {
                let mut tab = SettingsTab::Appearance;
                let mut app = IrcApp::for_test();
                if *name == "server_form" {
                    app.server_edit = Some(sample_server("n", "irc.example.org", "kestrel"));
                }
                let (fitted, passes) = settle_dialog(size, font, |ui| match *name {
                    "identity" => app.ui_identity_modal(ui),
                    "networks" | "server_form" => app.ui_networks_modal(ui),
                    _ => app.ui_prefs_modal(ui, &mut tab),
                });
                assert!(
                    fitted.x >= size.default[0] && fitted.y >= size.default[1],
                    "{name} at {font}px shrank below its default: {fitted:?}"
                );
                assert!(
                passes <= 4,
                "{name} at {font}px took {passes} passes to settle — that is a wobble, not a fit"
            );
            }
        }
    }

    /// The Servers picker and the Add/Edit Server form share one native window
    /// (`crate::app`'s `networks_window`), sized per-frame from `NETWORKS_SIZE`
    /// or the taller `SERVER_FORM_SIZE`. Returning to the picker (Cancel or
    /// Save) must shrink that same window back down, since `dialog_window` is
    /// never re-created — its fitted size is just re-measured against a
    /// different `DialogSize` next frame.
    #[test]
    fn networks_window_shrinks_back_after_leaving_the_edit_form() {
        let networks = crate::windows::DialogSize {
            default: [400.0, 255.0],
            min: [320.0, 150.0],
            resizable: true,
        };
        let server_form = crate::windows::DialogSize {
            default: [460.0, 634.0],
            min: [380.0, 360.0],
            resizable: true,
        };

        let ctx = test_ctx();

        let mut app = IrcApp::for_test();
        app.servers = vec![sample_server("Lib", "irc.libera.chat", "miky")];
        app.active_server = Some(0);
        app.server_edit = None;

        let (picker_first, _) =
            settle_dialog_on(&ctx, &networks, 13.0, |ui| app.ui_networks_modal(ui));

        app.server_edit = Some(sample_server("n", "irc.example.org", "kestrel"));
        let (form, _) = settle_dialog_on(&ctx, &server_form, 13.0, |ui| app.ui_networks_modal(ui));
        assert!(
        form.x > picker_first.x && form.y > picker_first.y,
        "the Add/Edit Server form should grow the shared window, got {form:?} vs picker {picker_first:?}"
    );

        // Cancel: back to the picker, same window. `dialog_window` picks
        // `NETWORKS_SIZE` the very next pass, but a real OS window takes a frame
        // or more to actually apply a resize — so that pass still draws inside a
        // viewport whose ACTUAL size is still the form's old, larger one.
        // Simulated explicitly since `settle_dialog_on`'s idealized instant-sync
        // loop assumes every resize already landed and can't reproduce this.
        app.server_edit = None;
        dialog_pass(&ctx, &networks, 13.0, form, form, |ui| {
            app.ui_networks_modal(ui)
        });
        let requested = crate::windows::fitted_size(&ctx, ctx.viewport_id(), &networks);
        assert_eq!(
        requested, picker_first,
        "the picker's first pass back should already ask to shrink to its own size, got {requested:?}"
    );

        // The OS hasn't actually resized yet, so this pass is STILL laid out at
        // the form's old size — only the just-parked *target* changed. This is
        // the frame that must not misread that as fresh overflow and re-inflate
        // the window before the shrink ever visibly lands.
        dialog_pass(&ctx, &networks, 13.0, form, form, |ui| {
            app.ui_networks_modal(ui)
        });
        let while_pending = crate::windows::fitted_size(&ctx, ctx.viewport_id(), &networks);
        assert_eq!(
            while_pending, picker_first,
            "the Networks window snapped back to the form's size {form:?} while its own \
         shrink to {picker_first:?} was still pending with the OS"
        );

        // Once the OS catches up and this pass lays out at the smaller size,
        // the window should still be settled at the picker's own size.
        dialog_pass(&ctx, &networks, 13.0, while_pending, while_pending, |ui| {
            app.ui_networks_modal(ui)
        });
        let settled = crate::windows::fitted_size(&ctx, ctx.viewport_id(), &networks);
        assert_eq!(
            settled, picker_first,
            "the Networks window must shrink back to the picker's own size after \
         leaving the Add/Edit Server form, not stay at the form's size {form:?}"
        );
    }
}
