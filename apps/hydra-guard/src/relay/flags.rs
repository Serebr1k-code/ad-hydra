//! Streaming fake-flag substitution over relayed bytes.
//!
//! The relay runs the one system flag pattern (from Core's settings) over the
//! bytes it forwards, in the operator-chosen directions. A match is replaced
//! **in place** by a value of the same byte length: ASCII letters become random
//! letters of the same case class, digits become random digits, and every other
//! byte is kept, so a fake still has the shape of a flag for the other side.
//! No real flag value is logged, stored or journaled anywhere.
//!
//! The matcher is streaming with a bounded tail: up to
//! [`TAIL_BYTES`](Self::TAIL_BYTES) trailing bytes are held back per direction,
//! so a match split across two reads is still found, while relayed bytes keep
//! flowing. The tail never grows without bound: an oversized carry is flushed
//! as-is (the possibly-split match stays unreplaced, and the drop is counted),
//! keeping relay state bounded.

use std::sync::atomic::{AtomicU64, Ordering};

/// Hard bounds, mirroring the compile limits used everywhere else in Hydra
/// (`Flags::open`, `compile_pattern` in Core).
pub const MAX_PATTERN_BYTES: usize = 4096;
/// Trailing bytes held back per direction so a split match is still found.
pub const TAIL_BYTES: usize = 512;
/// Absolute carry bound. A match longer than this would pin relayed bytes
/// forever; the carry is flushed unreplaced instead (bounded state).
pub const MAX_CARRY_BYTES: usize = 64 * 1024;

/// Compile the shared flag pattern with the bounded regex builder.
pub fn compile_pattern(pattern: &str) -> Result<regex::bytes::Regex, String> {
    if pattern.is_empty() || pattern.len() > MAX_PATTERN_BYTES {
        return Err(format!(
            "flag pattern must be 1..={MAX_PATTERN_BYTES} bytes"
        ));
    }
    let regex = regex::bytes::RegexBuilder::new(pattern)
        .size_limit(1024 * 1024)
        .dfa_size_limit(1024 * 1024)
        .build()
        .map_err(|error| format!("invalid flag pattern: {error}"))?;
    if regex.is_match(b"") {
        return Err("flag pattern must not match empty input".into());
    }
    Ok(regex)
}

/// Cheap, dependency-free pseudo-random byte stream (splitmix64). Fake flags
/// must be unpredictable enough for a CTF exercise, not cryptographic; no new
/// crate is introduced for that.
struct Rng(AtomicU64);

impl Rng {
    fn new() -> Self {
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0x9E3779B97F4A7C15)
            ^ (std::process::id() as u64).wrapping_mul(0xA0761D6478BD642F);
        Self(AtomicU64::new(seed | 1))
    }

    fn next_u64(&self) -> u64 {
        let mut state = self.0.load(Ordering::Relaxed);
        state = state.wrapping_add(0x9E3779B97F4A7C15);
        self.0.store(state, Ordering::Relaxed);
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D049BB133111EB);
        z ^ (z >> 31)
    }

    fn byte(&self) -> u8 {
        (self.next_u64() >> 24) as u8
    }
}

static RNG: std::sync::LazyLock<Rng> = std::sync::LazyLock::new(Rng::new);

/// Replace one matched range in place with a same-length fake value.
fn replace_range(bytes: &mut [u8]) {
    for byte in bytes.iter_mut() {
        *byte = match *byte {
            b'a'..=b'z' => b'a' + RNG.byte() % 26,
            b'A'..=b'Z' => b'A' + RNG.byte() % 26,
            b'0'..=b'9' => b'0' + RNG.byte() % 10,
            // Every other byte is kept: the fake keeps the flag's shape.
            other => other,
        };
    }
}

/// One streaming substitution session per direction. `feed` returns the bytes
/// that may be forwarded; the retained carry must be fed back in.
pub struct Session {
    regex: regex::bytes::Regex,
    carry: Vec<u8>,
    /// Matches dropped because a carry flush cut a split match short.
    pub flushed_unreplaced: u64,
}

impl Session {
    pub fn new(regex: regex::bytes::Regex) -> Self {
        Self {
            regex,
            carry: Vec::new(),
            flushed_unreplaced: 0,
        }
    }

