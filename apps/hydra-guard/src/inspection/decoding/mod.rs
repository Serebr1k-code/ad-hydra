//! Service decoders: bounded userspace decoding of observed bytes.
//!
//! This is the task-12 runtime behind the six decoder profiles
//! (`raw`, `utf8`, `http`, `delimiter`, `fixed_size`, `length_prefix`).
//! The kernel hands userspace only the first captured bytes of every packet
//! (`MAX_CAPTURE_BYTES`), so decoding always covers **contiguous observed
//! bytes only**:
//!
//! * a frame is emitted only when every byte of the frame was actually
//!   observed — a frame is never completed across a capture hole or a
//!   truncated preview and then presented as complete;
//! * parser state resets on a coverage gap, an opaque observation, a flow
//!   loss/close and on flow reuse, so nothing ever matches across a hole;
//! * every session buffer is bounded (`max_frame`, or the HTTP header/body
//!   caps); overflow disables that session until its next reset instead of
//!   growing;
//! * at most [`FRAMES_PER_FEED_MAX`] frames are emitted per feed; the
//!   remainder is dropped and counted, never buffered.
//!
//! Decoded fields are display and typed-rule-field material only: they never
//! change an enforcement verdict and never touch the raw bytes published as
//! `raw_request` to filter programs.

pub(crate) mod framing;
pub(crate) mod http;
pub(crate) mod utf8;

use crate::flows::{Coverage, MessageEvent};
use hydra_domain::{DecoderSpec, FieldValue};
use std::collections::{BTreeMap, HashMap};

/// Session bound: every live flow can carry two directional sessions.
pub const MAX_SESSIONS: usize = 512; // MAX_FLOWS (256) x 2 directions

/// What one observation decoded into, ready for the telemetry encoder.
#[derive(Clone, Debug, PartialEq)]
pub struct Decoded {
    pub protocol_id: String,
    pub message_type: String,
    pub headers: Vec<hydra_domain::capture::HeaderField>,
    pub fields: BTreeMap<String, FieldValue>,
    pub fields_truncated: bool,
}

/// Why a session dropped or stopped decoding. Counted, never silent.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct DecoderStats {
    /// Observations skipped because the service declares no decodable profile.
    pub passthrough: u64,
    /// Feeds skipped because the session table is at its bound.
    pub session_capacity_drops: u64,
    /// Frame/HTTP bytes discarded by an oversize condition.
    pub oversize_resets: u64,
    /// Feeds beyond the per-feed frame cap whose bytes were dropped.
    pub batch_capped_feeds: u64,
    /// Completed messages beyond the first in one feed (one capture event per
    /// observation).
    pub extra_messages_dropped: u64,
    /// Sessions evicted to keep the table bounded.
    pub sessions_evicted: u64,
    /// Observations skipped because the session failed (oversize/unsupported).
    pub failed_session_skips: u64,
}

/// Which directional session a key refers to.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct SessionKey {
    service_id: String,
    flow_id: String,
    /// `0` = client to server, `1` = server to client.
    direction: u8,
}

/// One bounded decoder session.
enum Session {
    Framing(framing::FramingSession),
    Utf8(utf8::Utf8Session),
    Http(http::HttpSession),
}

/// The decoder runtime: the applied per-service specs plus bounded per-flow
/// directional sessions. `raw` services (and any unknown service id) never
/// create a session and never decode.
#[derive(Default)]
pub struct DecoderRuntime {
    specs: HashMap<String, DecoderSpec>,
    sessions: HashMap<SessionKey, Session>,
    stats: DecoderStats,
}

impl DecoderRuntime {
    /// Replace the applied specs (one per service id, taken from the applied
    /// scope plan) and clear every session: a profile change never leaks
    /// parser state from the previous configuration.
    pub fn set_specs(&mut self, specs: HashMap<String, DecoderSpec>) {
        self.specs = specs;
        self.sessions.clear();
    }

    pub fn stats(&self) -> DecoderStats {
        self.stats
    }

    /// Reset every session of one flow (close, loss or reuse).
    pub fn reset_flow(&mut self, flow_id: &str) {
        self.sessions.retain(|key, _| key.flow_id != flow_id);
    }

