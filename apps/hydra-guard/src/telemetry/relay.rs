//! Relay observation hand-off to the telemetry pipeline.
//!
//! The relay never blocks on Core, SQLite, the spool or telemetry: it hands
//! **bounded copies** of the bytes it forwards to the same [`CapturePipeline`]
//! the kernel capture path uses, at most `preview_cap` bytes per read, and
//! continues immediately. Dropped telemetry is counted by the pipeline's own
//! loss counters and never awaited. With capture disabled (`pipeline = None`)
//! the relay still forwards; only the Streams view is absent.

use crate::flows::{
    ClosedEvent, Coverage, Direction, FlowEvent, FlowKey, MessageEvent, MessageState, OpenedEvent,
    Transport,
};
use crate::state::ids::DeterministicIdentity;
use crate::telemetry::CapturePipeline;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

/// One relay flow's telemetry session (ids, ordinals, byte counters).
///
/// Cheaply cloneable: both directional pumps of one relay connection share the
/// same flow, so ids and byte counters stay consistent.
#[derive(Clone)]
pub struct RelayFlow {
    inner: Arc<Inner>,
}

struct Inner {
    service_id: String,
    key: FlowKey,
    flow_id: String,
    ordinals: [AtomicU32; 2],
    bytes_client_to_server: AtomicU64,
    bytes_server_to_client: AtomicU64,
}

impl RelayFlow {
    pub fn new(
        identity: Option<&DeterministicIdentity>,
        service_id: &str,
        transport: Transport,
        listen: std::net::SocketAddr,
        remote: std::net::SocketAddr,
    ) -> Self {
        // The key mirrors the capture convention: `local` is the service
        // endpoint (listen address + service port), `remote` the client.
        let key = FlowKey {
            // Relay listeners are plain sockets, not kernel hooks: there is no
            // interface index. 0 is the documented relay sentinel.
            ifindex: 0,
            transport,
            local: listen,
            remote,
        };
        let flow_id = identity
            .map(|identity| identity.source().flow_id(&key, 0))
            .unwrap_or_default();
        Self {
            inner: Arc::new(Inner {
                service_id: service_id.to_owned(),
                key,
                flow_id,
                ordinals: [AtomicU32::new(0), AtomicU32::new(0)],
                bytes_client_to_server: AtomicU64::new(0),
                bytes_server_to_client: AtomicU64::new(0),
            }),
        }
    }

    pub fn flow_id(&self) -> &str {
        &self.inner.flow_id
    }

    fn ordinal(&self, direction: Direction) -> u32 {
        self.inner.ordinals[direction.index()].fetch_add(1, Ordering::Relaxed)
    }

    fn count(&self, direction: Direction, bytes: usize) {
        let counter = match direction {
            Direction::ClientToServer => &self.inner.bytes_client_to_server,
            Direction::ServerToClient => &self.inner.bytes_server_to_client,
        };
        counter.fetch_add(bytes as u64, Ordering::Relaxed);
    }

    fn bytes_client_to_server(&self) -> u64 {
        self.inner.bytes_client_to_server.load(Ordering::Relaxed)
    }

    fn bytes_server_to_client(&self) -> u64 {
        self.inner.bytes_server_to_client.load(Ordering::Relaxed)
    }
}
/// Publishes relay observations to the capture pipeline without ever awaiting.
#[derive(Clone, Default)]
pub struct RelayTelemetry {
    pipeline: Option<Arc<CapturePipeline>>,
    identity: Option<Arc<DeterministicIdentity>>,
    preview_cap: usize,
}

impl RelayTelemetry {
    pub fn new(
        pipeline: Option<Arc<CapturePipeline>>,
        identity: Option<Arc<DeterministicIdentity>>,
        preview_cap: usize,
    ) -> Self {
        Self {
            pipeline,
            identity,
            preview_cap: preview_cap.clamp(1, crate::capture::MAX_PREVIEW_BYTES),
        }
    }

    /// Mint a relay flow's identity. Works without a pipeline (the ids are
    /// then empty and all publishing is a no-op) so callers keep one shape.
    pub fn make_flow(
        &self,
        service_id: &str,
        transport: Transport,
        listen: std::net::SocketAddr,
        remote: std::net::SocketAddr,
    ) -> RelayFlow {
        RelayFlow::new(
            self.identity.as_deref(),
            service_id,
            transport,
            listen,
            remote,
        )
    }

    pub fn enabled(&self) -> bool {
        self.pipeline.is_some() && self.identity.is_some()
    }

    fn identity(&self) -> Option<&DeterministicIdentity> {
        self.identity.as_deref()
    }

