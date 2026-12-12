//! Relay listeners with fake-flag substitution (`apps/hydra-guard/src/relay/`).
//!
//! The operator can choose, per service, that Guard listens on the service's
//! interface + port and forwards every connection or datagram to a destination
//! the operator named, optionally replacing matches of the shared flag regex
//! with same-length fake values first. This is an explicit, bounded product
//! change (DECISIONS065) — **not** a proxy restoration: no rewrite crate, no
//! HTTP framing, no TLS, no response selection, no arbitrary-host execution,
//! no packet injection, no flag journal. The destination is exactly what the
//! operator configured for that service.
//!
//! Guarantees:
//!
//! * Apply diffs listeners: kept ones keep running, added ones are bound,
//!   removed ones are stopped. A bind or validation failure is a typed apply
//!   error naming the service and port and leaves the previous plan active
//!   (commit-or-restore, like the INLINE lifecycle).
//! * The relay never blocks on Core, SQLite, the spool or telemetry: telemetry
//!   receives bounded, loss-counted copies and the relay continues.
//! * The plan is part of last-known-good configuration and is restored on
//!   restart.
//! * Every limit below is a hard bound, and no real flag value is ever logged,
//!   stored or journaled.

pub mod flags;

use crate::config::scope::ScopeService;
use crate::flows::{Direction, Transport};
use crate::state::{State, StateStore};
use crate::telemetry::relay::{RelayFlow, RelayTelemetry};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;

/// Total relayed TCP connections across all listeners.
pub const MAX_CONNECTIONS: usize = 256;
/// Upstream connect timeout per connection.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// Idle timeout per direction (no bytes in this window closes the flow).
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(300);
/// Per-direction buffer size.
pub const BUFFER_BYTES: usize = 64 * 1024;
/// UDP client mappings expire after this idle time.
pub const UDP_IDLE: Duration = Duration::from_secs(60);
/// Maximum concurrent UDP client mappings per listener.
pub const MAX_UDP_MAPPINGS: usize = 1024;
/// Maximum UDP datagram payload (the protocol maximum).
pub const MAX_DATAGRAM_BYTES: usize = 65507;
/// Maximum listeners across the whole manager (bounded apply size).
pub const MAX_LISTENERS: usize = 128;

/// The live, compiled substitution pattern, shared with every running pump.
/// A pattern update affects connections started after the update; established
/// pumps keep their session (bounded state, no mid-stream re-scan).
type SharedPattern = Arc<tokio::sync::RwLock<Option<Arc<regex::bytes::Regex>>>>;

/// One relay listener the Guard should run: a service's interface port
/// forwarding to the operator-named destination.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelaySpec {
    pub service_id: String,
    pub transport: Transport,
    /// The Guard scope interface the service declares (persisted with the
    /// last-known-good row; not used for binding).
    pub interface: String,
    /// The service endpoint this listener binds (interface address + port).
    pub listen: SocketAddr,
    /// The operator-named destination; resolved at apply time.
    pub destination_host: String,
    pub destination_port: u16,
    pub substitute: hydra_domain::RelaySubstitution,
}

impl RelaySpec {
    /// Build the specs for one scope service: one listener per service port.
    /// An empty port list produces no listener (nothing to bind).
    pub fn from_scope(service: &ScopeService) -> Vec<RelaySpec> {
        let Some(relay) = service.relay.as_ref() else {
            return Vec::new();
        };
        service
            .ports
            .iter()
            .map(|port| RelaySpec {
                service_id: service.service_id.clone(),
                transport: service.transport,
                interface: service.interface.clone(),
                listen: SocketAddr::new(service.local_address, *port),
                destination_host: relay.host.clone(),
                destination_port: relay.port,
                substitute: relay.substitute,
            })
            .collect()
    }

    /// Every relay spec of a plan, in plan order.
    pub fn from_plan(plan: &crate::config::scope::ScopePlan) -> Vec<RelaySpec> {
        plan.services
            .iter()
            .flat_map(RelaySpec::from_scope)
            .collect()
    }

    /// Split a validated scope plan into the kernel capture plan (capture-
    /// in-place services) and the relay plan (services with a relay
    /// destination). Relay services contribute no kernel scope: their traffic
    /// is observed by the relay listeners themselves.
    pub fn partition(
        plan: &crate::config::scope::ScopePlan,
    ) -> (crate::config::scope::ScopePlan, Vec<RelaySpec>) {
        let mut kernel = crate::config::scope::ScopePlan::default();
        let mut relay = Vec::new();
        for service in &plan.services {
            if service.is_relay() {
                relay.extend(RelaySpec::from_scope(service));
            } else {
                kernel.services.push(service.clone());
            }
        }
        (kernel, relay)
    }

