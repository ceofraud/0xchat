//! Channel membership and mode handling: the status-prefix table
//! (RFC 2812 §3.2.3 plus the `PREFIX` token from `005` RPL_ISUPPORT), the
//! `353` NAMES reply, user modes (§3.1.5), and channel-mode deltas.

/// Default status-mode letters and their display prefixes, in
/// display-priority order (highest first). RFC 2812 §3.2.3 defines `o`
/// and `v`; `q`, `a` and `h` are used by common networks. Replaced by the
/// server's `PREFIX` token (005 RPL_ISUPPORT) when it is sent.
pub const DEFAULT_PREFIX_MODES: &[(char, char)] = &[
    ('q', '~'), // owner
    ('a', '&'), // admin
    ('o', '@'), // operator
    ('h', '%'), // halfop
    ('v', '+'), // voiced
];

/// The display prefix for a status-mode letter (`o` → `@`) within a prefix
/// table, if it is one.
pub fn prefix_for_mode_in(prefixes: &[(char, char)], mode: char) -> Option<char> {
    prefixes.iter().find(|(m, _)| *m == mode).map(|&(_, p)| p)
}

/// The status-mode letter for a display prefix (`@` → `o`) within a prefix
/// table, if it is one.
pub fn mode_for_prefix_in(prefixes: &[(char, char)], prefix: char) -> Option<char> {
    prefixes
        .iter()
        .find(|&(_, p)| *p == prefix)
        .map(|&(m, _)| m)
}

/// A member of a channel: the nick plus the set of status-mode letters the
/// server has granted them (`o` operator, `v` voiced, …). Kept in sync with
/// NAMES replies (RFC 2812 §3.2.5) and MODE changes (RFC 2812 §3.2.3).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ChannelUser {
    /// Status-mode letters currently held, e.g. `['o', 'v']`.
    pub modes: Vec<char>,
    pub nick: String,
    /// Marked away, as last reported by IRCv3 `away-notify`. Only ever
    /// set by an `AWAY` broadcast, so `false` also means "not known".
    pub away: bool,
    /// The services account they are logged in to, from IRCv3
    /// `extended-join` and `account-notify`; `None` when logged out or
    /// not known.
    pub account: Option<String>,
}

impl ChannelUser {
    /// The nick with its highest-priority status prefix, e.g. `@Alice`,
    /// `+bob` or `carol`, using the given prefix table (the server's from
    /// `005` RPL_ISUPPORT, or `DEFAULT_PREFIX_MODES`).
    pub fn display_with(&self, prefixes: &[(char, char)]) -> String {
        for &(mode, prefix) in prefixes {
            if self.modes.contains(&mode) {
                return format!("{prefix}{}", self.nick);
            }
        }
        self.nick.clone()
    }

    /// Grant (`add`) or revoke (`remove`) one status mode.
    pub fn set_mode(&mut self, add: bool, mode: char) {
        if add {
            if !self.modes.contains(&mode) {
                self.modes.push(mode);
            }
        } else {
            self.modes.retain(|&m| m != mode);
        }
    }

    pub fn matches(&self, nick: &str) -> bool {
        self.nick.eq_ignore_ascii_case(nick)
    }
}

/// Parse the name list from an RFC 2812 §3.2.5 `353` NAMES reply: split on
/// spaces, read each nick's channel-status prefixes (`@`, `+`, `%`, `~`, `&`)
/// and return a list sorted case-insensitively by nick.
///
/// *All* leading prefixes are consumed, not just the first — with IRCv3
/// `multi-prefix` a server sends every status a member holds (`@+alice`);
/// stopping at the first would leave `+` glued to the nick.
pub fn parse_names(s: &str, prefixes: &[(char, char)]) -> Vec<ChannelUser> {
    let mut v: Vec<ChannelUser> = s
        .split(' ')
        .filter(|x| !x.is_empty())
        .map(|x| {
            let mut modes = Vec::new();
            let mut rest = x;
            while let Some(c) = rest.chars().next() {
                match mode_for_prefix_in(prefixes, c) {
                    Some(mode) => {
                        if !modes.contains(&mode) {
                            modes.push(mode);
                        }
                        rest = &rest[c.len_utf8()..];
                    }
                    None => break,
                }
            }
            ChannelUser {
                modes,
                nick: rest.to_string(),
                ..Default::default()
            }
        })
        .filter(|u| !u.nick.is_empty())
        .collect();
    v.sort_by_key(|a| a.nick.to_lowercase());
    v
}

/// Channel modes that take a parameter (used to keep MODE argument alignment
/// while walking the mode string).
pub fn mode_takes_param(mode: char) -> bool {
    matches!(
        mode,
        'o' | 'v' | 'h' | 'a' | 'q' | 'b' | 'e' | 'I' | 'k' | 'l'
    )
}

