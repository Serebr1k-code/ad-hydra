//! UTF-8 text decoding (`utf8` profile).
//!
//! The terminal transcript needs `utf8.spans` (a list of string or bytes
//! items) and/or `utf8.text`. Because userspace only ever sees the captured
//! prefix of each packet, a span list is only ever built from contiguous
//! observed bytes; a multi-byte character split at a packet boundary is
//! carried across observations in the bounded (≤ 3 byte) session tail so the
//! character is never mangled into a bytes span, and it is dropped on any
//! gap.

use super::{Decoded, Outcome};
use crate::flows::MessageEvent;
use hydra_domain::FieldValue;
use std::collections::BTreeMap;

/// Most spans one feed may emit; more input produces `fields_truncated`.
const SPANS_MAX: usize = 64;

/// Bounded cross-observation tail: at most three bytes of a split multi-byte
/// UTF-8 sequence.
#[derive(Default)]
pub struct Utf8Session {
    pending: Vec<u8>,
}

pub fn feed(message: &MessageEvent, session: &mut Utf8Session) -> Option<Outcome> {
    let bytes: &[u8] = &message.payload;
    if bytes.is_empty() && session.pending.is_empty() {
        return None;
    }
    // Carry a bounded tail from the previous observation; a longer pending
    // tail is impossible (UTF-8 sequences are ≤ 4 bytes) but is bounded
    // defensively and reset rather than grown.
    let mut input = std::mem::take(&mut session.pending);
    if input.len() > 3 {
        input.clear();
    }
    input.extend_from_slice(bytes);
    // Only a trailing incomplete multi-byte sequence pends; invalid bytes in
    // the middle are decoded as bytes spans below, never dropped.
    let (complete, tail) = match std::str::from_utf8(&input) {
        Ok(_) => (&input[..], &input[input.len()..]),
        Err(error) if error.error_len().is_none() => {
            // Truncated (possibly valid) sequence at the end.
            let valid = error.valid_up_to();
            (&input[..valid], &input[valid..])
        }
        Err(_) => (&input[..], &input[input.len()..]),
    };
    if tail.len() <= 3 && !tail.is_empty() {
        session.pending = tail.to_vec();
    }
    if complete.is_empty() {
        return None;
    }
    let mut spans: Vec<FieldValue> = Vec::new();
    let mut fields = BTreeMap::new();
    let mut truncated = false;
    let flush_string = |run: &[u8], spans: &mut Vec<FieldValue>, truncated: &mut bool| {
        if run.is_empty() {
            return;
        }
        if spans.len() >= SPANS_MAX {
            *truncated = true;
            return;
        }
        // The run came from a valid UTF-8 chunk by construction.
        spans.push(FieldValue::String(
            std::str::from_utf8(run).unwrap_or("").to_string(),
        ));
    };
    // Walk valid runs separated by invalid bytes; every invalid byte becomes a
    // bytes span item so the terminal can render it as hex instead of a lossy
    // guess.
    let text = std::str::from_utf8(complete).ok();
    match text {
        Some(text) => {
            spans.push(FieldValue::String(text.to_string()));
            fields.insert("utf8.text".into(), FieldValue::String(text.to_string()));
        }
        None => {
            let mut i = 0usize;
            while i < complete.len() {
                match std::str::from_utf8(&complete[i..]) {
                    Ok(_) => {
                        flush_string(&complete[i..], &mut spans, &mut truncated);
                        break;
                    }
                    Err(error) => {
                        let good = error.valid_up_to();
                        flush_string(&complete[i..i + good], &mut spans, &mut truncated);
                        let bad_len = error.error_len().unwrap_or(complete.len() - i - good);
                        let bad = &complete[i + good..(i + good + bad_len).min(complete.len())];
                        if spans.len() >= SPANS_MAX {
                            truncated = true;
                        } else {
                            spans.push(FieldValue::Bytes(bad.to_vec()));
                        }
                        i += good + bad.len();
                    }
                }
            }
        }
    }
    if spans.is_empty() {
        return None;
    }
    fields.insert("utf8.spans".into(), FieldValue::List(spans));
    Some(Outcome::simple(Decoded {
        protocol_id: "utf8".into(),
        message_type: "text".into(),
        headers: Vec::new(),
        fields,
        fields_truncated: truncated,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flows::{Coverage, Direction, FlowKey, MessageState, Transport};
    use std::sync::Arc;

    fn message(bytes: &[u8]) -> MessageEvent {
        MessageEvent {
            flow_id: "f1".into(),
            message_id: "m1".into(),
            service_id: "svc".into(),
            key: FlowKey {
                ifindex: 2,
                transport: Transport::Tcp,
                local: "10.0.0.1:80".parse().unwrap(),
                remote: "10.0.0.2:4000".parse().unwrap(),
            },
            generation: 1,
            direction: Direction::ClientToServer,
            ordinal: 0,
            payload: Arc::from(bytes),
            payload_len: bytes.len() as u32,
            truncated_bytes: 0,
            coverage: Coverage::CompleteForScope,
            state: MessageState::Partial,
            reason: "test",
            occurred_at_ns: 0,
        }
    }

    /// RED: valid text produces both `utf8.text` and the spans list the
    /// terminal reads.
    #[test]
    fn valid_text_produces_text_and_spans() {
        let mut session = Utf8Session::default();
        let outcome = feed(&message("héllo".as_bytes()), &mut session).unwrap();
        let decoded = outcome.decoded;
        assert_eq!(decoded.protocol_id, "utf8");
        assert_eq!(
            decoded.fields.get("utf8.text"),
            Some(&FieldValue::String("héllo".into()))
        );
        assert_eq!(
            decoded.fields.get("utf8.spans"),
            Some(&FieldValue::List(vec![FieldValue::String("héllo".into())]))
        );
        assert!(!decoded.fields_truncated);
    }

    /// RED: invalid bytes become bytes span items (terminal renders hex), and
    /// text spans are not mangled by a lossy conversion.
    #[test]
    fn invalid_bytes_become_bytes_spans() {
        let mut session = Utf8Session::default();
        let outcome = feed(&message(b"ok\xffbad"), &mut session).unwrap();
        assert_eq!(
            outcome.decoded.fields.get("utf8.spans"),
            Some(&FieldValue::List(vec![
                FieldValue::String("ok".into()),
                FieldValue::Bytes(vec![0xff]),
                FieldValue::String("bad".into()),
            ]))
        );
        assert!(!outcome.decoded.fields.contains_key("utf8.text"));
    }

    /// RED: a multi-byte character split across observations is carried in the
    /// bounded tail, never mangled.
    #[test]
    fn split_multi_byte_characters_carry_across_feeds() {
        let bytes = "é".as_bytes(); // 0xc3 0xa9
        let mut session = Utf8Session::default();
        let first = feed(&message(&bytes[..1]), &mut session);
        assert!(first.is_none(), "incomplete sequence pends");
        let second = feed(&message(&bytes[1..]), &mut session).unwrap();
        assert_eq!(
            second.decoded.fields.get("utf8.text"),
            Some(&FieldValue::String("é".into()))
        );
        assert!(session.pending.is_empty());
    }
}
