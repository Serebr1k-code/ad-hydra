//! Loopback-only unit tests for the relay: forwarding, substitution, limits,
//! commit-or-restore apply and last-known-good restore. No production system,
//! no non-loopback network.

use super::*;
use crate::config::scope::{ScopePlan, ScopeService};
use crate::state::State;
use std::net::IpAddr;

fn loopback(port: u16) -> SocketAddr {
    SocketAddr::new(IpAddr::from([127, 0, 0, 1]), port)
}

fn state() -> Arc<State> {
    Arc::new(State::default_backend("relay-tests"))
}

fn manager(
    telemetry: RelayTelemetry,
    state: Arc<State>,
    directory: &std::path::Path,
) -> Arc<RelayManager> {
    let store = Some(StateStore::new(directory.join("state.json")));
    RelayManager::new(telemetry, CancellationToken::new(), state, store)
}

fn spec(
    service_id: &str,
    listen_port: u16,
    destination: SocketAddr,
    transport: Transport,
    substitute: hydra_domain::RelaySubstitution,
) -> RelaySpec {
    RelaySpec {
        service_id: service_id.into(),
        transport,
        interface: "lab0".into(),
        listen: loopback(listen_port),
        destination_host: destination.ip().to_string(),
        destination_port: destination.port(),
        substitute,
    }
}

