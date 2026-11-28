//! Channel moderation-power gating: who may op/voice/kick/ban whom, given
//! the network's status-prefix table.

/// One of the moderation items in the user context menu. Whether it is
/// enabled depends on our own status in the channel and the target's status.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ModItem {
    Op,
    Deop,
    Voice,
    Devoice,
    Kick,
    Ban,
    Unban,
}

/// The rank of a status mode in `prefixes` order (0 = highest, owner), or
/// `None` if it isn't a status mode on this network (e.g. no halfop).
fn mode_rank(prefixes: &[(char, char)], mode: char) -> Option<usize> {
    prefixes.iter().position(|&(m, _)| m == mode)
}

/// The highest status rank held among `modes`, or `None` if none of them
/// are status modes on this network.
fn best_rank(prefixes: &[(char, char)], modes: &[char]) -> Option<usize> {
    modes.iter().filter_map(|&m| mode_rank(prefixes, m)).min()
}

/// Whether `modes` hold any status at or above `mode`'s rank (so op is
/// also true for admins/owners, who outrank it).
fn holds_at_least(prefixes: &[(char, char)], modes: &[char], mode: char) -> bool {
    let Some(target) = mode_rank(prefixes, mode) else {
        return false;
    };
    best_rank(prefixes, modes).is_some_and(|b| b <= target)
}

/// The moderation powers a member holding `my_modes` has in a channel whose
/// status modes are `prefixes`: `(can_op, can_kick_or_voice)`. Ops (and
/// above) may op/deop, voice/devoice, kick, ban and unban; half-ops may
/// voice/devoice and kick but not op or ban; everyone else has none.
pub fn moderation_powers(prefixes: &[(char, char)], my_modes: &[char]) -> (bool, bool) {
    // half-ops voice/devoice and kick, but only where the network has
    // halfops at all — without 'h', holds_at_least(.., 'h') is false even
    // for ops, so ops must get voice/kick from the op check itself
    let can_op = holds_at_least(prefixes, my_modes, 'o');
    let can_half = holds_at_least(prefixes, my_modes, 'h');
    (can_op, can_op || can_half)
}

/// Whether the moderation menu item should be enabled for the right-clicked
/// target, given our own held modes, the target's held modes, and the
/// channel's prefix table. Op/Deop and Voice/Devoice also follow the
/// target's current status (you can't op someone who is already op).
pub fn moderation_item_enabled(
    item: ModItem,
    prefixes: &[(char, char)],
    my_modes: &[char],
    target_modes: &[char],
) -> bool {
    let (can_op, can_kick_or_voice) = moderation_powers(prefixes, my_modes);
    match item {
        ModItem::Op => can_op && !holds_at_least(prefixes, target_modes, 'o'),
        ModItem::Deop => can_op && holds_at_least(prefixes, target_modes, 'o'),
        ModItem::Ban | ModItem::Unban => can_op,
        ModItem::Voice => can_kick_or_voice && !holds_at_least(prefixes, target_modes, 'v'),
        ModItem::Devoice => can_kick_or_voice && holds_at_least(prefixes, target_modes, 'v'),
        ModItem::Kick => can_kick_or_voice,
    }
}
