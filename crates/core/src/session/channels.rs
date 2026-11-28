//! Channel and DM membership: joining, leaving, the user list and
//! its modes, and the remembered-channel/rejoin bookkeeping.

use std::collections::HashMap;

use crate::format::{apply_mode_delta, mode_takes_param_in, usermodes_display};
use crate::ids::DmId;
use crate::model::{Channel, ChannelUser, DmChannel, Global, MaskEntry, MaskListKind, Tab};

use super::{eq_folded, ServerSession};

impl ServerSession {
    /// The name of every open channel. A snapshot copy — used before a loop
    /// that needs `&mut self` per iteration (e.g. `channel_mut`), so the
    /// borrow checker doesn't see it held across the whole loop.
    pub(super) fn channel_names(&self) -> Vec<String> {
        self.channels.iter().map(|c| c.name.clone()).collect()
    }

    /// Create the channel if absent, add `nick` (if non-empty) to its user
    /// list, and switch to it when newly created — unless `switch` is
    /// false, for channels opened in the background (e.g. an automatic
    /// rejoin) that shouldn't yank the view away from wherever the user is.
    pub(crate) fn ensure_channel(&mut self, name: &str, nick: &str, g: &mut Global, switch: bool) {
        let created = self.channel_index(name).is_none();
        if created {
            let history = if g.save_channel_history {
                let server = self.server_key().to_string();
                g.channel_history
                    .restore(&server, name, g.channel_history_lines)
                    .unwrap_or_default()
            } else {
                crate::transcript::Transcript::default()
            };
            let id = self.alloc_channel_id();
            self.channels.push(Channel {
                id,
                name: name.to_string(),
                users: Default::default(),
                transcript: history,
                activity: crate::model::ConversationActivity::None,
                topic: String::new(),
                modes: String::new(),
                created: None,
                bans: Vec::new(),
                invite_masks: Vec::new(),
                exceptions: Vec::new(),
                mask_lists_receiving: [false; 3],
                users_generation: 0,
                sorted_users_cache: Vec::new(),
                // mismatched against users_generation (0) so the first
                // render always computes fresh rather than trusting an
                // empty cache that happens to match
                sorted_users_gen: u64::MAX,
                own_modes_cache: Vec::new(),
                own_modes_gen: u64::MAX, // same reason as sorted_users_gen
                // 0 matches an empty transcript's total_ever, so an empty
                // channel isn't captured; one restored from durable history
                // has a non-zero total and is captured once on the next
                // tick (capture compares before marking dirty, so a no-op)
                history_revision: 0,
            });
            if switch {
                *g.active = Tab::Channel(self.id, id);
            }
        }
        if !nick.is_empty() {
            self.add_user_to_channel(name, nick);
        }
    }

    pub fn add_user_to_channel(&mut self, name: &str, nick: &str) {
        if let Some(ch) = self.channel_mut(name) {
            if ch.users.insert(ChannelUser {
                modes: Vec::new(),
                nick: nick.to_string(),
                ..Default::default()
            }) {
                ch.users_generation = ch.users_generation.wrapping_add(1);
            }
        }
    }

    /// `old_nick` became `new_nick`, and DMs with both are open: move the
    /// renamed DM (`from`) into the existing one (`into`), interleaving the
    /// two transcripts by time, and point the active tab at the survivor.
    pub(super) fn merge_dm_into(
        &mut self,
        from: usize,
        into: usize,
        old_nick: &str,
        new_nick: &str,
        g: &mut Global,
    ) {
        let renamed = self.dms.remove(from);
        let into = if from < into { into - 1 } else { into };
        let dm = &mut self.dms[into];
        let mut merged: Vec<_> = dm
            .transcript
            .iter()
            .chain(renamed.transcript.iter())
            .cloned()
            .collect();
        // stable: lines from the same second keep their own order
        merged.sort_by_key(|m| m.at);
        dm.transcript = crate::transcript::Transcript::from_messages_read(merged);
        dm.transcript.push_line_with_nick(
            old_nick,
            format!("*** {old_nick} is now known as {new_nick}"),
        );
        dm.activity = dm.activity.max(renamed.activity);
        if *g.active == Tab::Private(self.id, renamed.id) {
            *g.active = Tab::Private(self.id, dm.id);
        }
    }