    /// Decode one observation. Returns `None` when nothing decodable was
    /// produced (raw service, no spec, skipped or failed session).
    pub fn feed(&mut self, message: &MessageEvent) -> Option<Decoded> {
        let Some(spec) = self.specs.get(&message.service_id) else {
            self.stats.passthrough = self.stats.passthrough.saturating_add(1);
            return None;
        };
        if spec.id == "raw" {
            self.stats.passthrough = self.stats.passthrough.saturating_add(1);
            return None;
        }
        // Coverage first: a hole, an untrusted (opaque) or unknown observation
        // must never join earlier bytes. Reset and only continue on a gap when
        // the new bytes start a fresh contiguous run.
        let contiguous = match message.coverage {
            Coverage::CompleteForScope | Coverage::Partial => true,
            Coverage::Gap => {
                let key = self.key(message);
                self.sessions.remove(&key);
                true
            }
            Coverage::Opaque | Coverage::Unknown => {
                let key = self.key(message);
                self.sessions.remove(&key);
                false
            }
        };
        let key = self.key(message);
        if !contiguous {
            return None;
        }
        // Only TCP carries a stream to frame. UDP framing is refused at
        // configuration time, and UDP decoding is per-datagram with no
        // cross-datagram state.
        if !matches!(spec.id.as_str(), "utf8" | "http")
            && message.key.transport == crate::flows::Transport::Udp
        {
            return None;
        }
        if !self.sessions.contains_key(&key) && self.sessions.len() >= MAX_SESSIONS {
            self.stats.session_capacity_drops = self.stats.session_capacity_drops.saturating_add(1);
            return None;
        }
        let failed = self
            .sessions
            .get(&key)
            .is_some_and(|session| match session {
                Session::Framing(session) => session.failed,
                Session::Utf8(_) => false,
                Session::Http(session) => session.failed,
            });
        if failed {
            self.stats.failed_session_skips = self.stats.failed_session_skips.saturating_add(1);
            return None;
        }
        let spec = spec.clone();
        let session = self
            .sessions
            .entry(key.clone())
            .or_insert_with(|| match spec.id.as_str() {
                "utf8" => Session::Utf8(utf8::Utf8Session::default()),
                "http" => Session::Http(http::HttpSession::default()),
                _ => Session::Framing(framing::FramingSession::default()),
            });
        let outcome = match session {
            Session::Framing(session) => framing::feed(&spec, message, session),
            Session::Utf8(session) => utf8::feed(message, session),
            Session::Http(session) => http::feed(message, session),
        };
        let decoded = outcome?;
        // UDP carries complete datagrams, not a stream: no decoder state may
        // cross a datagram boundary, so the per-flow session is dropped after
        // every feed. A partial trailing UTF-8 sequence or header block is
        // never joined with the next datagram.
        if message.key.transport == crate::flows::Transport::Udp {
            self.sessions.remove(&key);
        }
        // One capture event per observation: later completed messages in the
        // same feed are dropped and counted, never fabricated as extra events.
        if let Some(extra) = decoded.extra_messages {
            self.stats.extra_messages_dropped = self
                .stats
                .extra_messages_dropped
                .saturating_add(extra as u64);
        }
        if decoded.oversize {
            self.stats.oversize_resets = self.stats.oversize_resets.saturating_add(1);
        }
        if decoded.batch_capped {
            self.stats.batch_capped_feeds = self.stats.batch_capped_feeds.saturating_add(1);
        }
        Some(decoded.decoded)
    }

    fn key(&self, message: &MessageEvent) -> SessionKey {
        SessionKey {
            service_id: message.service_id.clone(),
            flow_id: message.flow_id.clone(),
            direction: match message.direction {
                crate::flows::Direction::ClientToServer => 0,
                crate::flows::Direction::ServerToClient => 1,
            },
        }
    }
}

/// Internal feed outcome: the decoded output plus counters the runtime books.
pub(crate) struct Outcome {
    decoded: Decoded,
    extra_messages: Option<usize>,
    oversize: bool,
    batch_capped: bool,
}

impl Outcome {
    fn simple(decoded: Decoded) -> Self {
        Self {
            decoded,
            extra_messages: None,
            oversize: false,
            batch_capped: false,
        }
    }
}

#[cfg(test)]
mod tests;