    fn key(&self) -> (Transport, SocketAddr) {
        (self.transport, self.listen)
    }
}

/// A typed apply failure. The message names the service and port; the code is
/// stable and surfaced to Core through `ApplyResult.error_code`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RelayError {
    pub code: &'static str,
    pub message: String,
}

impl RelayError {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl std::fmt::Display for RelayError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

/// Measured listener state for the status projection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListenerRow {
    pub service_id: String,
    pub port: u16,
    /// "running" | "failed".
    pub state: String,
    /// Bounded error code; empty when running.
    pub error_code: String,
}

#[derive(Clone, Debug)]
struct LiveRow(Arc<std::sync::Mutex<ListenerRow>>);

impl LiveRow {
    fn running(spec: &RelaySpec) -> Self {
        Self(Arc::new(std::sync::Mutex::new(ListenerRow {
            service_id: spec.service_id.clone(),
            port: spec.listen.port(),
            state: "running".into(),
            error_code: String::new(),
        })))
    }

    fn fail(&self, code: &str) {
        let mut row = self.0.lock().unwrap_or_else(|e| e.into_inner());
        row.state = "failed".into();
        row.error_code = code.to_owned();
    }

    fn snapshot(&self) -> ListenerRow {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

struct ListenerHandle {
    spec: RelaySpec,
    cancel: CancellationToken,
    row: LiveRow,
    tasks: Vec<tokio::task::JoinHandle<()>>,
}

impl ListenerHandle {
    async fn stop(mut self) {
        self.cancel.cancel();
        for task in self.tasks.drain(..) {
            let _ = task.await;
        }
    }
}

#[derive(Default)]
struct Inner {
    listeners: HashMap<(Transport, SocketAddr), ListenerHandle>,
    pattern_source: String,
}

/// Owns the running relay listeners.
pub struct RelayManager {
    inner: tokio::sync::Mutex<Inner>,
    pattern: SharedPattern,
    telemetry: RelayTelemetry,
    connections: Arc<Semaphore>,
    shutdown: CancellationToken,
    state: Arc<State>,
    store: Option<StateStore>,
}

impl RelayManager {
    pub fn new(
        telemetry: RelayTelemetry,
        shutdown: CancellationToken,
        state: Arc<State>,
        store: Option<StateStore>,
    ) -> Arc<Self> {
        Arc::new(Self {
            inner: tokio::sync::Mutex::new(Inner::default()),
            pattern: Arc::new(tokio::sync::RwLock::new(None)),
            telemetry,
            connections: Arc::new(Semaphore::new(MAX_CONNECTIONS)),
            shutdown,
            state,
            store,
        })
    }

    /// Measured listener rows for the status projection, in service order.
    pub async fn status_rows(&self) -> Vec<ListenerRow> {
        let inner = self.inner.lock().await;
        let mut rows: Vec<ListenerRow> = inner
            .listeners
            .values()
            .map(|handle| handle.row.snapshot())
            .collect();
        rows.sort_by(|a, b| (&a.service_id, a.port).cmp(&(&b.service_id, b.port)));
        rows
    }

    /// The flag pattern the relay currently substitutes with.
    pub async fn pattern_source(&self) -> String {
        self.inner.lock().await.pattern_source.clone()
    }

    /// Apply a relay plan with the given flag pattern, diffing listeners.
    ///
    /// Commit-or-restore: every new listener is bound **before** any running
    /// listener is stopped, so a bind failure leaves the previous plan fully
    /// active and returns a typed error naming the service and port. An
    /// invalid pattern is rejected before anything is touched.
    pub async fn apply(
        &self,
        specs: Vec<RelaySpec>,
        pattern: Option<&str>,
        revision: u64,
    ) -> Result<(), RelayError> {
        if specs.len() > MAX_LISTENERS {
            return Err(RelayError::new(
                "relay_too_many_listeners",
                format!("a relay plan is limited to {MAX_LISTENERS} listeners"),
            ));
        }
        // Validate and compile the pattern first: an invalid pattern must never
        // touch the running plan.
        let compiled = match pattern {
            Some("") | None => None,
            Some(source) => Some(Arc::new(
                flags::compile_pattern(source)
                    .map_err(|error| RelayError::new("invalid_flag_pattern", error))?,
            )),
        };
        // Resolve destinations up front: an unresolvable destination is a typed
        // apply error, not a half-applied plan.
        let mut desired: HashMap<(Transport, SocketAddr), (RelaySpec, SocketAddr)> = HashMap::new();
        for spec in &specs {
            let destination = format!("{}:{}", spec.destination_host, spec.destination_port);
            let mut addrs = tokio::net::lookup_host(destination.as_str())
                .await
                .map_err(|error| {
                    RelayError::new(
                        "relay_resolve_failed",
                        format!(
                            "service {}: cannot resolve relay destination {destination}: {error}",
                            spec.service_id
                        ),
                    )
                })?;
            let Some(destination) = addrs.next() else {
                return Err(RelayError::new(
                    "relay_resolve_failed",
                    format!(
                        "service {}: relay destination {destination} resolved to no address",
                        spec.service_id
                    ),
                ));
            };
            desired.insert(spec.key(), (spec.clone(), destination));
        }

        let mut inner = self.inner.lock().await;
        // Bind every new listener first. Kept listeners (same transport, same
        // listen address, same destination and substitution) are untouched.
        let mut started: Vec<ListenerHandle> = Vec::new();
        for (spec, destination) in desired.values() {
            let kept = inner
                .listeners
                .get(&spec.key())
                .is_some_and(|handle| handle.spec == *spec);
            if kept {
                continue;
            }
            match self.bind(spec, *destination).await {
                Ok(handle) => started.push(handle),
                Err(error) => {
                    // Restore: stop only the listeners this apply started; the
                    // previous plan stays fully active.
                    for handle in started {
                        handle.stop().await;
                    }
                    return Err(error);
                }
            }
        }
        // All new listeners are bound: commit. Stop removed and re-pointed ones.
        let kept_keys: std::collections::HashSet<_> = desired
            .iter()
            .filter(|(key, (spec, _))| {
                inner
                    .listeners
                    .get(*key)
                    .is_some_and(|handle| handle.spec == *spec)
            })
            .map(|(key, _)| *key)
            .collect();
        let mut removed = Vec::new();
        let mut kept: Vec<((Transport, SocketAddr), ListenerHandle)> = Vec::new();
        for (key, handle) in std::mem::take(&mut inner.listeners) {
            if kept_keys.contains(&key) {
                kept.push((key, handle));
            } else {
                removed.push(handle);
            }
        }
        for (key, handle) in kept {
            inner.listeners.insert(key, handle);
        }
        for handle in started {
            inner.listeners.insert(handle.spec.key(), handle);
        }
        for handle in removed {
            handle.stop().await;
        }
        *self.pattern.write().await = compiled;
        inner.pattern_source = pattern.unwrap_or_default().to_owned();
        // The relay plan is part of last-known-good configuration: record it in
        // State and persist. A save failure is logged, not fatal — the
        // listeners are live and honest in status.
        self.state.set_relay(specs, inner.pattern_source.clone());
        if let Some(store) = self.store.as_ref() {
            let persisted = self.state.persisted(revision);
            if let Err(error) = store.save(&persisted).await {
                tracing::error!(%error, "guard could not persist relay last-known-good state");
            }
        }
        Ok(())
    }

    /// Bind one listener socket and spawn its serving task. The socket bind is
    /// the only fallible step; the task itself runs until cancelled.
    async fn bind(
        &self,
        spec: &RelaySpec,
        destination: SocketAddr,
    ) -> Result<ListenerHandle, RelayError> {
        let cancel = self.shutdown.child_token();
        let row = LiveRow::running(spec);
        let service_port = spec.listen.port();
        let name = format!("service {} port {}", spec.service_id, service_port);
        let handle = match spec.transport {
            Transport::Tcp => {
                let listener =
                    tokio::net::TcpListener::bind(spec.listen)
                        .await
                        .map_err(|error| {
                            RelayError::new(
                                "relay_bind_failed",
                                format!("{name} ({}): {error}", spec.listen),
                            )
                        })?;
                let task = tokio::spawn(run_tcp(
                    listener,
                    spec.clone(),
                    destination,
                    self.telemetry.clone(),
                    self.connections.clone(),
                    self.pattern.clone(),
                    row.clone(),
                    cancel.clone(),
                ));
                ListenerHandle {
                    spec: spec.clone(),
                    cancel,
                    row,
                    tasks: vec![task],
                }
            }
            Transport::Udp => {
                let socket = tokio::net::UdpSocket::bind(spec.listen)
                    .await
                    .map_err(|error| {
                        RelayError::new(
                            "relay_bind_failed",
                            format!("{name} ({}): {error}", spec.listen),
                        )
                    })?;
                let task = tokio::spawn(run_udp(
                    Arc::new(socket),
                    spec.clone(),
                    destination,
                    self.telemetry.clone(),
                    self.pattern.clone(),
                    row.clone(),
                    cancel.clone(),
                ));
                ListenerHandle {
                    spec: spec.clone(),
                    cancel,
                    row,
                    tasks: vec![task],
                }
            }
        };
        Ok(handle)
    }

    /// Stop every listener and wait for the tasks (process shutdown).
    pub async fn shutdown(&self) {
        let mut inner = self.inner.lock().await;
        let handles: Vec<_> = inner.listeners.drain().map(|(_, h)| h).collect();
        for handle in handles {
            handle.stop().await;
        }
    }
}

/// Which direction a pump forwards.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PumpDirection {
    ClientToDestination,
    DestinationToClient,
}

impl PumpDirection {
    fn direction(self) -> Direction {
        match self {
            PumpDirection::ClientToDestination => Direction::ClientToServer,
            PumpDirection::DestinationToClient => Direction::ServerToClient,
        }
    }