/// Whether channel mode `mode` consumes an argument in a MODE change
/// (`adding` is `true` under `+`). Follows the server's `CHANMODES=A,B,C,D`
/// ISUPPORT value when it sent a usable one — A (lists) and B always take
/// an argument, C only when being set, D never — since networks disagree
/// (Libera's `+j 3:10`, `+f #overflow`; InspIRCd's `+F`/`+J`), and guessing
/// wrong shifts every later argument onto the wrong mode. Without it, the
/// RFC 2812 set from [`mode_takes_param`], with `l` taking one only when
/// set. Status (PREFIX) modes are the caller's to recognise first.
pub fn mode_takes_param_in(chanmodes: Option<&str>, mode: char, adding: bool) -> bool {
    let groups: Vec<&str> = chanmodes
        .map(|v| v.split(',').collect())
        .unwrap_or_default();
    if groups.len() < 3 {
        return mode_takes_param(mode) && (mode != 'l' || adding);
    }
    groups[0].contains(mode) || groups[1].contains(mode) || (adding && groups[2].contains(mode))
}

/// Parse a user-modes string (e.g. `+i`, `-w`, or `+i-w`) into the sorted
/// list of modes that are currently active (RFC 2812 §3.1.5 / `221`).
pub fn parse_umodes(s: &str) -> Vec<char> {
    let mut active: Vec<char> = Vec::new();
    let mut add = true;

    for c in s.chars() {
        match c {
            '+' => add = true,
            '-' => add = false,
            _ => {
                if add {
                    if !active.contains(&c) {
                        active.push(c);
                    }
                } else {
                    active.retain(|&m| m != c);
                }
            }
        }
    }
    active.sort_unstable();
    active
}

/// Render a sorted user-modes list for display, e.g. `+i` or `+iw`.
pub fn usermodes_display(modes: &[char]) -> String {
    if modes.is_empty() {
        "+".to_string()
    } else {
        let mut s = String::from("+");
        for m in modes {
            s.push(*m);
        }
        s
    }
}

/// The mIRC-style display order of `users` as indices into it: status modes
/// first (owner -> admin -> op -> halfop -> voice, per the active prefix
/// table), then everyone else, alphabetical case-insensitively within each
/// group.
///
/// Indices rather than cloned users so a caller can cache the order without
/// duplicating the list; see [`mirc_sort_users`] for the owned form.
pub fn mirc_sort_order(users: &[ChannelUser], prefixes: &[(char, char)]) -> Vec<u32> {
    let rank = |u: &ChannelUser| -> usize {
        for (i, &(mode, _)) in prefixes.iter().enumerate() {
            if u.modes.contains(&mode) {
                return i;
            }
        }
        prefixes.len()
    };
    let mut order: Vec<u32> = (0..users.len() as u32).collect();
    // sort_by_cached_key lowercases each nick once, not per comparison
    order.sort_by_cached_key(|&i| {
        let u = &users[i as usize];
        (rank(u), u.nick.to_lowercase())
    });
    order
}

/// Sort a channel's users mIRC-style, returning owned clones. Prefer
/// [`mirc_sort_order`] where the caller can index into the original list.
pub fn mirc_sort_users(users: &[ChannelUser], prefixes: &[(char, char)]) -> Vec<ChannelUser> {
    mirc_sort_order(users, prefixes)
        .into_iter()
        .map(|i| users[i as usize].clone())
        .collect()
}

pub fn apply_mode_delta(modes: &str, modestr: &str) -> String {
    let modes_part = modes.split(' ').next().unwrap_or("");
    let mut letters: Vec<char> = modes_part
        .chars()
        .filter(|c| *c != '+' && *c != '-')
        .collect();
    let mut add = true;
    for c in modestr.chars() {
        match c {
            '+' => add = true,
            '-' => add = false,
            _ => {
                if matches!(c, 'o' | 'v' | 'h' | 'a' | 'q' | 'b' | 'e' | 'I') {
                    continue;
                }
                if add {
                    if !letters.contains(&c) {
                        letters.push(c);
                    }
                } else {
                    letters.retain(|&x| x != c);
                }
            }
        }
    }
    if letters.is_empty() {
        return String::new();
    }
    let mut s = String::from("+");
    for c in letters {
        s.push(c);
    }
    s
}