    pub fn remove_user_from_channel(&mut self, name: &str, nick: &str) {
        if let Some(ch) = self.channel_mut(name) {
            if ch.users.remove(nick) {
                ch.users_generation = ch.users_generation.wrapping_add(1);
            }
        }
    }

    /// Apply an RFC 2812 §3.2.3 channel `MODE` change: update the status
    /// prefixes of the affected users in the user list and log the change to
    /// the channel transcript (e.g. `*** bob sets mode: +v miky2020`).
    pub fn handle_channel_mode(
        &mut self,
        chan: &str,
        setter: &str,
        modestr: &str,
        args: &[String],
    ) {
        if self.channel_index(chan).is_none() {
            return; // not one of our channels (e.g. a usermode change)
        }
        let mut add = true;
        let mut args = args.iter();
        // mIRC-style display: mode letters (with signs) then consumed
        // arguments, e.g. "-o+v alice bob"
        let mut modes_disp = String::new();
        let mut args_disp = String::new();
        let mut sign: Option<char> = None;
        let mut updates: Vec<(bool, char, String)> = Vec::new();
        let mut mask_updates: Vec<(bool, MaskListKind, String)> = Vec::new();
        let chanmodes = self.isupport.get("CHANMODES").cloned();
        let chanmodes = chanmodes.as_deref();

        for c in modestr.chars() {
            match c {
                '+' => {
                    add = true;
                    if sign != Some('+') {
                        modes_disp.push('+');
                        sign = Some('+');
                    }
                }
                '-' => {
                    add = false;
                    if sign != Some('-') {
                        modes_disp.push('-');
                        sign = Some('-');
                    }
                }
                _ => {
                    modes_disp.push(c);
                    if self.prefix_for_mode(c).is_some() {
                        // status modes take one argument: the target nick
                        if let Some(target) = args.next() {
                            args_disp.push_str(target);
                            args_disp.push(' ');
                            updates.push((add, c, target.clone()));
                        }
                    } else if mode_takes_param_in(chanmodes, c, add) {
                        // other parameterised modes (b/k/l/e/I, or whatever
                        // the server's CHANMODES says) consume an argument
                        // too, for alignment ('-l' takes none)
                        if let Some(arg) = args.next() {
                            args_disp.push_str(arg);
                            args_disp.push(' ');
                            let kind = match c {
                                'b' => Some(MaskListKind::Ban),
                                'e' => Some(MaskListKind::Exception),
                                'I' => Some(MaskListKind::Invite),
                                _ => None,
                            };
                            if let Some(kind) = kind {
                                mask_updates.push((add, kind, arg.clone()));
                            }
                        }
                    }
                }
            }
        }

        for (add, mode, target) in updates {
            if let Some(ch) = self.channel_mut(chan) {
                if ch.users.set_mode(&target, add, mode) {
                    ch.users_generation = ch.users_generation.wrapping_add(1);
                }
            }
        }

        // keep the stored mask lists (from 367/346/348) in step, so
        // Unban sees bans set after the listing
        let casemapping = self.casemapping_mode();
        if let Some(ch) = self.channel_mut(chan) {
            for (add, kind, mask) in mask_updates {
                let list = ch.mask_list_mut(kind);
                let pos = list
                    .iter()
                    .position(|e| eq_folded(&e.mask, &mask, casemapping));
                match (add, pos) {
                    (true, None) => list.push(MaskEntry {
                        mask,
                        setter: setter.to_string(),
                        time: Some(crate::transcript::now_secs()),
                    }),
                    (false, Some(_)) => {
                        list.retain(|e| !eq_folded(&e.mask, &mask, casemapping));
                    }
                    _ => {}
                }
            }
        }

        // keep the channel's stored mode string (from 324) in sync,
        // skipping per-user status modes and list modes
        if let Some(ch) = self.channel_mut(chan) {
            ch.modes = apply_mode_delta(&ch.modes, modestr);
        }

        let display = if args_disp.is_empty() {
            modes_disp
        } else {
            format!("{modes_disp} {}", args_disp.trim_end())
        };
        self.push_channel_line(chan, format!("*** {setter} sets mode: {display}"));
    }