    /// Whether the service's substitution setting applies to this direction.
    fn substituted(self, substitute: hydra_domain::RelaySubstitution) -> bool {
        match self {
            PumpDirection::ClientToDestination => substitute.substitutes_requests(),
            PumpDirection::DestinationToClient => substitute.substitutes_responses(),
        }
    }
}

/// One bounded copy loop over one relay direction. Returns the close reason.
async fn pump<T: AsyncReadExt + Unpin, W: AsyncWriteExt + Unpin>(
    mut read: T,
    mut write: W,
    direction: PumpDirection,
    session: Option<flags::Session>,
    telemetry: RelayTelemetry,
    flow: RelayFlow,
    cancel: CancellationToken,
) -> &'static str {
    let mut session = session;
    let mut buffer = vec![0u8; BUFFER_BYTES];
    loop {
        let read = tokio::select! {
            _ = cancel.cancelled() => return "shutdown",
            read = tokio::time::timeout(IDLE_TIMEOUT, read.read(&mut buffer)) => read,
        };
        let n = match read {
            Ok(Ok(0)) => {
                // Half-close: flush any retained substitution tail first, so a
                // flag ending exactly at EOF is still replaced.
                if let Some(session) = session.as_mut() {
                    let flushed = session.feed(&[], true);
                    if !flushed.is_empty() {
                        telemetry.bytes(&flow, direction.direction(), &flushed, false);
                        let _ = write.write_all(&flushed).await;
                    }
                } else {
                    eprintln!("pump {direction:?} eof WITHOUT session");
                }
                return if direction == PumpDirection::ClientToDestination {
                    "client_closed"
                } else {
                    "upstream_closed"
                };
            }
            Ok(Ok(n)) => n,
            Ok(Err(_)) => return "reset",
            Err(_elapsed) => return "idle_timeout",
        };
        let chunk = &buffer[..n];
        let forwarded: Vec<u8> = match session.as_mut() {
            Some(session) => session.feed(chunk, false),
            None => chunk.to_vec(),
        };
        // Bounded telemetry copy; never awaited against the data path.
        telemetry.bytes(&flow, direction.direction(), &forwarded, false);
        if write.write_all(&forwarded).await.is_err() {
            return "reset";
        }
    }
}