    /// Flow opened. Fire-and-forget; a missing pipeline is a no-op.
    pub fn flow_opened(&self, flow: &RelayFlow) {
        let Some(_identity) = self.identity() else {
            return;
        };
        let event = FlowEvent::Opened(OpenedEvent {
            flow_id: flow.inner.flow_id.clone(),
            service_id: flow.inner.service_id.clone(),
            key: flow.inner.key.clone(),
            generation: 0,
            started_at_ns: crate::capture::monotonic_ns(),
            // The relay observes the accept, never the TCP handshake.
            start_observed: false,
        });
        self.publish(&[event]);
    }

    /// One bounded copy of relayed bytes. `datagram` marks UDP records, which
    /// preserve whole datagrams exactly like the capture path does.
    pub fn bytes(&self, flow: &RelayFlow, direction: Direction, data: &[u8], datagram: bool) {
        if data.is_empty() {
            return;
        }
        // Byte counters are measurements of the relay, kept even when the
        // pipeline is absent (capture disabled): the closed event's totals stay
        // truthful either way.
        flow.count(direction, data.len());
        let Some(identity) = self.identity() else {
            return;
        };
        // Bounded copy: at most the preview length per read, exactly like the
        // capture path's own preview bound. The remainder is counted as
        // truncated, never buffered.
        let handed = data.len().min(self.preview_cap);
        let truncated = (data.len() - handed) as u32;
        let ordinal = flow.ordinal(direction);
        let message_id = identity
            .source()
            .message_id(&flow.inner.flow_id, direction, ordinal);
        let event = FlowEvent::Message(MessageEvent {
            flow_id: flow.inner.flow_id.clone(),
            message_id,
            service_id: flow.inner.service_id.clone(),
            key: flow.inner.key.clone(),
            generation: 0,
            direction,
            ordinal,
            payload: Arc::from(&data[..handed]),
            payload_len: handed as u32,
            truncated_bytes: truncated,
            coverage: Coverage::CompleteForScope,
            state: if datagram && truncated == 0 {
                MessageState::CompleteDatagram
            } else {
                MessageState::Partial
            },
            reason: "",
            occurred_at_ns: crate::capture::monotonic_ns(),
        });
        self.publish(&[event]);
    }

    /// Flow closed with the measured byte totals.
    pub fn flow_closed(&self, flow: &RelayFlow, reason: &str) {
        let Some(_identity) = self.identity() else {
            return;
        };
        let event = FlowEvent::Closed(ClosedEvent {
            flow_id: flow.inner.flow_id.clone(),
            service_id: flow.inner.service_id.clone(),
            key: flow.inner.key.clone(),
            generation: 0,
            reason: leak_reason(reason),
            bytes_client_to_server: flow.bytes_client_to_server(),
            bytes_server_to_client: flow.bytes_server_to_client(),
            records_client_to_server: 0,
            records_server_to_client: 0,
            opened_at_ns: 0,
            closed_at_ns: crate::capture::monotonic_ns(),
            coverage: Coverage::CompleteForScope,
        });
        self.publish(&[event]);
    }

    /// Publish without ever awaiting: `CapturePipeline::publish` is
    /// synchronous, bounded and loss-counting by construction.
    fn publish(&self, events: &[FlowEvent]) {
        if let Some(pipeline) = self.pipeline.as_ref() {
            pipeline.publish(events, now_ms());
        }
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Closed-event reasons are `&'static str`; relay reasons are a tiny closed
/// set, so they intern to the same static strings.
fn leak_reason(reason: &str) -> &'static str {
    match reason {
        "idle_timeout" => "idle_timeout",
        "connect_failed" => "connect_failed",
        "connect_timeout" => "connect_timeout",
        "upstream_closed" => "upstream_closed",
        "client_closed" => "client_closed",
        "reset" => "reset",
        "shutdown" => "shutdown",
        "mapping_expired" => "mapping_expired",
        "mapping_limit" => "mapping_limit",
        "listener_stopped" => "listener_stopped",
        "error" => "error",
        _ => "closed",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn relay_flow() -> RelayFlow {
        RelayFlow::new(
            None,
            "svc",
            Transport::Tcp,
            "10.213.77.1:21080".parse().unwrap(),
            "10.213.77.2:40000".parse().unwrap(),
        )
    }

    /// Without a pipeline, the hand-off is a no-op that still counts bytes.
    #[test]
    fn without_a_pipeline_the_flow_counters_still_measure() {
        let telemetry = RelayTelemetry::default();
        assert!(!telemetry.enabled());
        let flow = relay_flow();
        telemetry.bytes(&flow, Direction::ClientToServer, b"hello", false);
        telemetry.bytes(&flow, Direction::ServerToClient, b"hi", false);
        assert_eq!(flow.bytes_client_to_server(), 5);
        assert_eq!(flow.bytes_server_to_client(), 2);
    }

    /// Reasons intern to the closed static set.
    #[test]
    fn closed_reasons_are_the_documented_static_set() {
        assert_eq!(leak_reason("idle_timeout"), "idle_timeout");
        assert_eq!(leak_reason("whatever"), "closed");
    }
}
