//! Tab-completion (nicks) and slash-command completion: pure state
//! transitions shared by every frontend. Rendering the completion popup
//! itself is UI-framework-specific and lives in each frontend (e.g.
//! `ui-egui`'s `ui_command_popup`).

use crate::model::Tab;

use super::IrcApp;

impl IrcApp {
    /// Complete the word before the cursor from the nicks of the active
    /// channel or DM. `back` cycles the match list backwards (Shift+Tab).
    /// A `:` is appended when the completed nick starts the input, mIRC-style.
    pub fn cycle_tab_completion(&mut self, back: bool) {
        let Some(sid) = crate::model::tab_session(&self.ui.active) else {
            return;
        };
        let Some(s) = self.session(sid) else {
            return;
        };
        let nicks: Vec<String> = match self.ui.active {
            Tab::Channel(_, cid) => s
                .channel_by_id(cid)
                .map(|c| c.users.iter().map(|u| u.nick.clone()).collect())
                .unwrap_or_default(),
            Tab::Private(_, did) => s
                .dm_by_id(did)
                .map(|d| vec![d.nick.clone()])
                .unwrap_or_default(),
            _ => return,
        };
        if nicks.is_empty() {
            return;
        }
        // word being completed: everything after the last space, snapshot
        // first to mutate self freely. A trailing space (a nick was just
        // completed) continues cycling the remembered list instead of
        // completing the empty new word.
        let trailing_space = self.ui.input.ends_with(' ');
        let (head, prefix) = if trailing_space {
            let trimmed = self.ui.input.trim_end();
            let head = trimmed
                .rsplit_once(' ')
                .map(|(h, _)| h.to_string())
                .unwrap_or_default();
            (head, self.ui.tab_prefix.clone())
        } else {
            match self.ui.input.rsplit_once(' ') {
                Some((h, p)) => (h.to_string(), p.to_string()),
                None => (String::new(), self.ui.input.clone()),
            }
        };
        if prefix.is_empty() {
            return;
        }
        let fresh = !trailing_space && self.ui.tab_prefix != prefix;
        let matches = self.complete_matches(&prefix, &nicks);
        if matches.is_empty() {
            return;
        }
        // a fresh cycle starts at the first match; repeated Tab/Shift+Tab
        // cycles through the remembered list
        self.ui.tab_index = if fresh {
            if back {
                matches.len() - 1
            } else {
                0
            }
        } else if back {
            (self.ui.tab_index + matches.len() - 1) % matches.len()
        } else {
            (self.ui.tab_index + 1) % matches.len()
        };
        self.ui.tab_prefix = prefix;
        self.ui.tab_matches = matches;
        let cand = self.ui.tab_matches[self.ui.tab_index].clone();
        // mIRC: nick starting the input gets a colon ("nick: text")
        if head.is_empty() {
            self.ui.input = format!("{cand}: ");
        } else {
            self.ui.input = format!("{head} {cand}");
        }
    }

    /// The nicks matching `prefix` (case-insensitive, excluding ourselves),
    /// sorted. If the last completion cycle is still current (the user kept
    /// the same prefix), return the existing match list instead.
    pub fn complete_matches(&mut self, prefix: &str, nicks: &[String]) -> Vec<String> {
        if self.ui.tab_prefix == prefix && !self.ui.tab_matches.is_empty() {
            return self.ui.tab_matches.clone();
        }
        let Some(si) = self.active_session_index() else {
            return Vec::new();
        };
        let mut matches: Vec<String> = nicks
            .iter()
            .filter(|n| {
                !self.sessions[si].ci_eq(n, &self.sessions[si].current_nick)
                    && n.to_lowercase().starts_with(&prefix.to_lowercase())
            })
            .cloned()
            .collect();
        matches.sort_by_key(|a| a.to_lowercase());
        matches
    }

    /// Recompute `cmd_matches` from `self.ui.input`. The popup is open only
    /// while the input is a slash command still being typed — a bare `/`
    /// through the command word, no space yet — and the user hasn't just
    /// dismissed this exact input with Escape.
    pub fn refresh_command_completion(&mut self) {
        if self.ui.cmd_dismissed_at.as_deref() != Some(self.ui.input.as_str()) {
            self.ui.cmd_dismissed_at = None;
        }
        let show = match self.ui.input.strip_prefix('/') {
            Some(rest) if !rest.contains(' ') && self.ui.cmd_dismissed_at.is_none() => Some(rest),
            _ => None,
        };
        match show {
            Some(prefix) => {
                self.ui.cmd_matches = crate::format::command_matches(prefix);
                if self.ui.cmd_index >= self.ui.cmd_matches.len() {
                    self.ui.cmd_index = self.ui.cmd_matches.len().saturating_sub(1);
                }
            }
            None => {
                self.ui.cmd_matches.clear();
                self.ui.cmd_index = 0;
            }
        }
    }

    /// Move the highlighted row in the command-completion popup, wrapping at
    /// either end (mirrors the wrap arithmetic in `cycle_tab_completion`).
    pub fn move_command_selection(&mut self, back: bool) {
        if self.ui.cmd_matches.is_empty() {
            return;
        }
        self.ui.cmd_index =
            crate::model::wrapping_step(self.ui.cmd_index, self.ui.cmd_matches.len(), back);
    }

    /// Accept the highlighted command: replace the input with `/name ` and
    /// close the popup. The trailing space both matches mIRC-style
    /// completion conventions and closes the popup on the next frame (a
    /// space means "moved on to arguments").
    pub fn accept_command_completion(&mut self) {
        let Some(cmd) = self.ui.cmd_matches.get(self.ui.cmd_index) else {
            return;
        };
        self.ui.input = format!("/{} ", cmd.name);
        self.ui.cmd_matches.clear();
        self.ui.cmd_index = 0;
        self.ui.cmd_dismissed_at = None;
        self.ui.focus_input = true;
    }

    /// Prefill the input bar with a slash command and move keyboard focus to
    /// it (menu shortcuts, mIRC-style).
    pub fn prefill_command(&mut self, cmd: &str) {
        self.ui.input = cmd.to_string();
        self.ui.focus_input = true;
    }

    /// Insert a nickname into the chat input from an inline transcript click.
    /// The input widget owns cursor placement, so this appends at the normal
    /// editing position while preserving readable spacing.
    pub fn insert_nick_into_input(&mut self, nick: &str) {
        if self
            .ui
            .input
            .chars()
            .last()
            .is_some_and(|c| !c.is_whitespace())
        {
            self.ui.input.push(' ');
        }
        self.ui.input.push_str(nick);
        self.ui.input.push(' ');
        self.ui.focus_input = true;
    }
}