/// The substitution session for one direction, if the service's setting and the
/// live pattern both enable it. The pattern is read per connection, so a
/// pattern update applies to connections started after it.
async fn session_for(
    direction: PumpDirection,
    substitute: hydra_domain::RelaySubstitution,
    pattern: &SharedPattern,
) -> Option<flags::Session> {
    if !direction.substituted(substitute) {
        return None;
    }
    let guard = pattern.read().await;
    let regex = guard.as_ref()?;
    Some(flags::Session::new((**regex).clone()))
}

/// TCP accept loop for one relay listener.
#[allow(clippy::too_many_arguments)]
async fn run_tcp(
    listener: tokio::net::TcpListener,
    spec: RelaySpec,
    destination: SocketAddr,
    telemetry: RelayTelemetry,
    connections: Arc<Semaphore>,
    pattern: SharedPattern,
    row: LiveRow,
    cancel: CancellationToken,
) {
    loop {
        let accepted = tokio::select! {
            _ = cancel.cancelled() => return,
            accepted = listener.accept() => match accepted {
                Ok(accepted) => accepted,
                Err(_) => {
                    row.fail("relay_accept_failed");
                    return;
                }
            },
        };
        let (client, remote) = accepted;
        // The global connection bound: a full relay parks new accepts here
        // (bounded backpressure), never drops them silently.
        let Ok(permit) = connections.clone().acquire_owned().await else {
            return;
        };
        let task_telemetry = telemetry.clone();
        let task_pattern = pattern.clone();
        let conn_cancel = cancel.child_token();
        let conn_spec = spec.clone();
        tokio::spawn(async move {
            let _permit = permit;
            serve_tcp_connection(
                client,
                remote,
                conn_spec,
                destination,
                task_telemetry,
                task_pattern,
                conn_cancel,
            )
            .await;
        });
    }
}