/// Parse an ISUPPORT `PREFIX` value, e.g. `(qaohv)~&@%+`, into the ordered
/// (mode, prefix) table. Returns None when malformed.
pub fn parse_prefix_token(v: &str) -> Option<Vec<(char, char)>> {
    let rest = v.strip_prefix('(')?;
    let (modes, prefixes) = rest.split_once(')')?;
    let m: Vec<char> = modes.chars().collect();
    let p: Vec<char> = prefixes.chars().collect();
    if m.is_empty() || m.len() != p.len() {
        return None;
    }
    Some(m.into_iter().zip(p).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user(nick: &str, modes: &str) -> ChannelUser {
        ChannelUser {
            modes: modes.chars().collect(),
            nick: nick.to_string(),
            ..Default::default()
        }
    }

    #[test]
    fn parse_names_keeps_status_prefixes_as_modes() {
        let users = parse_names("@alice +bob carol", DEFAULT_PREFIX_MODES);
        assert_eq!(users.len(), 3);
        assert_eq!(users[0].nick, "alice");
        assert_eq!(users[0].modes, vec!['o']);
        assert_eq!(users[1].nick, "bob");
        assert_eq!(users[1].modes, vec!['v']);
        assert_eq!(users[2].nick, "carol");
        assert!(users[2].modes.is_empty());
    }

    #[test]
    fn parse_names_honours_the_servers_own_prefix_table() {
        let table = parse_prefix_token("(Yo)!@").unwrap();
        let users = parse_names("!admin @op plain", &table);
        assert_eq!(users[0].nick, "admin");
        assert_eq!(users[0].modes, vec!['Y']);
        assert_eq!(users[1].nick, "op");
        assert_eq!(users[1].modes, vec!['o']);
        assert_eq!(users[2].nick, "plain");
    }

    #[test]
    fn parse_names_ignores_empty_fields_from_padded_replies() {
        let users = parse_names("  alice   bob ", DEFAULT_PREFIX_MODES);
        assert_eq!(
            users.iter().map(|u| u.nick.as_str()).collect::<Vec<_>>(),
            vec!["alice", "bob"]
        );
    }

    #[test]
    fn parse_prefix_token_reads_the_ordered_table() {
        assert_eq!(
            parse_prefix_token("(qaohv)~&@%+").unwrap(),
            vec![('q', '~'), ('a', '&'), ('o', '@'), ('h', '%'), ('v', '+')]
        );
    }

    #[test]
    fn parse_prefix_token_rejects_malformed_values() {
        assert!(parse_prefix_token("(qao)~&").is_none());
        assert!(parse_prefix_token("qaohv)~&@%+").is_none());
        assert!(parse_prefix_token("()").is_none());
        assert!(parse_prefix_token("").is_none());
    }

    #[test]
    fn prefix_and_mode_lookups_are_inverses() {
        for &(mode, prefix) in DEFAULT_PREFIX_MODES {
            assert_eq!(prefix_for_mode_in(DEFAULT_PREFIX_MODES, mode), Some(prefix));
            assert_eq!(mode_for_prefix_in(DEFAULT_PREFIX_MODES, prefix), Some(mode));
        }
        assert_eq!(prefix_for_mode_in(DEFAULT_PREFIX_MODES, 'z'), None);
        assert_eq!(mode_for_prefix_in(DEFAULT_PREFIX_MODES, '!'), None);
    }

    #[test]
    fn display_with_shows_the_highest_status_held() {
        let u = user("alice", "vo");
        assert_eq!(u.display_with(DEFAULT_PREFIX_MODES), "@alice");
        assert_eq!(user("bob", "v").display_with(DEFAULT_PREFIX_MODES), "+bob");
        assert_eq!(
            user("carol", "").display_with(DEFAULT_PREFIX_MODES),
            "carol"
        );
    }

    #[test]
    fn mirc_sort_order_ranks_status_then_name() {
        let users = vec![
            user("zoe", ""),
            user("Alice", ""),
            user("bob", "v"),
            user("carol", "o"),
            user("dave", "q"),
        ];
        let order = mirc_sort_order(&users, DEFAULT_PREFIX_MODES);
        let nicks: Vec<&str> = order
            .iter()
            .map(|&i| users[i as usize].nick.as_str())
            .collect();
        assert_eq!(nicks, vec!["dave", "carol", "bob", "Alice", "zoe"]);
    }

    #[test]
    fn mirc_sort_users_agrees_with_mirc_sort_order() {
        let users = vec![
            user("zoe", ""),
            user("bob", "v"),
            user("Alice", "o"),
            user("mallory", ""),
        ];
        let by_order: Vec<&ChannelUser> = mirc_sort_order(&users, DEFAULT_PREFIX_MODES)
            .iter()
            .map(|&i| &users[i as usize])
            .collect();
        let owned = mirc_sort_users(&users, DEFAULT_PREFIX_MODES);
        assert_eq!(owned.len(), by_order.len());
        assert!(owned.iter().zip(by_order).all(|(a, b)| a == b));
    }

    #[test]
    fn mirc_sort_order_is_empty_for_an_empty_channel() {
        assert!(mirc_sort_order(&[], DEFAULT_PREFIX_MODES).is_empty());
    }

    #[test]
    fn parse_umodes_applies_adds_and_removes_in_order() {
        assert_eq!(parse_umodes("+iw"), vec!['i', 'w']);
        assert_eq!(parse_umodes("+iw-w"), vec!['i']);
        assert_eq!(parse_umodes("+w+i+i"), vec!['i', 'w']);
        assert!(parse_umodes("-i").is_empty());
    }

    #[test]
    fn usermodes_display_renders_a_leading_plus() {
        assert_eq!(usermodes_display(&['i', 'w']), "+iw");
        assert_eq!(usermodes_display(&[]), "+");
    }

    #[test]
    fn apply_mode_delta_adds_and_removes_channel_modes() {
        assert_eq!(apply_mode_delta("+nt", "-t+m"), "+nm");
        assert_eq!(apply_mode_delta("+nt", "+t"), "+nt");
        assert_eq!(apply_mode_delta("+n", "-n"), "");
    }

    #[test]
    fn apply_mode_delta_ignores_per_user_and_list_modes() {
        assert_eq!(apply_mode_delta("+nt", "+o"), "+nt");
        assert_eq!(apply_mode_delta("+nt", "+b"), "+nt");
        assert_eq!(apply_mode_delta("+nt", "+ov"), "+nt");
    }

    #[test]
    fn apply_mode_delta_drops_any_stored_mode_arguments() {
        assert_eq!(apply_mode_delta("+ntk secret", "+m"), "+ntkm");
    }

    #[test]
    fn chanmodes_decides_which_modes_take_arguments() {
        let libera = Some("eIbq,k,flj,CFLMPQRSTcgimnprstuz");
        assert!(mode_takes_param_in(libera, 'j', true));
        assert!(!mode_takes_param_in(libera, 'j', false));
        assert!(mode_takes_param_in(libera, 'f', true));
        assert!(
            mode_takes_param_in(libera, 'q', false),
            "Libera's q is a list"
        );
        assert!(mode_takes_param_in(libera, 'k', false));
        assert!(!mode_takes_param_in(libera, 'n', true));
        // no (or an unusable) CHANMODES: the RFC set
        for chanmodes in [None, Some("garbage")] {
            assert!(mode_takes_param_in(chanmodes, 'b', true));
            assert!(mode_takes_param_in(chanmodes, 'l', true));
            assert!(!mode_takes_param_in(chanmodes, 'l', false));
            assert!(!mode_takes_param_in(chanmodes, 'j', true));
        }
    }

    #[test]
    fn mode_takes_param_covers_the_argument_modes() {
        for m in ['o', 'v', 'h', 'a', 'q', 'b', 'e', 'I', 'k', 'l'] {
            assert!(mode_takes_param(m), "{m} should take a parameter");
        }
        for m in ['n', 't', 'm', 'i', 's'] {
            assert!(!mode_takes_param(m), "{m} should not take a parameter");
        }
    }
}

#[cfg(test)]
mod multi_prefix_tests {
    use super::*;

    #[test]
    fn parse_names_reads_every_prefix_a_member_holds() {
        let users = parse_names("@+alice ~&@%+bob +carol", DEFAULT_PREFIX_MODES);
        assert_eq!(users[0].nick, "alice");
        assert_eq!(users[0].modes, vec!['o', 'v']);
        assert_eq!(users[1].nick, "bob");
        assert_eq!(users[1].modes, vec!['q', 'a', 'o', 'h', 'v']);
        assert_eq!(users[2].nick, "carol");
        assert_eq!(users[2].modes, vec!['v']);
    }

    #[test]
    fn a_multi_prefixed_member_is_the_same_member_as_the_bare_nick() {
        let with = parse_names("@+alice", DEFAULT_PREFIX_MODES);
        let without = parse_names("alice", DEFAULT_PREFIX_MODES);
        assert_eq!(with[0].nick, without[0].nick);
        assert!(with[0].matches("alice"));
    }

    #[test]
    fn a_nick_that_merely_starts_with_a_non_prefix_symbol_is_untouched() {
        let users = parse_names("_alice [bob]", DEFAULT_PREFIX_MODES);
        assert_eq!(users[0].nick, "[bob]");
        assert_eq!(users[1].nick, "_alice");
        assert!(users.iter().all(|u| u.modes.is_empty()));
    }

    #[test]
    fn a_bare_prefix_with_no_nick_is_dropped() {
        let users = parse_names("@ @alice", DEFAULT_PREFIX_MODES);
        assert_eq!(users.len(), 1);
        assert_eq!(users[0].nick, "alice");
    }
}
