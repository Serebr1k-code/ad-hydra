//! Finding-6 tests: the service's declared `on_unavailable` policy must reach
//! the packet decision path unchanged.
//!
//! `Allow` (the default, and what the wire's `UNSPECIFIED` decodes to) keeps
//! today's fail-open behaviour exactly; `deny` fails closed where a packet
//! was attributed to a service but its rules could not be evaluated. Paths
//! that cannot attribute a packet to a service (parse failure, scope miss)
//! keep their allow disposition — the policy of an unknown service is unknown.

use super::backend::InlineVerdict;
use super::backend::fake::FakeBackend;
use super::{InlineEngine, InlineEngineConfig, InlineScope};
use crate::flows::Transport;
use hydra_domain::UnavailablePolicy;
use std::net::IpAddr;

fn scope(policy: UnavailablePolicy) -> InlineScope {
    InlineScope {
        service_id: "svc".into(),
        transport: Transport::Tcp,
        local: "10.213.77.1".parse().unwrap(),
        ports: vec![21080],
        on_unavailable: policy,
    }
}

fn engine(policy: UnavailablePolicy) -> (InlineEngine, FakeBackend) {
    let backend = FakeBackend::new();
    let engine = InlineEngine::new(
        Box::new(backend.clone()),
        // No applied rules: the coordinator has no compiled snapshot, which is
        // exactly the unavailable state the policy governs.
        None,
        vec![scope(policy)],
        InlineEngineConfig::from_config(&super::super::super::config::InlineConfig::default()),
    );
    (engine, backend)
}

fn tcp_packet() -> super::queue::QueuedPacket {
    let mut skb = Vec::new();
    // Minimal IPv4 TCP header: 20 + 20 bytes, destination 10.213.77.1:21080.
    skb.extend_from_slice(&[0x45, 0, 0, 52, 0, 0, 0, 0, 64, 6, 0, 0]);
    skb.extend_from_slice(&[10, 213, 77, 9]); // client
    skb.extend_from_slice(&[10, 213, 77, 1]); // local endpoint
    skb.extend_from_slice(&55555u16.to_be_bytes());
    skb.extend_from_slice(&21080u16.to_be_bytes());
    skb.extend_from_slice(&[0, 0, 0, 0]); // seq
    skb.extend_from_slice(&[0, 0, 0, 0]); // ack
    skb.extend_from_slice(&[0x50, 0x02, 200, 0, 0, 0, 0, 0]);
    super::queue::QueuedPacket {
        ticket: 7,
        // Primary (client-to-service) queue; `inline.queue_start` default.
        queue_num: 100,
        skb,
        original_len: 52,
        gso: false,
    }
}

/// `allow` — today's behaviour, pinned: the packet is released and counted.
#[test]
fn allow_policy_fails_open_with_the_unavailable_allow_counter() {
    let (mut engine, backend) = engine(UnavailablePolicy::Allow);
    let verdict = engine.process_packet(tcp_packet());
    assert_eq!(verdict, InlineVerdict::Accept);
    let counters = engine.counters().snapshot();
    assert_eq!(counters["unavailable_allow"], 1);
    assert_eq!(counters["unavailable_deny"], 0);
    assert_eq!(counters["dropped"], 0);
    assert_eq!(
        backend.state.lock().unwrap().verdicts,
        vec![(7, InlineVerdict::Accept)]
    );
}

/// `deny` never silently fails open where a service could be attributed: the
/// packet is refused with its own counter.
#[test]
fn deny_policy_fails_closed_on_the_unavailable_path() {
    let (mut engine, backend) = engine(UnavailablePolicy::Deny);
    let verdict = engine.process_packet(tcp_packet());
    assert_eq!(verdict, InlineVerdict::Drop);
    let counters = engine.counters().snapshot();
    assert_eq!(counters["unavailable_deny"], 1);
    assert_eq!(counters["unavailable_allow"], 0);
    assert_eq!(counters["dropped"], 1);
    assert_eq!(
        backend.state.lock().unwrap().verdicts,
        vec![(7, InlineVerdict::Drop)]
    );
}

/// The scope selector built from a validated plan carries the policy through.
#[test]
fn the_plan_policy_reaches_the_inline_scope() {
    use crate::config::scope::ScopeService;
    use hydra_domain::InspectionMode;
    let plan = vec![ScopeService {
        service_id: "svc".into(),
        transport: Transport::Tcp,
        interface: "lab0".into(),
        local_address: IpAddr::V4("10.213.77.1".parse().unwrap()),
        ports: vec![21080],
        inspection_mode: InspectionMode::Inline,
        on_unavailable: UnavailablePolicy::Deny,
        decoder: None,
        relay: None,
    }];
    let scopes = InlineScope::from_plan(&plan);
    assert_eq!(scopes[0].on_unavailable, UnavailablePolicy::Deny);
}