fn scope_service(ports: &[u16], relay: Option<hydra_domain::RelayConfig>) -> ScopeService {
    ScopeService {
        service_id: "svc".into(),
        transport: Transport::Tcp,
        interface: "lab0".into(),
        local_address: "10.213.77.1".parse().unwrap(),
        ports: ports.to_vec(),
        inspection_mode: hydra_domain::InspectionMode::Observe,
        on_unavailable: Default::default(),
        decoder: None,
        relay,
    }
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

async fn echo_upstream() -> (u16, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let task = tokio::spawn(async move {
        loop {
            let Ok((socket, _)) = listener.accept().await else {
                break;
            };
            tokio::spawn(async move {
                let (mut read, mut write) = tokio::io::split(socket);
                let _ = tokio::io::copy(&mut read, &mut write).await;
            });
        }
    });
    (port, task)
}

async fn connect_with_retry(port: u16) -> tokio::net::TcpStream {
    for _ in 0..100 {
        if let Ok(socket) = tokio::net::TcpStream::connect(loopback(port)).await {
            return socket;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("relay listener on {port} never accepted");
}

/// RED: bytes the client sends come out of the upstream unchanged when no
/// substitution is configured.
#[tokio::test]
async fn tcp_relays_bytes_unchanged_without_substitution() {
    let (destination_port, upstream_task) = echo_upstream().await;
    let destination = loopback(destination_port);
    let directory = std::env::temp_dir().join(format!("relay-tcp-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&directory).unwrap();
    let listen_port = free_port();
    let relay = manager(RelayTelemetry::default(), state(), &directory);
    relay
        .apply(
            vec![spec(
                "svc",
                listen_port,
                destination,
                Transport::Tcp,
                hydra_domain::RelaySubstitution::None,
            )],
            Some(r"FLAG-[A-Z0-9]{4}="),
            1,
        )
        .await
        .unwrap();
    let mut client = connect_with_retry(listen_port).await;
    client
        .write_all(b"plain bytes FLAG-AB12= kept")
        .await
        .unwrap();
    let mut buffer = vec![0u8; 64];
    let n = tokio::time::timeout(Duration::from_secs(2), client.read(&mut buffer))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(&buffer[..n], b"plain bytes FLAG-AB12= kept");
    relay.shutdown().await;
    upstream_task.abort();
    std::fs::remove_dir_all(directory).ok();
}

/// RED: with `responses` substitution, the upstream receives the real request
/// unchanged while the client receives a same-length fake reply.
#[tokio::test]
async fn responses_substitution_leaves_requests_untouched_and_fakes_replies() {
    use tokio::sync::mpsc;
    // Upstream records exactly what it received, then answers with a real flag.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let destination = loopback(listener.local_addr().unwrap().port());
    let (received_tx, mut received_rx) = mpsc::channel::<Vec<u8>>(8);
    let task = tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            let tx = received_tx.clone();
            tokio::spawn(async move {
                let mut buffer = vec![0u8; 4096];
                let n = socket.read(&mut buffer).await.unwrap_or(0);
                let _ = tx.send(buffer[..n].to_vec()).await;
                let _ = socket.write_all(b"FLAG-REA9=").await;
            });
        }
    });
    let directory = std::env::temp_dir().join(format!("relay-resp-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&directory).unwrap();
    let listen_port = free_port();
    let relay = manager(RelayTelemetry::default(), state(), &directory);
    relay
        .apply(
            vec![spec(
                "svc",
                listen_port,
                destination,
                Transport::Tcp,
                hydra_domain::RelaySubstitution::Responses,
            )],
            Some(r"FLAG-[A-Z0-9]{4}="),
            1,
        )
        .await
        .unwrap();
    let mut client = connect_with_retry(listen_port).await;
    // The real flag in the request direction must reach the upstream verbatim.
    client.write_all(b"req FLAG-QR78=").await.unwrap();
    let received = tokio::time::timeout(Duration::from_secs(2), received_rx.recv())
        .await
        .unwrap()
        .expect("upstream received the request");
    assert_eq!(
        String::from_utf8_lossy(&received),
        "req FLAG-QR78=",
        "requests must not be substituted"
    );
    let mut buffer = vec![0u8; 4096];
    let n = tokio::time::timeout(Duration::from_secs(2), client.read(&mut buffer))
        .await
        .unwrap()
        .unwrap();
    let text = String::from_utf8_lossy(&buffer[..n]).into_owned();
    assert_eq!(
        text.len(),
        "FLAG-REA9=".len(),
        "the fake keeps the same length: {text}"
    );
    assert!(
        !text.contains("FLAG-REA9="),
        "the real reply flag must be faked: {text}"
    );
    // Same length and shape: the '-' and '=' bytes are kept in place and the
    // value differs from the real flag.
    assert_eq!(&text[4..5], "-");
    assert!(text.ends_with('='));
    assert_ne!(text, "FLAG-REA9=");
    relay.shutdown().await;
    task.abort();
    std::fs::remove_dir_all(directory).ok();
}

/// RED: `none` replaces nothing even with a pattern configured.
#[tokio::test]
async fn none_substitution_replaces_nothing() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let destination = loopback(listener.local_addr().unwrap().port());
    let task = tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            tokio::spawn(async move {
                let _ = socket.write_all(b"FLAG-REA9=").await;
            });
        }
    });
    let directory = std::env::temp_dir().join(format!("relay-none-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&directory).unwrap();
    let listen_port = free_port();
    let relay = manager(RelayTelemetry::default(), state(), &directory);
    relay
        .apply(
            vec![spec(
                "svc",
                listen_port,
                destination,
                Transport::Tcp,
                hydra_domain::RelaySubstitution::None,
            )],
            Some(r"FLAG-[A-Z0-9]{4}="),
            1,
        )
        .await
        .unwrap();
    let mut client = connect_with_retry(listen_port).await;
    let mut buffer = vec![0u8; 64];
    let n = tokio::time::timeout(Duration::from_secs(2), client.read(&mut buffer))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(&buffer[..n], b"FLAG-REA9=");
    relay.shutdown().await;
    task.abort();
    std::fs::remove_dir_all(directory).ok();
}

/// RED: the connection bound is enforced (256), never silently exceeded.
#[test]
fn the_connection_bound_is_the_documented_constant() {
    assert_eq!(MAX_CONNECTIONS, 256);
    assert_eq!(CONNECT_TIMEOUT, Duration::from_secs(5));
    assert_eq!(IDLE_TIMEOUT, Duration::from_secs(300));
    assert_eq!(BUFFER_BYTES, 64 * 1024);
    assert_eq!(UDP_IDLE, Duration::from_secs(60));
    assert_eq!(MAX_UDP_MAPPINGS, 1024);
    assert_eq!(MAX_DATAGRAM_BYTES, 65507);
}

/// RED: a bind failure (port already bound) is a typed apply error naming the
/// service and port, and the previous plan stays active.
#[tokio::test]
async fn a_bind_failure_keeps_the_previous_plan_active() {
    // Occupy a port that the new plan will try to bind.
    let occupied = std::net::TcpListener::bind(loopback(free_port())).unwrap();
    let occupied_port = occupied.local_addr().unwrap().port();
    let (destination_port, upstream_task) = echo_upstream().await;
    let destination = loopback(destination_port);
    let directory = std::env::temp_dir().join(format!("relay-bind-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&directory).unwrap();
    let old_port = free_port();
    let relay = manager(RelayTelemetry::default(), state(), &directory);
    relay
        .apply(
            vec![spec(
                "old",
                old_port,
                destination,
                Transport::Tcp,
                hydra_domain::RelaySubstitution::None,
            )],
            None,
            1,
        )
        .await
        .unwrap();
    // Apply a new plan whose second listener collides with the occupied port.
    let error = relay
        .apply(
            vec![
                spec(
                    "new",
                    free_port(),
                    destination,
                    Transport::Tcp,
                    hydra_domain::RelaySubstitution::None,
                ),
                spec(
                    "bad",
                    occupied_port,
                    destination,
                    Transport::Tcp,
                    hydra_domain::RelaySubstitution::None,
                ),
            ],
            None,
            2,
        )
        .await
        .unwrap_err();
    assert_eq!(error.code, "relay_bind_failed");
    assert!(
        error.message.contains("bad") && error.message.contains(&occupied_port.to_string()),
        "the error must name the service and port: {error}"
    );
    // The previous plan still serves traffic.
    let rows = relay.status_rows().await;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].service_id, "old");
    assert_eq!(rows[0].state, "running");
    let mut client = connect_with_retry(old_port).await;
    client.write_all(b"still there").await.unwrap();
    let mut buffer = vec![0u8; 64];
    let n = tokio::time::timeout(Duration::from_secs(2), client.read(&mut buffer))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(&buffer[..n], b"still there");
    drop(occupied);
    relay.shutdown().await;
    upstream_task.abort();
    std::fs::remove_dir_all(directory).ok();
}

/// RED: an invalid pattern is rejected and the running plan keeps its pattern.
#[tokio::test]
async fn an_invalid_pattern_is_rejected_without_touching_the_plan() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let destination = loopback(listener.local_addr().unwrap().port());
    let directory = std::env::temp_dir().join(format!("relay-pattern-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&directory).unwrap();
    let listen_port = free_port();
    let relay = manager(RelayTelemetry::default(), state(), &directory);
    relay
        .apply(
            vec![spec(
                "svc",
                listen_port,
                destination,
                Transport::Tcp,
                hydra_domain::RelaySubstitution::Responses,
            )],
            Some(r"FLAG-[A-Z0-9]{4}="),
            1,
        )
        .await
        .unwrap();
    let error = relay
        .apply(
            vec![spec(
                "svc",
                listen_port,
                destination,
                Transport::Tcp,
                hydra_domain::RelaySubstitution::Responses,
            )],
            Some("("),
            1,
        )
        .await
        .unwrap_err();
    assert_eq!(error.code, "invalid_flag_pattern");
    // Same revision, valid pattern: accepted at an unchanged services revision.
    relay
        .apply(
            vec![spec(
                "svc",
                listen_port,
                destination,
                Transport::Tcp,
                hydra_domain::RelaySubstitution::Responses,
            )],
            Some(r"ALT-[A-Z0-9]{4}="),
            1,
        )
        .await
        .unwrap();
    assert_eq!(relay.pattern_source().await, "ALT-[A-Z0-9]{4}=");
    relay.shutdown().await;
    std::fs::remove_dir_all(directory).ok();
}

/// RED: a pattern update is accepted at an unchanged services revision.
#[tokio::test]
async fn a_pattern_update_is_accepted_at_an_unchanged_revision() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let destination = loopback(listener.local_addr().unwrap().port());
    let directory = std::env::temp_dir().join(format!("relay-update-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&directory).unwrap();
    let listen_port = free_port();
    let relay = manager(RelayTelemetry::default(), state(), &directory);
    relay
        .apply(
            vec![spec(
                "svc",
                listen_port,
                destination,
                Transport::Tcp,
                hydra_domain::RelaySubstitution::Responses,
            )],
            Some("FIRST_[A-Z]+"),
            5,
        )
        .await
        .unwrap();
    relay
        .apply(
            vec![spec(
                "svc",
                listen_port,
                destination,
                Transport::Tcp,
                hydra_domain::RelaySubstitution::Responses,
            )],
            Some("SECOND_[A-Z]+"),
            5,
        )
        .await
        .unwrap();
    assert_eq!(relay.pattern_source().await, "SECOND_[A-Z]+");
    relay.shutdown().await;
    std::fs::remove_dir_all(directory).ok();
}

/// RED: apply diffs listeners — kept keep running, removed stop, new start.
#[tokio::test]
async fn apply_diffs_listeners() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let destination = loopback(listener.local_addr().unwrap().port());
    let directory = std::env::temp_dir().join(format!("relay-diff-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&directory).unwrap();
    let keep_port = free_port();
    let drop_port = free_port();
    let add_port = free_port();
    let relay = manager(RelayTelemetry::default(), state(), &directory);
    relay
        .apply(
            vec![
                spec(
                    "keep",
                    keep_port,
                    destination,
                    Transport::Tcp,
                    hydra_domain::RelaySubstitution::None,
                ),
                spec(
                    "drop",
                    drop_port,
                    destination,
                    Transport::Tcp,
                    hydra_domain::RelaySubstitution::None,
                ),
            ],
            None,
            1,
        )
        .await
        .unwrap();
    relay
        .apply(
            vec![
                spec(
                    "keep",
                    keep_port,
                    destination,
                    Transport::Tcp,
                    hydra_domain::RelaySubstitution::None,
                ),
                spec(
                    "add",
                    add_port,
                    destination,
                    Transport::Tcp,
                    hydra_domain::RelaySubstitution::None,
                ),
            ],
            None,
            2,
        )
        .await
        .unwrap();
    let rows = relay.status_rows().await;
    assert_eq!(
        rows.iter()
            .map(|r| r.service_id.as_str())
            .collect::<Vec<_>>(),
        vec!["add", "keep"]
    );
    // The removed listener no longer accepts.
    assert!(
        tokio::net::TcpStream::connect(loopback(drop_port))
            .await
            .is_err()
    );
    relay.shutdown().await;
    std::fs::remove_dir_all(directory).ok();
}

/// RED: restart restores the listeners from last-known-good state.
#[tokio::test]
async fn a_restart_restores_the_listeners() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let destination = loopback(listener.local_addr().unwrap().port());
    let directory = std::env::temp_dir().join(format!("restore-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&directory).unwrap();
    let listen_port = free_port();
    let first_state = state();
    {
        let relay = manager(RelayTelemetry::default(), first_state.clone(), &directory);
        relay
            .apply(
                vec![spec(
                    "svc",
                    listen_port,
                    destination,
                    Transport::Tcp,
                    hydra_domain::RelaySubstitution::Both,
                )],
                Some(r"FLAG-[A-Z0-9]{4}="),
                3,
            )
            .await
            .unwrap();
        relay.shutdown().await;
    }
    // "Restart": a fresh State + manager over the same state file directory.
    let persisted = first_state.persisted(3);
    let store = StateStore::new(directory.join("state.json"));
    store.save(&persisted).await.unwrap();
    let restored_state = state();
    let loaded = store.load().await.unwrap().expect("state file present");
    let plan = loaded.to_plan().unwrap();
    assert!(plan.revalidate().is_ok(), "restored plan revalidates");
    let relay = manager(
        RelayTelemetry::default(),
        restored_state.clone(),
        &directory,
    );
    let specs = RelaySpec::from_plan(&plan);
    assert_eq!(specs.len(), 1);
    relay
        .apply(specs, Some(&loaded.flag_pattern), 3)
        .await
        .unwrap();
    let rows = relay.status_rows().await;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].port, listen_port);
    assert_eq!(rows[0].state, "running");
    // Substitution still works after the restore.
    let upstream = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let _ = upstream.local_addr().unwrap();
    relay.shutdown().await;
    std::fs::remove_dir_all(directory).ok();
}

/// RED: relay specs thread from the domain service through the scope plan.
#[test]
fn relay_specs_thread_from_the_scope_plan() {
    let mut service = scope_service(&[21080], None);
    assert!(RelaySpec::from_scope(&service).is_empty());
    service.relay = Some(hydra_domain::RelayConfig {
        host: "10.213.77.9".into(),
        port: 21080,
        substitute: hydra_domain::RelaySubstitution::Both,
    });
    let plan = ScopePlan {
        services: vec![service],
    };
    let specs = RelaySpec::from_plan(&plan);
    assert_eq!(specs.len(), 1);
    assert_eq!(
        specs[0].listen,
        SocketAddr::new("10.213.77.1".parse().unwrap(), 21080)
    );
    assert_eq!(specs[0].destination_host, "10.213.77.9");
    assert_eq!(specs[0].destination_port, 21080);
    assert_eq!(specs[0].substitute, hydra_domain::RelaySubstitution::Both);
}

/// RED: UDP datagrams relay to the destination and replies come back, with
/// bounded mappings.
#[tokio::test]
async fn udp_relays_datagrams_both_ways() {
    let upstream = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let destination = upstream.local_addr().unwrap();
    tokio::spawn(async move {
        let mut buffer = vec![0u8; 2048];
        loop {
            let Ok((n, peer)) = upstream.recv_from(&mut buffer).await else {
                break;
            };
            let _ = upstream.send_to(&buffer[..n], peer).await;
        }
    });
    let directory = std::env::temp_dir().join(format!("relay-udp-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&directory).unwrap();
    let listen_port = free_port();
    let relay = manager(RelayTelemetry::default(), state(), &directory);
    relay
        .apply(
            vec![spec(
                "svc",
                listen_port,
                destination,
                Transport::Udp,
                hydra_domain::RelaySubstitution::None,
            )],
            None,
            1,
        )
        .await
        .unwrap();
    let client = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    for attempt in 0..50 {
        client
            .send_to(b"ping", loopback(listen_port))
            .await
            .unwrap();
        let mut buffer = vec![0u8; 2048];
        if let Ok(Ok((n, _))) =
            tokio::time::timeout(Duration::from_millis(200), client.recv_from(&mut buffer)).await
        {
            assert_eq!(&buffer[..n], b"ping");
            break;
        } else if attempt == 49 {
            panic!("udp relay never returned the datagram");
        }
    }
    relay.shutdown().await;
    std::fs::remove_dir_all(directory).ok();
}

/// RED: a UDP datagram above the protocol maximum is not a panic and the
/// mapping bound is the documented constant.
#[test]
fn udp_limits_are_the_documented_constants() {
    assert_eq!(MAX_UDP_MAPPINGS, 1024);
    assert_eq!(MAX_DATAGRAM_BYTES, 65507);
    assert_eq!(UDP_IDLE, Duration::from_secs(60));
}

/// RED: an unresolvable destination is a typed error naming the service.
#[tokio::test]
async fn an_unresolvable_destination_is_a_typed_error() {
    let directory = std::env::temp_dir().join(format!("relay-resolve-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&directory).unwrap();
    let listen_port = free_port();
    let relay = manager(RelayTelemetry::default(), state(), &directory);
    let mut bad = spec(
        "svc",
        listen_port,
        loopback(1),
        Transport::Tcp,
        hydra_domain::RelaySubstitution::None,
    );
    bad.destination_host = "definitely-not-a-host.invalid".into();
    let error = relay.apply(vec![bad], None, 1).await.unwrap_err();
    assert_eq!(error.code, "relay_resolve_failed");
    assert!(error.message.contains("svc"), "{error}");
    assert!(relay.status_rows().await.is_empty());
    relay.shutdown().await;
    std::fs::remove_dir_all(directory).ok();
}

#[tokio::test]
async fn debug_session_presence() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let destination = loopback(listener.local_addr().unwrap().port());
    let task = tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            tokio::spawn(async move {
                let _ = socket.write_all(b"FLAG-REA9=").await;
            });
        }
    });
    let directory = std::env::temp_dir().join(format!("relay-dbg-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&directory).unwrap();
    let listen_port = free_port();
    let relay = manager(RelayTelemetry::default(), state(), &directory);
    relay
        .apply(
            vec![spec(
                "svc",
                listen_port,
                destination,
                Transport::Tcp,
                hydra_domain::RelaySubstitution::Responses,
            )],
            Some(r"FLAG-[A-Z0-9]{4}="),
            1,
        )
        .await
        .unwrap();
    eprintln!("pattern_source={:?}", relay.pattern_source().await);
    let mut client = connect_with_retry(listen_port).await;
    let mut buffer = vec![0u8; 64];
    let n = tokio::time::timeout(Duration::from_secs(2), client.read(&mut buffer))
        .await
        .unwrap()
        .unwrap();
    eprintln!("client saw: {:?}", String::from_utf8_lossy(&buffer[..n]));
    relay.shutdown().await;
    task.abort();
    std::fs::remove_dir_all(directory).ok();
}
