//! IRCv3 message tags: the `@key=value;key2=value2` block before a
//! message's prefix (`@time=…;msgid=abc :nick!u@h PRIVMSG #chan :hi`).
//! Value escapes: `\:`=`;`, `\s`=space, `\\`=`\`, `\r`, `\n`; unknown escapes
//! drop the backslash, a trailing lone backslash is dropped.

/// The tags attached to one message, in wire order.
///
/// Kept as a flat `Vec` rather than a map: a message carries a handful of
/// tags at most, so a linear scan beats hashing, and wire order is preserved
/// for round-tripping.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tags(Vec<(String, String)>);

impl Tags {
    /// Parse the tag block *without* its leading `@` (i.e. everything up to
    /// the first space of the wire line).
    ///
    /// A tag with no `=` has an empty value, which the specification treats
    /// as indistinguishable from an explicitly empty one. Empty items
    /// (`a;;b`) are skipped rather than producing an unnamed tag.
    pub fn parse(block: &str) -> Self {
        let mut out = Vec::new();
        for item in block.split(';') {
            if item.is_empty() {
                continue;
            }
            let (key, raw) = match item.split_once('=') {
                Some((k, v)) => (k, v),
                None => (item, ""),
            };
            if key.is_empty() {
                continue;
            }
            out.push((key.to_string(), unescape(raw)));
        }
        Self(out)
    }

    /// The value of `key`, if the message carried it. Tag keys are
    /// case-sensitive per the specification.
    pub fn get(&self, key: &str) -> Option<&str> {
        self.0
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.0.iter().map(|(k, v)| (k.as_str(), v.as_str()))
    }

    /// Serialize back to the wire form *without* the leading `@`.
    pub fn to_wire(&self) -> String {
        let mut s = String::new();
        for (i, (k, v)) in self.0.iter().enumerate() {
            if i > 0 {
                s.push(';');
            }
            s.push_str(k);
            if !v.is_empty() {
                s.push('=');
                s.push_str(&escape(v));
            }
        }
        s
    }

    /// Build from key/value pairs (test-only).
    #[cfg(test)]
    pub fn from_pairs<K: Into<String>, V: Into<String>>(pairs: Vec<(K, V)>) -> Self {
        Self(
            pairs
                .into_iter()
                .map(|(k, v)| (k.into(), v.into()))
                .collect(),
        )
    }
}

/// Decode the tag-value escape sequences. Unknown escapes drop the
/// backslash and keep the character, per the specification.
fn unescape(v: &str) -> String {
    if !v.contains('\\') {
        return v.to_string();
    }
    let mut out = String::with_capacity(v.len());
    let mut chars = v.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some(':') => out.push(';'),
            Some('s') => out.push(' '),
            Some('\\') => out.push('\\'),
            Some('r') => out.push('\r'),
            Some('n') => out.push('\n'),
            Some(other) => out.push(other),
            None => {}
        }
    }
    out
}

/// Encode a tag value for the wire.
fn escape(v: &str) -> String {
    let mut out = String::with_capacity(v.len());
    for c in v.chars() {
        match c {
            ';' => out.push_str("\\:"),
            ' ' => out.push_str("\\s"),
            '\\' => out.push_str("\\\\"),
            '\r' => out.push_str("\\r"),
            '\n' => out.push_str("\\n"),
            _ => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_key_value_pairs_in_order() {
        let t = Tags::parse("time=2026-08-30T12:00:00.000Z;msgid=abc");
        assert_eq!(t.len(), 2);
        assert_eq!(t.get("time"), Some("2026-08-30T12:00:00.000Z"));
        assert_eq!(t.get("msgid"), Some("abc"));
        assert_eq!(
            t.iter().map(|(k, _)| k).collect::<Vec<_>>(),
            vec!["time", "msgid"]
        );
    }

    #[test]
    fn a_valueless_tag_has_an_empty_value() {
        let t = Tags::parse("account;time=x");
        assert_eq!(t.get("account"), Some(""));
        assert_eq!(t.get("time"), Some("x"));
    }

    #[test]
    fn client_only_and_vendor_keys_are_kept_verbatim() {
        let t = Tags::parse("+example.com/foo=bar;example.org/baz=qux");
        assert_eq!(t.get("+example.com/foo"), Some("bar"));
        assert_eq!(t.get("example.org/baz"), Some("qux"));
    }

    #[test]
    fn decodes_every_defined_escape() {
        let t = Tags::parse("k=a\\:b\\sc\\\\d\\re\\nf");
        assert_eq!(t.get("k"), Some("a;b c\\d\re\nf"));
    }

    #[test]
    fn an_unknown_escape_keeps_the_character_without_the_backslash() {
        assert_eq!(Tags::parse("k=a\\qb").get("k"), Some("aqb"));
    }

    #[test]
    fn a_trailing_lone_backslash_is_dropped() {
        assert_eq!(Tags::parse("k=abc\\").get("k"), Some("abc"));
    }

    #[test]
    fn empty_and_unnamed_items_are_skipped() {
        let t = Tags::parse("a=1;;=2;b=3");
        assert_eq!(t.len(), 2);
        assert_eq!(t.get("a"), Some("1"));
        assert_eq!(t.get("b"), Some("3"));
    }

    #[test]
    fn round_trips_through_the_wire_form() {
        let original = "time=2026-08-30T12:00:00.000Z;reason=a\\sb\\:c;flag";
        let t = Tags::parse(original);
        assert_eq!(t.to_wire(), original);
        assert_eq!(Tags::parse(&t.to_wire()), t);
    }

    #[test]
    fn escaping_is_the_inverse_of_unescaping() {
        let raw = "semi; space back\\slash \r\n end";
        let t = Tags::from_pairs(vec![("k", raw)]);
        assert_eq!(Tags::parse(&t.to_wire()).get("k"), Some(raw));
    }
}