/// One relayed TCP connection: one upstream connection, two bounded pumps.
async fn serve_tcp_connection(
    client: tokio::net::TcpStream,
    remote: SocketAddr,
    spec: RelaySpec,
    destination: SocketAddr,
    telemetry: RelayTelemetry,
    pattern: SharedPattern,
    cancel: CancellationToken,
) {
    let flow = telemetry.make_flow(&spec.service_id, Transport::Tcp, spec.listen, remote);
    telemetry.flow_opened(&flow);
    let connect =
        tokio::time::timeout(CONNECT_TIMEOUT, tokio::net::TcpStream::connect(destination)).await;
    let Ok(Ok(upstream)) = connect else {
        let reason = if connect.is_err() {
            "connect_timeout"
        } else {
            "connect_failed"
        };
        telemetry.flow_closed(&flow, reason);
        return;
    };
    let (client_read, client_write) = tokio::io::split(client);
    let (upstream_read, upstream_write) = tokio::io::split(upstream);
    let requests = session_for(
        PumpDirection::ClientToDestination,
        spec.substitute,
        &pattern,
    )
    .await;
    let responses = session_for(
        PumpDirection::DestinationToClient,
        spec.substitute,
        &pattern,
    )
    .await;
    let to_upstream = tokio::spawn(pump(
        client_read,
        upstream_write,
        PumpDirection::ClientToDestination,
        requests,
        telemetry.clone(),
        flow.clone(),
        cancel.clone(),
    ));
    let to_client = tokio::spawn(pump(
        upstream_read,
        client_write,
        PumpDirection::DestinationToClient,
        responses,
        telemetry.clone(),
        flow.clone(),
        cancel.clone(),
    ));
    let reason = tokio::select! {
        reason = to_upstream => reason.unwrap_or("error"),
        reason = to_client => reason.unwrap_or("error"),
        _ = cancel.cancelled() => "shutdown",
    };
    // End the surviving direction promptly; its own pump observes the closed
    // socket and finishes with the byte counters already recorded.
    telemetry.flow_closed(&flow, reason);
}

struct UdpMapping {
    upstream: Arc<tokio::net::UdpSocket>,
    session: Option<flags::Session>,
    cancel: CancellationToken,
    /// Last client datagram time, for bounded LRU eviction at the cap.
    last_used: std::time::Instant,
}

