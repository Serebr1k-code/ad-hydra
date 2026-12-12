//! End-to-end decoder runtime tests: spec lookup, gap/reset semantics and
//! session bounds, on real flow-table events.

use super::*;
use crate::flows::{Coverage, Direction, FlowKey, MessageState, Transport};
use std::sync::Arc;

fn message(
    flow: &str,
    service: &str,
    direction: Direction,
    bytes: &[u8],
    coverage: Coverage,
) -> MessageEvent {
    MessageEvent {
        flow_id: flow.into(),
        message_id: format!("m-{}", bytes.len()),
        service_id: service.into(),
        key: FlowKey {
            ifindex: 2,
            transport: Transport::Tcp,
            local: "10.0.0.1:80".parse().unwrap(),
            remote: "10.0.0.2:4000".parse().unwrap(),
        },
        generation: 1,
        direction,
        ordinal: 0,
        payload: Arc::from(bytes),
        payload_len: bytes.len() as u32,
        truncated_bytes: 0,
        coverage,
        state: MessageState::Partial,
        reason: "test",
        occurred_at_ns: 0,
    }
}

fn delimiter_spec() -> DecoderSpec {
    DecoderSpec {
        id: "delimiter".into(),
        framing: Some(hydra_domain::FramingProfile {
            framing: hydra_domain::Framing::Delimiter {
                delimiter: b"\r\n".to_vec(),
            },
            max_frame: 16,
        }),
    }
}

fn with_specs(runtime: &mut DecoderRuntime, specs: Vec<(String, DecoderSpec)>) {
    runtime.set_specs(specs.into_iter().collect());
}

/// RED (task 12): utf8 over UDP never carries parser state across datagrams —
/// a trailing partial sequence is dropped, not joined with the next datagram.
#[test]
fn utf8_over_udp_resets_per_datagram() {
    let mut runtime = DecoderRuntime::default();
    with_specs(
        &mut runtime,
        vec![(
            "svc".into(),
            DecoderSpec {
                id: "utf8".into(),
                framing: None,
            },
        )],
    );
    let mut first = message(
        "flow-1",
        "svc",
        Direction::ClientToServer,
        b"ok \xF0\x9F\x98",
        Coverage::CompleteForScope,
    );
    first.key.transport = Transport::Udp;
    // The datagram's valid prefix ("ok ") decodes; the partial emoji tail is
    // dropped with the datagram, never pended for the next one.
    let first_decoded = runtime.feed(&first).expect("valid prefix decodes");
    assert!(
        first_decoded.fields.contains_key("utf8.text"),
        "{first_decoded:?}"
    );
    let mut second = message(
        "flow-1",
        "svc",
        Direction::ClientToServer,
        b"\x80 hi",
        Coverage::CompleteForScope,
    );
    second.key.transport = Transport::Udp;
    // The continuation byte is decoded as a bytes span (not silently joined
    // with the previous datagram into a character that never arrived).
    let decoded = runtime.feed(&second).expect("datagram decodes on its own");
    assert!(decoded.fields.contains_key("utf8.spans"), "{decoded:?}");
    assert!(runtime.sessions.is_empty(), "no state survives a datagram");
}

/// RED: a raw (or missing) service decodes nothing — byte-for-byte the
/// previous behaviour.
#[test]
fn raw_and_unknown_services_passthrough() {
    let mut runtime = DecoderRuntime::default();
    with_specs(&mut runtime, vec![]);
    assert!(
        runtime
            .feed(&message(
                "f",
                "svc",
                Direction::ClientToServer,
                b"hello\r\n",
                Coverage::CompleteForScope
            ))
            .is_none()
    );
    with_specs(
        &mut runtime,
        vec![(
            "svc".into(),
            DecoderSpec {
                id: "raw".into(),
                framing: None,
            },
        )],
    );
    assert!(
        runtime
            .feed(&message(
                "f",
                "svc",
                Direction::ClientToServer,
                b"hello\r\n",
                Coverage::CompleteForScope
            ))
            .is_none()
    );
    assert_eq!(runtime.stats().passthrough, 2);
}

/// RED: utf8 produces the fields the terminal reads (`utf8.spans` list with
/// string items, `utf8.text`).
#[test]
fn utf8_service_produces_terminal_fields() {
    let mut runtime = DecoderRuntime::default();
    with_specs(
        &mut runtime,
        vec![(
            "svc".into(),
            DecoderSpec {
                id: "utf8".into(),
                framing: None,
            },
        )],
    );
    let decoded = runtime
        .feed(&message(
            "f",
            "svc",
            Direction::ClientToServer,
            "héllo".as_bytes(),
            Coverage::CompleteForScope,
        ))
        .unwrap();
    assert_eq!(decoded.protocol_id, "utf8");
    assert_eq!(
        decoded.fields.get("utf8.spans"),
        Some(&FieldValue::List(vec![FieldValue::String("héllo".into())]))
    );
    assert_eq!(
        decoded.fields.get("utf8.text"),
        Some(&FieldValue::String("héllo".into()))
    );
}

