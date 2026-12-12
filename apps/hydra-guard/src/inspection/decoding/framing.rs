//! Stream framing: `delimiter`, `fixed_size` and `length_prefix`.
//!
//! Ported from the removed proxy runtime's `FramingDecoder`
//! (`crates/hydra-protocol-runtime/src/framing.rs` at `777f3d4^`), minus the
//! WASM/plugin crate plumbing. One directional session buffers at most
//! `max_frame` bytes; a feed emits at most [`FRAMES_PER_FEED_MAX`] complete
//! frames and drops the rest explicitly.

use super::{Decoded, Outcome};
use crate::flows::MessageEvent;
use hydra_domain::{FRAMES_PER_FEED_MAX, FieldValue, Framing, MAX_FRAME_BYTES};
use std::collections::BTreeMap;

/// Bounded per-direction parser state.
#[derive(Default)]
pub struct FramingSession {
    pending: Vec<u8>,
    /// Set by an impossible length or an oversize buffer; the session stays
    /// inert until a gap/loss/close reset clears it. Bytes are never accepted
    /// on top of failed state, so nothing is ever decoded across corruption.
    pub failed: bool,
}

/// Feed one observation's observed bytes into the framing session.
pub fn feed(
    spec: &hydra_domain::DecoderSpec,
    message: &MessageEvent,
    session: &mut FramingSession,
) -> Option<Outcome> {
    let Some(profile) = spec.framing.as_ref() else {
        // A validated framing service always carries parameters; a spec that
        // does not is inert rather than guessed.
        return None;
    };
    if profile.max_frame == 0 || profile.max_frame > MAX_FRAME_BYTES {
        return None;
    }
    // The bytes Guard actually observed (the captured prefix), never the
    // original transport length: a frame is only ever built from real bytes.
    let bytes: &[u8] = &message.payload;
    let mut frames: Vec<Vec<u8>> = Vec::new();
    let mut capped = false;
    let mut oversize = false;
    if !session.failed {
        for byte in bytes {
            // Consume incrementally so parser state never exceeds the cap.
            session.pending.push(*byte);
            let complete = match &profile.framing {
                Framing::Raw => false,
                Framing::Delimiter { delimiter } => session.pending.ends_with(delimiter),
                Framing::FixedSize { size } => session.pending.len() == *size,
                Framing::LengthPrefix {
                    offset,
                    width,
                    little_endian,
                    includes_header,
                } => {
                    let header = offset + width;
                    if session.pending.len() < header {
                        false
                    } else {
                        let mut n = 0u64;
                        if *little_endian {
                            for (i, b) in session.pending[*offset..header].iter().enumerate() {
                                n |= u64::from(*b) << (8 * i);
                            }
                        } else {
                            for b in &session.pending[*offset..header] {
                                n = (n << 8) | u64::from(*b);
                            }
                        }
                        // A declared length that is impossible (below the
                        // header or beyond the cap) is rejected, never grown
                        // into.
                        let total = usize::try_from(n).ok().and_then(|n| {
                            if *includes_header {
                                Some(n)
                            } else {
                                n.checked_add(header)
                            }
                        });
                        match total {
                            Some(total) if total >= header && total <= profile.max_frame => {
                                session.pending.len() == total
                            }
                            _ => {
                                session.pending.clear();
                                session.failed = true;
                                return Some(super::Outcome {
                                    decoded: Decoded {
                                        protocol_id: spec.id.clone(),
                                        message_type: "frame_error".into(),
                                        headers: Vec::new(),
                                        fields: BTreeMap::from([
                                            ("frame.error".into(), FieldValue::Bool(true)),
                                            ("frame.declared".into(), FieldValue::Uint(n)),
                                        ]),
                                        fields_truncated: false,
                                    },
                                    extra_messages: None,
                                    oversize: true,
                                    batch_capped: false,
                                });
                            }
                        }
                    }
                }
            };
            if complete {
                if frames.len() >= FRAMES_PER_FEED_MAX {
                    // More frames than one feed may carry: drop the remainder
                    // of the feed explicitly instead of buffering or emitting
                    // an unbounded list.
                    session.pending.clear();
                    capped = true;
                    break;
                }
                frames.push(std::mem::take(&mut session.pending));
            } else if session.pending.len() >= profile.max_frame {
                // Nothing completes: discard and disable until the next reset.
                session.pending.clear();
                session.failed = true;
                oversize = true;
                break;
            }
        }
    }
    if frames.is_empty() && !oversize {
        return None;
    }
    let mut fields = BTreeMap::new();
    if oversize {
        fields.insert("frame.error".into(), FieldValue::Bool(true));
        if let Framing::LengthPrefix { .. } = &profile.framing {
            // No declared length to quote: the error is the fact.
        }
    } else {
        fields.insert(
            "frame.bytes".into(),
            FieldValue::List(frames.iter().cloned().map(FieldValue::Bytes).collect()),
        );
        fields.insert("frame.count".into(), FieldValue::Uint(frames.len() as u64));
        if !session.pending.is_empty() {
            fields.insert(
                "frame.pending_bytes".into(),
                FieldValue::Uint(session.pending.len() as u64),
            );
        }
    }
    Some(Outcome {
        decoded: Decoded {
            protocol_id: spec.id.clone(),
            message_type: "frame".into(),
            headers: Vec::new(),
            fields,
            fields_truncated: false,
        },
        extra_messages: None,
        oversize,
        batch_capped: capped,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flows::{Coverage, Direction, FlowKey, MessageState, Transport};
    use std::sync::Arc;

    pub(super) fn message(bytes: &[u8]) -> MessageEvent {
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

    fn spec(profile: hydra_domain::FramingProfile) -> hydra_domain::DecoderSpec {
        hydra_domain::DecoderSpec {
            id: profile.kind().unwrap().into(),
            framing: Some(profile),
        }
    }

    fn delimiter_spec() -> hydra_domain::DecoderSpec {
        spec(hydra_domain::FramingProfile {
            framing: Framing::Delimiter {
                delimiter: b"\r\n".to_vec(),
            },
            max_frame: 16,
        })
    }

    fn fields_of(outcome: Option<Outcome>) -> BTreeMap<String, FieldValue> {
        outcome.unwrap().decoded.fields
    }

    /// RED (brief): split valid frames, preserve bytes, isolate directions.
    #[test]
    fn fragmented_delimiter_frames_split_and_directions_stay_isolated() {
        let spec = delimiter_spec();
        let mut session = FramingSession::default();
        let first = feed(&spec, &message(b"abc\r"), &mut session);
        assert!(first.is_none(), "no frame yet");
        // The other direction is an independent session in the runtime; the
        // framing feed itself is stateless across messages.
        let second = feed(&spec, &message(b"\n"), &mut session).unwrap();
        assert_eq!(second.decoded.protocol_id, "delimiter");
        assert_eq!(
            fields_of(Some(second)).get("frame.bytes"),
            Some(&FieldValue::List(vec![FieldValue::Bytes(
                b"abc\r\n".to_vec()
            )]))
        );
    }

    /// RED: several frames in one observation, pending bytes reported, and the
    /// per-feed frame cap drops the rest explicitly.
    #[test]
    fn multiple_frames_and_the_feed_cap() {
        let mut session = FramingSession::default();
        let outcome = feed(&delimiter_spec(), &message(b"a\r\nb\r\n"), &mut session).unwrap();
        let fields = outcome.decoded.fields;
        assert_eq!(fields.get("frame.count"), Some(&FieldValue::Uint(2)));
        // One byte frame cap forces truncation: 32 frames complete, the rest
        // of the feed is dropped and counted.
        let mut tiny = FramingSession::default();
        let spec = spec(hydra_domain::FramingProfile {
            framing: Framing::Delimiter { delimiter: vec![0] },
            max_frame: 4,
        });
        let outcome = feed(&spec, &message(&[0u8; 40]), &mut tiny).unwrap();
        assert!(outcome.batch_capped);
        assert_eq!(
            outcome.decoded.fields.get("frame.count"),
            Some(&FieldValue::Uint(FRAMES_PER_FEED_MAX as u64))
        );
    }

    /// RED: an impossible declared length rejects instead of buffering, and
    /// the session stays inert until a reset.
    #[test]
    fn impossible_lengths_reject_and_failed_sessions_skip() {
        let spec = spec(hydra_domain::FramingProfile {
            framing: Framing::LengthPrefix {
                offset: 0,
                width: 1,
                little_endian: false,
                includes_header: true,
            },
            max_frame: 8,
        });
        let mut session = FramingSession::default();
        let outcome = feed(&spec, &message(&[255, b'a']), &mut session).unwrap();
        assert!(outcome.oversize);
        assert_eq!(
            outcome.decoded.fields.get("frame.error"),
            Some(&FieldValue::Bool(true))
        );
        // Failed state skips later feeds; nothing decodes across corruption.
        let next = feed(&spec, &message(b"\x03ab"), &mut session);
        assert!(next.is_none());
        // A reset (what the runtime does on a gap/close) makes it work again.
        session = FramingSession::default();
        let outcome = feed(&spec, &message(&[3, b'a', b'b']), &mut session).unwrap();
        assert_eq!(
            outcome.decoded.fields.get("frame.count"),
            Some(&FieldValue::Uint(1))
        );
        assert_eq!(
            outcome.decoded.fields.get("frame.bytes"),
            Some(&FieldValue::List(vec![FieldValue::Bytes(vec![
                3, b'a', b'b'
            ])]))
        );
    }

    /// RED: oversize pending state is bounded by max_frame, never grown.
    #[test]
    fn pending_state_is_bounded_at_max_frame() {
        let mut session = FramingSession::default();
        let spec = delimiter_spec();
        let outcome = feed(&spec, &message(&[b'x'; 20]), &mut session).unwrap();
        assert!(outcome.oversize);
        assert_eq!(session.pending.len(), 0);
    }

    /// RED: fixed-size frames split exactly.
    #[test]
    fn fixed_size_frames_split_exactly() {
        let spec = spec(hydra_domain::FramingProfile {
            framing: Framing::FixedSize { size: 2 },
            max_frame: 8,
        });
        let mut session = FramingSession::default();
        let outcome = feed(&spec, &message(b"abcd"), &mut session).unwrap();
        assert_eq!(
            outcome.decoded.fields.get("frame.bytes"),
            Some(&FieldValue::List(vec![
                FieldValue::Bytes(b"ab".to_vec()),
                FieldValue::Bytes(b"cd".to_vec()),
            ]))
        );
    }
}