    /// Feed one read chunk. `eof = true` flushes the carry completely (the
    /// direction is closing). Returns the bytes to forward, in order.
    pub fn feed(&mut self, chunk: &[u8], eof: bool) -> Vec<u8> {
        self.carry.extend_from_slice(chunk);
        let search_limit = if eof {
            self.carry.len()
        } else {
            self.carry.len().saturating_sub(TAIL_BYTES)
        };
        let mut emit_end = search_limit;
        let mut cursor = 0usize;
        // Collect the replacement plan first (owned ranges), then mutate, so
        // the regex borrow never fights the in-place edit.
        let mut plan: Vec<(usize, usize)> = Vec::new();
        while cursor <= self.carry.len() {
            let Some(_m) = self.regex.find_at(&self.carry, cursor) else {
                break;
            };
            let Some(m) = self.regex.find_at(&self.carry, cursor) else {
                break;
            };
            if m.is_empty() {
                cursor = m.end() + 1;
                continue;
            }
            if m.end() > search_limit {
                // The match may continue in a later read: hold everything from
                // its start back. An oversized carry is force-flushed instead
                // (bounded relay state); the split match stays unreplaced.
                if self.carry.len() <= MAX_CARRY_BYTES {
                    emit_end = m.start();
                } else {
                    self.flushed_unreplaced += 1;
                }
                break;
            }
            plan.push((m.start(), m.end()));
            cursor = m.end();
        }
        for (start, end) in plan {
            replace_range(&mut self.carry[start..end]);
        }
        // Split the carry into the emitted prefix (owned) and the retained
        // tail without copying the tail twice.
        let mut retained = self.carry.split_off(emit_end);
        std::mem::swap(&mut retained, &mut self.carry);
        retained
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pattern(pattern: &str) -> regex::bytes::Regex {
        compile_pattern(pattern).unwrap()
    }

    fn fake(result: &[u8]) -> String {
        String::from_utf8_lossy(result).into_owned()
    }

    /// RED: a flag fully contained in one read is replaced with a same-length
    /// fake; every alnum byte of the match is re-randomised in its class, every
    /// other byte of the match is kept, and surrounding bytes are untouched.
    #[test]
    fn a_contained_match_is_replaced_in_place_with_the_same_length() {
        let mut session = Session::new(pattern(r"FLAG-[A-Z0-9]{4}="));
        let input = b"hello FLAG-AB12= world";
        let out = session.feed(input, true).to_vec();
        assert_eq!(out.len(), input.len());
        let text = fake(&out);
        assert!(text.starts_with("hello "), "{text}");
        assert!(text.ends_with(" world"), "{text}");
        let fake_flag = &text[6..16];
        // Same length, same shape; the whole value differs from the real one.
        assert_eq!(fake_flag.len(), 10);
        assert_ne!(fake_flag, "FLAG-AB12=");
        // The literal '-' and '=' bytes of the match are kept in place.
        assert_eq!(&fake_flag[4..5], "-");
        assert!(fake_flag.ends_with('='));
        // The re-randomised bytes stay in their byte classes.
        for (original, faked) in input[11..15].iter().zip(fake_flag[5..9].bytes()) {
            assert_eq!(
                original.is_ascii_alphanumeric(),
                faked.is_ascii_alphanumeric(),
                "{text}"
            );
        }
        assert_eq!(out[15], b'=', "the trailing '=' is kept");
    }

    /// RED: a flag split across two reads is still found via the bounded tail.
    #[test]
    fn a_match_split_across_reads_is_replaced() {
        let mut session = Session::new(pattern(r"FLAG-[A-Z0-9]{4}="));
        let mut out = Vec::new();
        out.extend_from_slice(&session.feed(b"data FLAG-AB", false));
        out.extend_from_slice(&session.feed(b"12=\nnext", true));
        let text = fake(&out);
        assert!(
            !text.contains("FLAG-AB12"),
            "the split real flag must not survive: {text}"
        );
        assert!(text.contains("next"), "{text}");
        assert!(text.starts_with("data "), "{text}");
        assert_eq!(text.len(), "data FLAG-AB12=".len() + "\nnext".len());
    }

    /// RED: the carry stays bounded — a stream with no matches never holds
    /// more than the tail bound back.
    #[test]
    fn the_carry_is_bounded_when_nothing_matches() {
        let mut session = Session::new(pattern(r"FLAG-[A-Z0-9]{4}="));
        let chunk = vec![b'x'; 4096];
        let mut forwarded = 0usize;
        for _ in 0..64 {
            forwarded += session.feed(&chunk, false).len();
        }
        assert_eq!(forwarded + session.carry.len(), 64 * 4096);
        assert!(session.carry.len() <= TAIL_BYTES, "{}", session.carry.len());
    }

    /// RED: letters and digits are re-randomised in their class; punctuation
    /// is kept, and the whole value differs from the real one.
    #[test]
    fn digits_and_letters_change_but_punctuation_is_kept() {
        let mut session = Session::new(pattern(r"[A-Z]{3}-[0-9]{3}"));
        let out = session.feed(b"ABC-123", true).to_vec();
        assert_eq!(out.len(), 7);
        let text = String::from_utf8_lossy(&out).into_owned();
        assert_ne!(text, "ABC-123", "the whole value must be re-randomised");
        assert_eq!(&text[3..4], "-", "the separator is kept");
    }

    /// RED: an over-limit or invalid pattern is a typed compile error, never a
    /// silent pass-through.
    #[test]
    fn invalid_patterns_are_typed_errors() {
        assert!(compile_pattern("").is_err());
        assert!(compile_pattern(&"a".repeat(4097)).is_err());
        assert!(compile_pattern("(").is_err());
        assert!(compile_pattern(".*").is_err(), "empty match is refused");
        assert!(compile_pattern(r"FLAG-[A-Z0-9]{4}=").is_ok());
    }

    /// RED: a match longer than the carry bound cannot pin bytes forever; the
    /// carry is force-flushed and counted.
    #[test]
    fn an_overlong_match_is_flushed_not_pinned() {
        let mut session = Session::new(pattern(r"[A-Z]+"));
        let chunk = vec![b'A'; MAX_CARRY_BYTES + 100];
        let out = session.feed(&chunk, false);
        // Forwarding never stalls: most bytes move immediately.
        assert_eq!(out.len(), MAX_CARRY_BYTES + 100 - TAIL_BYTES);
        assert_eq!(session.flushed_unreplaced, 1);
    }
}