    /// Apply an RFC 2812 §3.1.5 *user* mode change to our own modes (the
    /// server echo of `MODE <ournick> +i` etc.): walk the sign/letter string
    /// and add/remove each mode letter.
    pub fn apply_usermode_change(&mut self, modestr: &str) {
        let mut add = true;
        for c in modestr.chars() {
            match c {
                '+' => add = true,
                '-' => add = false,
                _ => {
                    if add {
                        if !self.usermodes.contains(&c) {
                            self.usermodes.push(c);
                        }
                    } else {
                        self.usermodes.retain(|&m| m != c);
                    }
                }
            }
        }
        self.usermodes.sort_unstable();
        self.push_log(format!(
            "[mode] your modes are now {}",
            usermodes_display(&self.usermodes)
        ));
    }

    /// Open (create if absent) a private conversation with `nick` and return
    /// its id. With `switch` the conversation becomes the active tab
    /// (user-initiated opens); incoming messages pass `switch = false` so the
    /// current tab is left untouched and the fresh DM shows an unread marker
    /// instead.
    pub fn ensure_dm(&mut self, nick: &str, g: &mut Global, switch: bool) -> DmId {
        if let Some(i) = self.dm_index(nick) {
            let id = self.dms[i].id;
            if switch {
                *g.active = Tab::Private(self.id, id);
            }
            return id;
        }
        let id = self.alloc_dm_id();
        self.dms.push(DmChannel {
            id,
            nick: nick.to_string(),
            transcript: crate::transcript::Transcript::default(),
            activity: crate::model::ConversationActivity::None,
        });
        if switch {
            *g.active = Tab::Private(self.id, id);
        }
        id
    }

    /// Copy the current channel transcripts into the app-wide durable history
    /// store before a disconnect or tab close can drop them from memory.
    pub fn capture_channel_history(&self, g: &mut Global) {
        if !g.save_channel_history {
            return;
        }
        let server = self.server_key().to_string();
        for channel in &self.channels {
            g.channel_history
                .capture_channel(&server, channel, g.channel_history_lines);
        }
    }

    /// Request a channel listing from the server (RFC 2812 §3.2.6 LIST) and
    /// open the channel-browser tab.
    pub fn open_channel_list(&mut self, g: &mut Global) {
        if !self.connected {
            return;
        }
        self.channel_list.clear();
        self.channel_list_revision += 1;
        self.channel_list_complete = false;
        self.channel_list_open = true;
        self.send_line("LIST".into());
        *g.active = Tab::ChannelList(self.id);
    }

    /// Leave a channel from the UI (the × button): send `PART` to the server
    /// (RFC 2812 §3.2.2) and close the tab.
    pub fn leave_channel(&mut self, idx: usize, g: &mut Global) {
        let Some(ch) = self.channels.get(idx) else {
            return;
        };
        let chan = ch.name.clone();
        let id = ch.id;
        self.forget_channel(&chan, g);
        self.send_raw(format!("PART {chan}\r\n"));
        self.close_tab(Tab::Channel(self.id, id), g);
    }

    /// Join a channel from the UI (e.g. clicking a row in the channel
    /// browser): open a tab optimistically and send `JOIN` (§3.2.1).
    pub(crate) fn join_channel(&mut self, chan: &str, g: &mut Global) {
        self.ensure_channel(chan, &self.current_nick.clone(), g, true);
        self.send_raw(format!("JOIN {chan}\r\n"));
    }

    /// Rejoin a channel we're already in (right-click → "Rejoin"): re-send
    /// `PART` then `JOIN` without closing or forgetting the tab, unlike
    /// [`Self::leave_channel`]. A manual resync for when a channel's state
    /// has drifted from the server's (e.g. after a netsplit).
    pub fn rejoin_channel(&mut self, idx: usize) {
        let Some(ch) = self.channels.get(idx) else {
            return;
        };
        let chan = ch.name.clone();
        self.send_raw(format!("PART {chan}\r\n"));
        self.send_raw(format!("JOIN {chan}\r\n"));
    }

