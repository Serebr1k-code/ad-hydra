//! One immutable Shift-And table. Mask `b` has bit `i` set iff byte `b`
//! is accepted at position `i`; the final word selects the accepting bit.
/// Value of the kernel LITERAL map, keyed by scope words.
pub type Masks = [u32; 257];

/// Transpose fixed-width byte sets into the same table as exact literals.
/// Only userspace builds tables. The packet loop never parses expressions.
#[must_use]
pub fn compile_sets(positions: &[[u64; 4]]) -> Option<Masks> {
    if !(1..=32).contains(&positions.len()) {
        return None;
    }
    let mut masks = [0; 257];
    for (i, set) in positions.iter().enumerate() {
        for (byte, mask) in masks[..256].iter_mut().enumerate() {
            if set[byte / 64] & (1 << (byte % 64)) != 0 {
                *mask |= 1 << i;
            }
        }
    }
    masks[256] = 1 << (positions.len() - 1);
    Some(masks)
}

/// Compile an exact nonempty byte pattern in userspace.
#[must_use]
pub fn compile(pattern: &[u8]) -> Option<Masks> {
    if !(1..=32).contains(&pattern.len()) {
        return None;
    }
    let mut masks = [0; 257];
    for (i, &byte) in pattern.iter().enumerate() {
        masks[usize::from(byte)] |= 1 << i;
    }
    masks[256] = 1 << (pattern.len() - 1);
    Some(masks)
}

/// A positive requires every byte. Beyond this fixed work budget the
/// ordinary packet engine still evaluates the complete rule.
#[inline(always)]
#[must_use]
pub fn matches(masks: &Masks, payload: &[u8]) -> bool {
    let mut state = 0u32;
    let mut i = 0;
    while i < 256 && i < payload.len() {
        state = ((state << 1) | 1) & masks[usize::from(payload[i])];
        if state & masks[256] != 0 {
            return true;
        }
        i += 1;
    }
    false
}
