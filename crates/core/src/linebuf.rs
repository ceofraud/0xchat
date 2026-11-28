//! Line buffering shared by the line-oriented sockets: the IRC connection
//! and DCC chat.

/// A line still without its newline once the buffer passes this is dropped,
/// so a peer that never sends one can't grow the buffer forever.
pub(crate) const LINE_BUF_MAX: usize = 8192;

/// Append `data`, just read from the socket, to the line buffer `buf`.
///
/// Past [`LINE_BUF_MAX`] with no newline, the partial line is cleared and
/// `discarding` set, so the rest of that same line — still arriving — is
/// dropped up to its newline too, instead of being read as a line of its
/// own.
pub(crate) fn push_capped(buf: &mut Vec<u8>, discarding: &mut bool, mut data: &[u8]) {
    if *discarding {
        let Some(newline) = data.iter().position(|&b| b == b'\n') else {
            return;
        };
        data = &data[newline + 1..];
        *discarding = false;
    }
    buf.extend_from_slice(data);
    if buf.len() > LINE_BUF_MAX && !buf.contains(&b'\n') {
        buf.clear();
        *discarding = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_oversized_line_is_dropped_whole() {
        let mut buf = Vec::new();
        let mut discarding = false;
        push_capped(&mut buf, &mut discarding, &[b'x'; LINE_BUF_MAX + 1]);
        assert!(buf.is_empty());
        // the tail of the same line, then a real one
        push_capped(&mut buf, &mut discarding, b"tail of the long line");
        assert!(buf.is_empty());
        push_capped(&mut buf, &mut discarding, b"still long\r\nPING :x\r\n");
        assert_eq!(buf, b"PING :x\r\n");
        assert!(!discarding);
    }

    #[test]
    fn ordinary_lines_pass_through() {
        let mut buf = Vec::new();
        let mut discarding = false;
        push_capped(&mut buf, &mut discarding, b"PING :a\r\nPRIV");
        push_capped(&mut buf, &mut discarding, b"MSG #c :hi\r\n");
        assert_eq!(buf, b"PING :a\r\nPRIVMSG #c :hi\r\n");
    }
}