/// UDP relay for one listener: bounded idle-expiring client mappings.
#[allow(clippy::too_many_arguments)]
async fn run_udp(
    listener: Arc<tokio::net::UdpSocket>,
    spec: RelaySpec,
    destination: SocketAddr,
    telemetry: RelayTelemetry,
    pattern: SharedPattern,
    row: LiveRow,
    cancel: CancellationToken,
) {
    let mut mappings: HashMap<SocketAddr, UdpMapping> = HashMap::new();
    let mut buffer = vec![0u8; MAX_DATAGRAM_BYTES];
    loop {
        let received = tokio::select! {
            _ = cancel.cancelled() => break,
            received = listener.recv_from(&mut buffer) => received,
        };
        let Ok((n, client)) = received else {
            row.fail("relay_recv_failed");
            break;
        };
        // Get or create the client's upstream mapping.
        let mapping = match mappings.get_mut(&client) {
            Some(mapping) => {
                mapping.last_used = std::time::Instant::now();
                mapping
            }
            None => {
                // Bounded mapping table: the least-recently-used mapping is
                // expired early when the cap is reached, never grown without
                // bound.
                if mappings.len() >= MAX_UDP_MAPPINGS
                    && let Some(oldest) = mappings
                        .iter()
                        .min_by_key(|(_, mapping)| mapping.last_used)
                        .map(|(addr, _)| *addr)
                    && let Some(evicted) = mappings.remove(&oldest)
                {
                    evicted.cancel.cancel();
                    let flow =
                        telemetry.make_flow(&spec.service_id, Transport::Udp, spec.listen, oldest);
                    telemetry.flow_closed(&flow, "mapping_expired");
                }
                let bind_addr: SocketAddr = if destination.is_ipv4() {
                    "0.0.0.0:0".parse().unwrap()
                } else {
                    "[::]:0".parse().unwrap()
                };
                let upstream = match tokio::net::UdpSocket::bind(bind_addr).await {
                    Ok(socket) => Arc::new(socket),
                    Err(_) => {
                        row.fail("relay_upstream_bind_failed");
                        continue;
                    }
                };
                if upstream.connect(destination).await.is_err() {
                    row.fail("relay_upstream_connect_failed");
                    continue;
                }
                let session = session_for(
                    PumpDirection::DestinationToClient,
                    spec.substitute,
                    &pattern,
                )
                .await;
                let mapping_cancel = cancel.child_token();
                let upstream_clone = upstream.clone();
                let listener_clone = listener.clone();
                let telemetry_clone = telemetry.clone();
                let spec_clone = spec.clone();
                tokio::spawn(return_path(
                    upstream_clone,
                    listener_clone,
                    client,
                    spec_clone,
                    telemetry_clone,
                    session,
                    mapping_cancel.clone(),
                ));
                mappings.insert(
                    client,
                    UdpMapping {
                        upstream,
                        session: session_for(
                            PumpDirection::ClientToDestination,
                            spec.substitute,
                            &pattern,
                        )
                        .await,
                        cancel: mapping_cancel,
                        last_used: std::time::Instant::now(),
                    },
                );
                let flow =
                    telemetry.make_flow(&spec.service_id, Transport::Udp, spec.listen, client);
                telemetry.flow_opened(&flow);
                mappings.get_mut(&client).unwrap()
            }
        };
        // Whole datagram in, whole datagram out (≤ the protocol maximum).
        let chunk = &buffer[..n];
        let forwarded: Vec<u8> = match mapping.session.as_mut() {
            Some(session) => session.feed(chunk, true),
            None => chunk.to_vec(),
        };
        let flow = telemetry.make_flow(&spec.service_id, Transport::Udp, spec.listen, client);
        telemetry.bytes(&flow, Direction::ClientToServer, &forwarded, true);
        if mapping.upstream.send(&forwarded).await.is_err() {
            row.fail("relay_upstream_send_failed");
        }
    }
    for (_, mapping) in mappings.drain() {
        mapping.cancel.cancel();
    }
}

/// The upstream -> client return path of one UDP mapping: one bounded task per
/// client mapping, ended by its idle timeout (the mapping's expiry).
#[allow(clippy::too_many_arguments)]
async fn return_path(
    upstream: Arc<tokio::net::UdpSocket>,
    listener: Arc<tokio::net::UdpSocket>,
    client: SocketAddr,
    spec: RelaySpec,
    telemetry: RelayTelemetry,
    session: Option<flags::Session>,
    cancel: CancellationToken,
) {
    let flow = telemetry.make_flow(&spec.service_id, Transport::Udp, spec.listen, client);
    let mut buffer = vec![0u8; MAX_DATAGRAM_BYTES];
    let mut session = session;
    loop {
        let received = tokio::select! {
            _ = cancel.cancelled() => {
                telemetry.flow_closed(&flow, "listener_stopped");
                return;
            }
            received = tokio::time::timeout(UDP_IDLE, upstream.recv(&mut buffer)) => received,
        };
        match received {
            Err(_elapsed) => {
                telemetry.flow_closed(&flow, "mapping_expired");
                return;
            }
            Ok(Err(_)) => {
                telemetry.flow_closed(&flow, "error");
                return;
            }
            Ok(Ok(0)) => continue,
            Ok(Ok(n)) => {
                let chunk = &buffer[..n];
                let forwarded: Vec<u8> = match session.as_mut() {
                    Some(session) => session.feed(chunk, true),
                    None => chunk.to_vec(),
                };
                telemetry.bytes(&flow, Direction::ServerToClient, &forwarded, true);
                if listener.send_to(&forwarded, client).await.is_err() {
                    telemetry.flow_closed(&flow, "error");
                    return;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
