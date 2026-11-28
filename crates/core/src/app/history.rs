//! Chat input history: recall previously submitted slash commands with
//! Arrow Up/Down, shell-style. Plain chat text is never recorded — only
//! lines starting with `/` (see `IrcApp::handle_input`). Pure state
//! transitions shared by every frontend — rendering (and deciding when
//! arrow keys reach this instead of the command-completion popup) lives in
//! each frontend.

use super::IrcApp;

impl IrcApp {
    /// Recall the previous (older) history entry. The first press saves the
    /// current (not-yet-submitted) input as the draft, so arrowing back down
    /// past the newest entry restores exactly what was being typed.
    pub fn history_prev(&mut self) {
        if self.ui.input_history.is_empty() {
            return;
        }
        let next_index = match self.ui.history_index {
            None => {
                self.ui.history_draft = self.ui.input.clone();
                self.ui.input_history.len() - 1
            }
            Some(0) => return,
            Some(i) => i - 1,
        };
        self.ui.history_index = Some(next_index);
        self.ui.input = self.ui.input_history[next_index].clone();
    }

    /// Recall the next (newer) history entry, or restore the saved draft
    /// once past the newest entry. No-op while not currently browsing.
    pub fn history_next(&mut self) {
        let Some(i) = self.ui.history_index else {
            return;
        };
        if i + 1 < self.ui.input_history.len() {
            self.ui.history_index = Some(i + 1);
            self.ui.input = self.ui.input_history[i + 1].clone();
        } else {
            self.ui.history_index = None;
            self.ui.input = std::mem::take(&mut self.ui.history_draft);
        }
    }

    /// Jump straight to `index` (clicking a row in the history popup) —
    /// same bookkeeping as `history_prev`/`history_next`, just not
    /// necessarily adjacent to the current position.
    pub fn history_select(&mut self, index: usize) {
        let Some(line) = self.ui.input_history.get(index) else {
            return;
        };
        if self.ui.history_index.is_none() {
            self.ui.history_draft = self.ui.input.clone();
        }
        self.ui.history_index = Some(index);
        self.ui.input = line.clone();
    }

    /// Abandon browsing and restore the draft that was being typed before
    /// the first Arrow Up (Escape). No-op while not currently browsing.
    pub fn history_cancel(&mut self) {
        if self.ui.history_index.take().is_some() {
            self.ui.input = std::mem::take(&mut self.ui.history_draft);
        }
    }
}
