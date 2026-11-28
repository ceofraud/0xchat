//! Indexed channel membership. Storage order is independent of display order;
//! all identity mutations update the index in the same operation.
use crate::format::fold_str;
use crate::model::ChannelUser;
use std::collections::HashMap;
use std::ops::Deref;

#[derive(Clone, Default)]
pub struct Members {
    users: Vec<ChannelUser>,
    index: HashMap<String, usize>,
    mode: u8,
}

impl Deref for Members {
    type Target = [ChannelUser];
    fn deref(&self) -> &Self::Target {
        &self.users
    }
}

impl From<Vec<ChannelUser>> for Members {
    fn from(users: Vec<ChannelUser>) -> Self {
        let mut result = Self::default();
        for user in users {
            result.insert(user);
        }
        result
    }
}

impl Members {
    pub fn set_casemapping(&mut self, mode: u8) -> bool {
        if self.mode == mode {
            return false;
        }
        self.mode = mode;
        self.index.clear();
        for user in std::mem::take(&mut self.users) {
            self.insert(user);
        }
        true
    }

    pub fn by_name(&self, nick: &str) -> Option<&ChannelUser> {
        self.index
            .get(&fold_str(nick, self.mode))
            .map(|&i| &self.users[i])
    }

    pub fn insert(&mut self, user: ChannelUser) -> bool {
        let key = fold_str(&user.nick, self.mode);
        if let Some(&i) = self.index.get(&key) {
            let before = self.users[i].modes.len();
            for mode in user.modes {
                self.users[i].set_mode(true, mode);
            }
            return self.users[i].modes.len() != before;
        }
        self.index.insert(key, self.users.len());
        self.users.push(user);
        true
    }

    pub fn remove(&mut self, nick: &str) -> bool {
        let Some(i) = self.index.remove(&fold_str(nick, self.mode)) else {
            return false;
        };
        self.users.swap_remove(i);
        if let Some(moved) = self.users.get(i) {
            self.index.insert(fold_str(&moved.nick, self.mode), i);
        }
        true
    }

    pub fn rename(&mut self, old: &str, new: &str) -> bool {
        let Some(&i) = self.index.get(&fold_str(old, self.mode)) else {
            return false;
        };
        let mut user = self.users[i].clone();
        self.remove(old);
        user.nick = new.into();
        self.insert(user);
        true
    }

    pub fn set_mode(&mut self, nick: &str, add: bool, mode: char) -> bool {
        let Some(&i) = self.index.get(&fold_str(nick, self.mode)) else {
            return false;
        };
        let before = self.users[i].modes.contains(&mode);
        self.users[i].set_mode(add, mode);
        before != add
    }

    /// Record an IRCv3 `away-notify` change. Returns whether it changed.
    pub fn set_away(&mut self, nick: &str, away: bool) -> bool {
        let Some(&i) = self.index.get(&fold_str(nick, self.mode)) else {
            return false;
        };
        let changed = self.users[i].away != away;
        self.users[i].away = away;
        changed
    }

    /// Record the services account `nick` is logged in to (`None`: logged
    /// out), from `extended-join` or `account-notify`. Returns whether it
    /// changed.
    pub fn set_account(&mut self, nick: &str, account: Option<&str>) -> bool {
        let Some(&i) = self.index.get(&fold_str(nick, self.mode)) else {
            return false;
        };
        if self.users[i].account.as_deref() == account {
            return false;
        }
        self.users[i].account = account.map(str::to_string);
        true
    }

    pub fn clear(&mut self) {
        self.users.clear();
        self.index.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn user(nick: &str) -> ChannelUser {
        ChannelUser {
            nick: nick.into(),
            ..Default::default()
        }
    }
    #[test]
    fn removal_and_rename_keep_swapped_members_addressable() {
        let mut members: Members = vec![user("a"), user("b"), user("c")].into();
        assert!(members.remove("A"));
        assert!(members.set_mode("C", true, 'o'));
        assert!(members.rename("b", "d"));
        assert!(members.by_name("b").is_none());
        assert!(members.by_name("D").is_some());
        assert!(members.by_name("c").unwrap().modes.contains(&'o'));
    }
    #[test]
    fn away_and_account_survive_renames_and_report_only_real_changes() {
        let mut members: Members = vec![user("a"), user("b")].into();
        assert!(members.set_away("A", true));
        assert!(!members.set_away("a", true), "already away");
        assert!(members.set_account("b", Some("acct")));
        assert!(!members.set_account("B", Some("acct")), "same account");
        assert!(!members.set_away("nobody", true));
        assert!(members.rename("a", "c"));
        assert!(members.by_name("c").unwrap().away);
        assert!(members.set_account("b", None));
        assert_eq!(members.by_name("b").unwrap().account, None);
    }
    #[test]
    fn casemapping_changes_reindex_and_merge_equivalent_nicks() {
        let mut members: Members = vec![user("nick["), user("nick{")].into();
        assert_eq!(members.len(), 2);
        members.set_casemapping(1);
        assert_eq!(members.len(), 1);
        assert!(members.remove("NICK{"));
        assert!(members.is_empty());
        members.set_casemapping(2);
        members.insert(user("nick~"));
        members.insert(user("nick^"));
        assert_eq!(members.len(), 2);
        members.set_casemapping(1);
        assert_eq!(members.len(), 1);
    }
}