/// RED (brief `framing_split_gap_and_oversize`): frames split across
/// observations complete on the later observation; a coverage gap resets both
/// directions and nothing ever matches across the hole.
#[test]
fn framing_splits_across_feeds_and_resets_on_gaps() {
    let mut runtime = DecoderRuntime::default();
    with_specs(&mut runtime, vec![("svc".into(), delimiter_spec())]);
    // First half of a frame on one flow/direction.
    assert!(
        runtime
            .feed(&message(
                "f",
                "svc",
                Direction::ClientToServer,
                b"abc\r",
                Coverage::CompleteForScope
            ))
            .is_none()
    );
    // The completing observation emits the frame.
    let decoded = runtime
        .feed(&message(
            "f",
            "svc",
            Direction::ClientToServer,
            b"\n",
            Coverage::CompleteForScope,
        ))
        .unwrap();
    assert_eq!(decoded.protocol_id, "delimiter");
    // The other direction is isolated: it never sees the pending bytes.
    assert!(
        runtime
            .feed(&message(
                "f",
                "svc",
                Direction::ServerToClient,
                b"\n",
                Coverage::CompleteForScope
            ))
            .is_none()
    );
    // A coverage gap resets the pending state: nothing completes across it.
    assert!(
        runtime
            .feed(&message(
                "f",
                "svc",
                Direction::ClientToServer,
                b"xy\r",
                Coverage::CompleteForScope
            ))
            .is_none()
    );
    let after_gap = runtime.feed(&message(
        "f",
        "svc",
        Direction::ClientToServer,
        b"z",
        Coverage::Gap,
    ));
    assert!(
        after_gap.is_none(),
        "the gap observation itself decodes nothing"
    );
    // The pending "xy\r" was discarded with the reset; feeding a lone "\n"
    // produces nothing.
    assert!(
        runtime
            .feed(&message(
                "f",
                "svc",
                Direction::ClientToServer,
                b"\n",
                Coverage::CompleteForScope
            ))
            .is_none()
    );
}

/// RED: opaque observations are never fed, and a flow close resets every
/// session so a reused flow id starts clean.
#[test]
fn opaque_skips_and_flow_reset_clears_state() {
    let mut runtime = DecoderRuntime::default();
    with_specs(&mut runtime, vec![("svc".into(), delimiter_spec())]);
    assert!(
        runtime
            .feed(&message(
                "f",
                "svc",
                Direction::ClientToServer,
                b"abc\r",
                Coverage::CompleteForScope
            ))
            .is_none()
    );
    // Opaque: skipped, and the pending bytes are dropped with the reset.
    assert!(
        runtime
            .feed(&message(
                "f",
                "svc",
                Direction::ClientToServer,
                b"opaque",
                Coverage::Opaque
            ))
            .is_none()
    );
    assert!(
        runtime
            .feed(&message(
                "f",
                "svc",
                Direction::ClientToServer,
                b"\n",
                Coverage::CompleteForScope
            ))
            .is_none()
    );
    // Pending again, then a flow reset clears it.
    assert!(
        runtime
            .feed(&message(
                "f",
                "svc",
                Direction::ClientToServer,
                b"abc\r",
                Coverage::CompleteForScope
            ))
            .is_none()
    );
    runtime.reset_flow("f");
    assert!(
        runtime
            .feed(&message(
                "f",
                "svc",
                Direction::ClientToServer,
                b"\n",
                Coverage::CompleteForScope
            ))
            .is_none()
    );
}

/// RED: the session table is bounded; a new session beyond the cap is dropped
/// and counted instead of growing memory.
#[test]
fn session_table_is_bounded() {
    let mut runtime = DecoderRuntime::default();
    with_specs(&mut runtime, vec![("svc".into(), delimiter_spec())]);
    // Fill every session slot with incomplete pending state.
    for i in 0..MAX_SESSIONS {
        let result = runtime.feed(&message(
            &format!("flow-{i}"),
            "svc",
            Direction::ClientToServer,
            b"pending",
            Coverage::CompleteForScope,
        ));
        assert!(result.is_none(), "an incomplete feed decodes nothing");
    }
    let before = runtime.stats().session_capacity_drops;
    let dropped = runtime.feed(&message(
        "flow-overflow",
        "svc",
        Direction::ClientToServer,
        b"pending",
        Coverage::CompleteForScope,
    ));
    assert!(dropped.is_none());
    assert_eq!(
        runtime.stats().session_capacity_drops,
        before + 1,
        "the drop is counted explicitly"
    );
}