    /// Record `chan` as joined on the current server (called on our own JOIN
    /// echo) and write it through to config.json, so a restart can offer to
    /// rejoin it. Idempotent: a rejoin echo doesn't duplicate the entry.
    pub fn remember_channel(&mut self, chan: &str, g: &mut Global) {
        let key = self.server_key().to_string();
        let list = g.remembered_channels.entry(key).or_default();
        if !list.iter().any(|c| c == chan) {
            list.push(chan.to_string());
            *g.settings_dirty = true;
        }
    }

    /// Drop `chan` from the current server's remembered list (called on our
    /// own PART echo and when the UI parts a channel) and write through.
    /// Idempotent: PART echoes and tab closes can both arrive for one leave.
    pub fn forget_channel(&mut self, chan: &str, g: &mut Global) {
        let key = self.server_key().to_string();
        if let Some(list) = g.remembered_channels.get_mut(&key) {
            let before = list.len();
            list.retain(|c| c != chan);
            if list.len() != before {
                if list.is_empty() {
                    g.remembered_channels.remove(&key);
                }
                *g.settings_dirty = true;
            }
        }
    }

    /// Re-`JOIN` `targets`, opening (or reusing) their tabs. Stale user
    /// lists are cleared first — fresh `353` replies repopulate them. Runs
    /// automatically (after a (re)connect, not a user click), so it opens
    /// tabs in the background rather than switching to the last one.
    pub(crate) fn rejoin_channels(&mut self, targets: &[String], g: &mut Global) {
        for chan in targets {
            if let Some(ch) = self.channel_mut(chan) {
                ch.users.clear();
                ch.users_generation = ch.users_generation.wrapping_add(1);
            }
            self.ensure_channel(chan, &self.current_nick.clone(), g, false);
            self.send_raw(format!("JOIN {chan}\r\n"));
        }
        self.push_log(format!("*** Rejoined: {}", targets.join(", ")));
    }

    /// Handle the startup dialog's confirmed choice: JOIN immediately when
    /// already registered, otherwise hold them until the next `001`.
    pub fn queue_rejoin(&mut self, chans: Vec<String>, g: &mut Global) {
        if chans.is_empty() {
            return;
        }
        if self.registered {
            self.rejoin_channels(&chans, g);
        } else {
            self.startup_rejoins = chans;
        }
    }

    /// The channels currently ticked in the rejoin dialog (all are pre-checked
    /// when the dialog opens).
    pub fn chosen_rejoin_channels(&self) -> Vec<String> {
        self.rejoin_choices
            .iter()
            .filter(|(_, checked)| *checked)
            .map(|(chan, _)| chan.clone())
            .collect()
    }

    /// Arm the rejoin-remembered-channels dialog for the *current* server —
    /// once per session per server, so answering it (Skip) isn't undone by a
    /// later reconnect to the same server. Connecting to another server arms
    /// that server's dialog. With `auto` set (Settings > Chat "Automatically
    /// rejoin previous channels") the dialog is skipped and every remembered
    /// channel is queued for the next `001` instead.
    pub fn arm_rejoin_dialog(&mut self, remembered: &HashMap<String, Vec<String>>, auto: bool) {
        let key = self.server_key().to_string();
        if self.rejoin_armed {
            return;
        }
        self.rejoin_armed = true;
        let remembered = remembered.get(&key).cloned().unwrap_or_default();
        if auto {
            self.startup_rejoins = remembered;
            return;
        }
        self.rejoin_choices = remembered.iter().map(|c| (c.clone(), true)).collect();
        self.show_rejoin_dialog = !self.rejoin_choices.is_empty();
    }

    /// The rejoin dialog only appears once the connection to the server is
    /// established — until then it stays armed (`show_rejoin_dialog`) but
    /// hidden.
    pub fn rejoin_dialog_visible(&self) -> bool {
        self.show_rejoin_dialog && self.connected
    }
}
