//! RFC 2812 §2.2 case folding. Nicks and channel names compare
//! case-insensitively, but *which* characters fold together depends on the
//! server's `CASEMAPPING` token (`005` RPL_ISUPPORT): `ascii`,
//! `rfc1459` (which also folds `[]\~` onto `{}|^`), or `strict-rfc1459`
//! (the same without the `~`/`^` pair).

/// RFC 2812 §2.2 `rfc1459` case folding: lowercase ASCII, then `[`→`{`,
/// `]`→`}`, `\`→`|`, `~`→`^`.
pub fn fold_rfc1459(c: char) -> char {
    match c {
        'A'..='Z' => c.to_ascii_lowercase(),
        '[' => '{',
        ']' => '}',
        '\\' => '|',
        '~' => '^',
        _ => c,
    }
}

/// `strict-rfc1459` folding: like `rfc1459` but without the `~`/`^` pair.
pub fn fold_rfc1459_strict(c: char) -> char {
    match c {
        'A'..='Z' => c.to_ascii_lowercase(),
        '[' => '{',
        ']' => '}',
        '\\' => '|',
        _ => c,
    }
}

/// Fold one char with the given casemapping mode (0 = ASCII, 1 = rfc1459,
/// 2 = strict-rfc1459).
pub fn fold_char(c: char, mode: u8) -> char {
    match mode {
        1 => fold_rfc1459(c),
        2 => fold_rfc1459_strict(c),
        _ => c.to_ascii_lowercase(),
    }
}

/// Fold a whole nick/channel name with the given casemapping mode.
pub fn fold_str(s: &str, mode: u8) -> String {
    s.chars().map(|c| fold_char(c, mode)).collect()
}

/// Whether `text` contains `nick` as a complete IRC nickname, honoring the
/// server's CASEMAPPING (`nick:` is a mention, `nickname` is not).
pub fn contains_nick(text: &str, nick: &str, mode: u8) -> bool {
    contains_nick_folded(text, &fold_str(nick, mode), mode)
}

/// [`contains_nick`] against an already-folded needle: folds `text` on the
/// fly instead of allocating a folded copy, for hot paths (grouped-view
/// rebuild) that re-check many messages. `folded_nick` must already be
/// `fold_str(nick, mode)`.
pub fn contains_nick_folded(text: &str, folded_nick: &str, mode: u8) -> bool {
    if folded_nick.is_empty() {
        return false;
    }
    for (start, _) in text.char_indices() {
        let mut needle_chars = folded_nick.chars();
        let mut cursor = &text[start..];
        let mut matched_bytes = 0usize;
        let matched = loop {
            let Some(expected) = needle_chars.next() else {
                break true;
            };
            let mut it = cursor.char_indices();
            let Some((_, c)) = it.next() else {
                break false;
            };
            if fold_char(c, mode) != expected {
                break false;
            }
            let take = it.next().map_or(cursor.len(), |(i, _)| i);
            matched_bytes += take;
            cursor = &cursor[take..];
        };
        if matched {
            let end = start + matched_bytes;
            let before = text[..start].chars().next_back();
            let after = text[end..].chars().next();
            if !before.is_some_and(is_nick_char) && !after.is_some_and(is_nick_char) {
                return true;
            }
        }
    }
    false
}

/// RFC 2812 nickname characters after the first character. Treating a hyphen
/// as part of a nick avoids highlighting `alex` in `alex-dev`.
fn is_nick_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '-' | '[' | ']' | '\\' | '`' | '^' | '{' | '}' | '|')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nick_mentions_require_boundaries_and_honor_rfc1459() {
        assert!(contains_nick("hello Alex:", "alex", 0));
        assert!(!contains_nick("alexander", "alex", 0));
        assert!(!contains_nick("alex-dev", "alex", 0));
        assert!(contains_nick("nick{", "nick[", 1));
    }

    #[test]
    fn contains_nick_folded_agrees_with_contains_nick() {
        assert!(contains_nick_folded("hello Alex:", "alex", 0));
        assert!(!contains_nick_folded("alexander", "alex", 0));
        assert!(!contains_nick_folded("alex-dev", "alex", 0));
        // needle must already be folded: fold_str("nick[", 1) == "nick{"
        assert!(contains_nick_folded("nick{", "nick{", 1));
        assert!(!contains_nick_folded("hello Alex:", "", 0));
        // multi-byte prefix must not desync boundary byte offsets
        assert!(contains_nick_folded("héllo alex:", "alex", 0));
        assert!(!contains_nick_folded("héllo alexander", "alex", 0));
    }
}
