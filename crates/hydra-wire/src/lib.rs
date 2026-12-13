//! Only this crate compiles the canonical protobuf contract.
//!
//! The single canonical package (`hydra.guard.v1`) is included at the module nesting its
//! `package` statement names. 2026-12-12: the proxy data plane was removed and the shared
//! types moved into `guard.proto`; the flat `v1` re-export keeps every existing
//! `hydra_wire::v1::…` call site working.
#[allow(clippy::result_large_err)] // tonic 0.12 generated signatures use tonic::Status.
#[allow(clippy::large_enum_variant)] // generated Event.payload gains the bounded CaptureMessage
pub mod hydra {
    #[allow(clippy::result_large_err)]
    pub mod guard {
        pub mod v1 {
            tonic::include_proto!("hydra.guard.v1");
        }
    }
}

/// Canonical package, re-exported at the historical flat path (`hydra_wire::v1`).
pub use hydra::guard::v1;
/// Guard package, re-exported for convenience.
pub use hydra::guard::v1 as guard;

/// Maximum raw-bytes page one `GetCaptureBody` diagnostics call may carry.
///
/// Shared by both sides of the diagnostics socket so paging always works: the
/// Guard refuses larger pages and Core never asks for one. The bound keeps a
/// full page plus reply metadata strictly inside the diagnostics encoding
/// limit, so a whole-packet capture (a preview up to 64 KiB) is served in
/// chunks instead of failing every read of a large message.
pub const DIAGNOSTICS_BODY_CHUNK: u32 = 32 * 1024;

pub mod capture;
pub mod mirror;
use hydra_domain::{
    Backend, BackendKind, GuardBackend, InspectionMode, Service, ServiceSnapshot, Transport,
    UnavailablePolicy,
};

impl From<&Backend> for v1::ServiceBackend {
    fn from(backend: &Backend) -> Self {
        let mode = |mode: Option<InspectionMode>| match mode {
            None => v1::InspectionMode::Unspecified as i32,
            Some(InspectionMode::Observe) => v1::InspectionMode::Observe as i32,
            Some(InspectionMode::Shadow) => v1::InspectionMode::Shadow as i32,
            Some(InspectionMode::Fast) => v1::InspectionMode::Fast as i32,
            Some(InspectionMode::StrictResponse) => v1::InspectionMode::StrictResponse as i32,
            Some(InspectionMode::Inline) => v1::InspectionMode::Inline as i32,
        };
        Self {
            kind: match backend.kind() {
                BackendKind::Guard => v1::BackendKind::Guard as i32,
            },
            inspection_mode: mode(backend.inspection_mode()),
            guard: backend.guard().map(|guard| v1::GuardScope {
                interfaces: guard.interfaces.clone(),
                local_addresses: guard
                    .local_addresses
                    .iter()
                    .map(ToString::to_string)
                    .collect(),
                service_ports: guard.service_ports.iter().map(|p| u32::from(*p)).collect(),
                on_unavailable: match guard.on_unavailable {
                    UnavailablePolicy::Allow => v1::UnavailablePolicy::Allow as i32,
                    UnavailablePolicy::Deny => v1::UnavailablePolicy::Deny as i32,
                },
            }),
        }
    }
}

impl TryFrom<&v1::ServiceBackend> for Backend {
    type Error = String;
    fn try_from(backend: &v1::ServiceBackend) -> Result<Self, String> {
        let mode = match v1::InspectionMode::try_from(backend.inspection_mode) {
            Ok(v1::InspectionMode::Unspecified) => None,
            Ok(v1::InspectionMode::Observe) => Some(InspectionMode::Observe),
            Ok(v1::InspectionMode::Shadow) => Some(InspectionMode::Shadow),
            Ok(v1::InspectionMode::Fast) => Some(InspectionMode::Fast),
            Ok(v1::InspectionMode::StrictResponse) => Some(InspectionMode::StrictResponse),
            Ok(v1::InspectionMode::Inline) => Some(InspectionMode::Inline),
            Err(_) => return Err("invalid inspection mode".into()),
        };
        match v1::BackendKind::try_from(backend.kind) {
            // An absent kind used to mean the legacy proxy backend; the strict
            // contract requires the backend, so absence is a refusal.
            Ok(v1::BackendKind::Unspecified) => Err("service backend is required".into()),
            Ok(v1::BackendKind::Guard) => {
                let scope = backend
                    .guard
                    .as_ref()
                    .ok_or("guard backend requires a guard scope")?;
                let mut local_addresses = Vec::with_capacity(scope.local_addresses.len());
                for address in &scope.local_addresses {
                    local_addresses.push(
                        address
                            .parse()
                            .map_err(|_| "invalid guard local address".to_string())?,
                    );
                }
                let mut service_ports = Vec::with_capacity(scope.service_ports.len());
                for port in &scope.service_ports {
                    service_ports.push(
                        u16::try_from(*port)
                            .map_err(|_| "invalid guard service port".to_string())?,
                    );
                }
                Ok(Backend::Guard(GuardBackend {
                    interfaces: scope.interfaces.clone(),
                    local_addresses,
                    service_ports,
                    inspection_mode: mode,
                    on_unavailable: match v1::UnavailablePolicy::try_from(scope.on_unavailable) {
                        Ok(v1::UnavailablePolicy::Unspecified | v1::UnavailablePolicy::Allow) => {
                            UnavailablePolicy::Allow
                        }
                        Ok(v1::UnavailablePolicy::Deny) => UnavailablePolicy::Deny,
                        Err(_) => return Err("invalid guard unavailable policy".into()),
                    },
                }))
            }
            Err(_) => Err("invalid backend kind".into()),
        }
    }
}

/// Convert a domain relay destination into its additive wire shape. The domain
/// validator has already bounded every value; this conversion is total.
pub fn relay_to_proto(relay: &hydra_domain::RelayConfig) -> v1::RelayConfig {
    v1::RelayConfig {
        host: relay.host.clone(),
        port: u32::from(relay.port),
        substitute: match relay.substitute {
            hydra_domain::RelaySubstitution::None => v1::FlagSubstitution::None as i32,
            hydra_domain::RelaySubstitution::Responses => v1::FlagSubstitution::Responses as i32,
            hydra_domain::RelaySubstitution::Both => v1::FlagSubstitution::Both as i32,
        },
    }
}

/// Convert an additive wire relay destination back into the domain shape.
/// Unknown substitutions are errors; the wire's `UNSPECIFIED` behaves as the
/// documented default (responses). Limits are re-validated by the domain
/// validator, never trusted from the wire.
pub fn relay_from_proto(relay: &v1::RelayConfig) -> Result<hydra_domain::RelayConfig, String> {
    let substitute = match v1::FlagSubstitution::try_from(relay.substitute) {
        Ok(v1::FlagSubstitution::Unspecified | v1::FlagSubstitution::Responses) => {
            hydra_domain::RelaySubstitution::Responses
        }
        Ok(v1::FlagSubstitution::None) => hydra_domain::RelaySubstitution::None,
        Ok(v1::FlagSubstitution::Both) => hydra_domain::RelaySubstitution::Both,
        Err(_) => return Err("invalid relay substitution".into()),
    };
    Ok(hydra_domain::RelayConfig {
        host: relay.host.clone(),
        port: u16::try_from(relay.port).map_err(|_| "invalid relay port".to_string())?,
        substitute,
    })
}

impl From<&ServiceSnapshot> for v1::ApplyServiceSnapshotRequest {
    fn from(s: &ServiceSnapshot) -> Self {
        Self {
            revision: s.revision,
            services: s
                .services
                .iter()
                .map(|s| v1::ServiceConfig {
                    id: s.id.clone(),
                    transport: match s.transport {
                        Transport::Tcp => 1,
                        Transport::Udp => 2,
                    },
                    protocol_id: s.protocol_id.clone(),
                    enabled: s.enabled,
                    retain_history: s.retain_history,
                    backend: Some((&s.backend).into()),
                    framing: s.framing.as_ref().map(framing_to_proto),
                    relay: s.relay.as_ref().map(relay_to_proto),
                })
                .collect(),
            ..Default::default()
        }
    }
}

/// Convert a domain framing profile into its additive wire shape. The domain
/// validator has already bounded every parameter; this conversion is total.
pub fn framing_to_proto(profile: &hydra_domain::FramingProfile) -> v1::FramingParams {
    use hydra_domain::Framing;
    let kind = match &profile.framing {
        Framing::Delimiter { delimiter } => {
            v1::framing_params::Kind::Delimiter(v1::framing_params::Delimiter {
                delimiter: delimiter.clone(),
            })
        }
        Framing::FixedSize { size } => {
            v1::framing_params::Kind::FixedSize(v1::framing_params::FixedSize {
                size: u32::try_from(*size).unwrap_or(u32::MAX),
            })
        }
        Framing::LengthPrefix {
            offset,
            width,
            little_endian,
            includes_header,
        } => v1::framing_params::Kind::LengthPrefix(v1::framing_params::LengthPrefix {
            offset: u32::try_from(*offset).unwrap_or(u32::MAX),
            width: u32::try_from(*width).unwrap_or(u32::MAX),
            little_endian: *little_endian,
            includes_header: *includes_header,
        }),
        Framing::Raw => v1::framing_params::Kind::Delimiter(v1::framing_params::Delimiter {
            delimiter: vec![0],
        }),
    };
    v1::FramingParams {
        kind: Some(kind),
        max_frame: u32::try_from(profile.max_frame).unwrap_or(u32::MAX),
    }
}

/// Convert an additive wire framing parameter set back into the domain shape.
/// Unknown or absent kinds are errors; limits are re-validated by the domain
/// validator, never trusted from the wire.
pub fn framing_from_proto(
    params: &v1::FramingParams,
) -> Result<hydra_domain::FramingProfile, String> {
    use hydra_domain::{Framing, FramingProfile};
    let framing = match params.kind.as_ref() {
        Some(v1::framing_params::Kind::Delimiter(delimiter)) => Framing::Delimiter {
            delimiter: delimiter.delimiter.clone(),
        },
        Some(v1::framing_params::Kind::FixedSize(size)) => Framing::FixedSize {
            size: usize::try_from(size.size).map_err(|_| "invalid framing size".to_string())?,
        },
        Some(v1::framing_params::Kind::LengthPrefix(prefix)) => Framing::LengthPrefix {
            offset: usize::try_from(prefix.offset)
                .map_err(|_| "invalid framing offset".to_string())?,
            width: usize::try_from(prefix.width)
                .map_err(|_| "invalid framing width".to_string())?,
            little_endian: prefix.little_endian,
            includes_header: prefix.includes_header,
        },
        None => return Err("framing parameters require a framing kind".into()),
    };
    Ok(FramingProfile {
        framing,
        max_frame: usize::try_from(params.max_frame)
            .map_err(|_| "invalid framing max_frame".to_string())?,
    })
}
impl TryFrom<&v1::ApplyServiceSnapshotRequest> for ServiceSnapshot {
    type Error = String;
    fn try_from(r: &v1::ApplyServiceSnapshotRequest) -> Result<Self, String> {
        let services = r
            .services
            .iter()
            .map(|s| {
                Ok(Service {
                    backend: match s.backend.as_ref() {
                        Some(backend) => Backend::try_from(backend)?,
                        None => return Err("service backend is required".into()),
                    },
                    id: s.id.clone(),
                    transport: match s.transport {
                        1 => Transport::Tcp,
                        2 => Transport::Udp,
                        _ => return Err("invalid transport".into()),
                    },
                    protocol_id: s.protocol_id.clone(),
                    enabled: s.enabled,
                    retain_history: s.retain_history,
                    framing: s.framing.as_ref().map(framing_from_proto).transpose()?,
                    relay: match s.relay.as_ref() {
                        Some(relay) => Some(relay_from_proto(relay)?),
                        None => None,
                    },
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        let snapshot = Self {
            revision: r.revision,
            services,
        };
        snapshot.validate()?;
        Ok(snapshot)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_unknown_transport() {
        let r = v1::ApplyServiceSnapshotRequest {
            services: vec![v1::ServiceConfig {
                transport: 99,
                ..Default::default()
            }],
            ..Default::default()
        };
        assert!(ServiceSnapshot::try_from(&r).is_err());
    }
    #[test]
    fn missing_backend_is_refused() {
        let wire = v1::ApplyServiceSnapshotRequest {
            revision: 1,
            services: vec![v1::ServiceConfig {
                id: "svc".into(),
                transport: 1,
                protocol_id: "raw".into(),
                enabled: true,
                retain_history: true,
                backend: None,
                ..Default::default()
            }],
            ..Default::default()
        };
        let error = ServiceSnapshot::try_from(&wire).unwrap_err();
        assert!(error.contains("backend is required"), "{error}");
    }
    #[test]
    fn snapshot_round_trip() {
        let snapshot = ServiceSnapshot::default();
        assert_eq!(
            ServiceSnapshot::try_from(&v1::ApplyServiceSnapshotRequest::from(&snapshot)).unwrap(),
            snapshot
        );
    }

    /// RED (task 12): the additive framing parameters survive the wire round
    /// trip for all three framing decoder profiles, and a legacy service
    /// without the field keeps working.
    #[test]
    fn framing_parameters_round_trip_through_the_wire() {
        for profile in [
            hydra_domain::FramingProfile {
                framing: hydra_domain::Framing::Delimiter {
                    delimiter: b"\r\n".to_vec(),
                },
                max_frame: 8192,
            },
            hydra_domain::FramingProfile {
                framing: hydra_domain::Framing::FixedSize { size: 64 },
                max_frame: 1024,
            },
            hydra_domain::FramingProfile {
                framing: hydra_domain::Framing::LengthPrefix {
                    offset: 1,
                    width: 2,
                    little_endian: true,
                    includes_header: false,
                },
                max_frame: 512,
            },
        ] {
            let snapshot = ServiceSnapshot {
                revision: 9,
                services: vec![Service {
                    protocol_id: profile.kind().unwrap().to_string(),
                    framing: Some(profile.clone()),
                    ..serde_json::from_value(serde_json::json!({
                        "backend": {
                            "kind": "guard",
                            "interfaces": ["lab0"],
                            "local_addresses": ["192.0.2.10"],
                            "service_ports": [8080],
                            "inspection_mode": "observe"
                        },
                        "id": "svc",
                        "transport": "tcp",
                        "enabled": true,
                        "retain_history": true
                    }))
                    .unwrap()
                }],
            };
            let wire = v1::ApplyServiceSnapshotRequest::from(&snapshot);
            assert!(wire.services[0].framing.is_some(), "{profile:?}");
            let decoded = ServiceSnapshot::try_from(&wire).unwrap();
            assert_eq!(decoded.services[0].framing, Some(profile));
        }
        // A legacy service has no framing field on the wire and keeps working.
        let legacy = ServiceSnapshot::default();
        let wire = v1::ApplyServiceSnapshotRequest::from(&legacy);
        assert!(wire.services.is_empty());
        let single = ServiceSnapshot {
            revision: 1,
            services: vec![
                serde_json::from_value(serde_json::json!({
                    "backend": {
                        "kind": "guard",
                        "interfaces": ["lab0"],
                        "local_addresses": ["192.0.2.10"],
                        "service_ports": [8080],
                        "inspection_mode": "observe"
                    },
                    "id": "svc",
                    "transport": "tcp",
                    "protocol_id": "utf8",
                    "enabled": true,
                    "retain_history": true
                }))
                .unwrap(),
            ],
        };
        let wire = v1::ApplyServiceSnapshotRequest::from(&single);
        assert!(wire.services[0].framing.is_none());
        assert_eq!(ServiceSnapshot::try_from(&wire).unwrap(), single);
    }

    /// RED: framing parameters without a framing kind are refused on the wire,
    /// never silently mapped to some default profile.
    #[test]
    fn framing_parameters_without_a_kind_are_refused() {
        let wire = v1::ApplyServiceSnapshotRequest {
            revision: 1,
            services: vec![v1::ServiceConfig {
                id: "svc".into(),
                transport: 1,
                protocol_id: "delimiter".into(),
                enabled: true,
                retain_history: true,
                backend: Some(v1::ServiceBackend {
                    kind: v1::BackendKind::Guard as i32,
                    inspection_mode: v1::InspectionMode::Observe as i32,
                    guard: Some(v1::GuardScope {
                        interfaces: vec!["lab0".into()],
                        local_addresses: vec!["192.0.2.10".into()],
                        service_ports: vec![8080],
                        on_unavailable: v1::UnavailablePolicy::Allow as i32,
                    }),
                }),
                framing: Some(v1::FramingParams {
                    kind: None,
                    max_frame: 8192,
                }),
                relay: None,
            }],
            ..Default::default()
        };
        let error = ServiceSnapshot::try_from(&wire).unwrap_err();
        assert!(error.contains("framing kind"), "{error}");
    }

    #[test]
    fn service_history_setting_survives_protobuf_snapshot_round_trip() {
        let snapshot: ServiceSnapshot = serde_json::from_value(serde_json::json!({
            "revision": 7,
            "services": [{
                "id": "svc",
                "transport": "tcp",
                "protocol_id": "raw",
                "enabled": true,
                "retain_history": false,
                "backend": {
                    "kind": "guard",
                    "interfaces": ["lab0"],
                    "local_addresses": ["192.0.2.10"],
                    "service_ports": [8080],
                    "inspection_mode": "observe"
                }
            }]
        }))
        .unwrap();
        let wire = v1::ApplyServiceSnapshotRequest::from(&snapshot);
        let decoded = ServiceSnapshot::try_from(&wire).unwrap();
        assert_eq!(decoded, snapshot);
    }

    /// RED (DECISIONS065): an additive relay destination survives the wire
    /// round trip, the wire's UNSPECIFIED substitution behaves as responses,
    /// an unknown substitution is refused, and a legacy service without the
    /// field keeps working.
    #[test]
    fn relay_destination_round_trips_through_the_wire() {
        let service_with = |relay: Option<hydra_domain::RelayConfig>| ServiceSnapshot {
            revision: 3,
            services: vec![Service {
                relay,
                ..serde_json::from_value(serde_json::json!({
                    "backend": {
                        "kind": "guard",
                        "interfaces": ["lab0"],
                        "local_addresses": ["192.0.2.10"],
                        "service_ports": [8080],
                        "inspection_mode": "observe"
                    },
                    "id": "svc",
                    "transport": "tcp",
                    "enabled": true,
                    "retain_history": true
                }))
                .unwrap()
            }],
        };
        for substitute in [
            hydra_domain::RelaySubstitution::None,
            hydra_domain::RelaySubstitution::Responses,
            hydra_domain::RelaySubstitution::Both,
        ] {
            let snapshot = service_with(Some(hydra_domain::RelayConfig {
                host: "10.213.77.9".into(),
                port: 21080,
                substitute,
            }));
            let wire = v1::ApplyServiceSnapshotRequest::from(&snapshot);
            let wire_relay = wire.services[0].relay.as_ref().expect("relay on the wire");
            assert_eq!(wire_relay.host, "10.213.77.9");
            assert_eq!(wire_relay.port, 21080);
            let decoded = ServiceSnapshot::try_from(&wire).unwrap();
            assert_eq!(decoded, snapshot, "{substitute:?}");
        }
        // UNSPECIFIED decodes to the documented default (responses) and encodes
        // back as RESPONSES.
        let unspecified = v1::ApplyServiceSnapshotRequest {
            revision: 1,
            services: vec![v1::ServiceConfig {
                id: "svc".into(),
                transport: 1,
                protocol_id: "raw".into(),
                enabled: true,
                retain_history: true,
                backend: Some(v1::ServiceBackend {
                    kind: v1::BackendKind::Guard as i32,
                    inspection_mode: v1::InspectionMode::Observe as i32,
                    guard: Some(v1::GuardScope {
                        interfaces: vec!["lab0".into()],
                        local_addresses: vec!["192.0.2.10".into()],
                        service_ports: vec![8080],
                        on_unavailable: v1::UnavailablePolicy::Allow as i32,
                    }),
                }),
                relay: Some(v1::RelayConfig {
                    host: "dest".into(),
                    port: 8080,
                    substitute: v1::FlagSubstitution::Unspecified as i32,
                }),
                ..Default::default()
            }],
            ..Default::default()
        };
        let decoded = ServiceSnapshot::try_from(&unspecified).unwrap();
        assert_eq!(
            decoded.services[0].relay.as_ref().unwrap().substitute,
            hydra_domain::RelaySubstitution::Responses
        );
        // Unknown substitution value: refused, never mapped to a default.
        let bad = v1::ApplyServiceSnapshotRequest {
            services: vec![v1::ServiceConfig {
                relay: Some(v1::RelayConfig {
                    host: "dest".into(),
                    port: 8080,
                    substitute: 99,
                }),
                ..unspecified.services[0].clone()
            }],
            ..unspecified
        };
        let error = ServiceSnapshot::try_from(&bad).unwrap_err();
        assert!(error.contains("substitution"), "{error}");
        // A legacy snapshot without relay keeps working.
        let legacy = service_with(None);
        let wire = v1::ApplyServiceSnapshotRequest::from(&legacy);
        assert!(wire.services[0].relay.is_none());
        assert_eq!(ServiceSnapshot::try_from(&wire).unwrap(), legacy);
    }

    #[test]
    fn absent_backend_field_is_refused_on_the_wire() {
        let wire = v1::ApplyServiceSnapshotRequest {
            revision: 1,
            services: vec![v1::ServiceConfig {
                id: "svc".into(),
                transport: 1,
                protocol_id: "raw".into(),
                enabled: true,
                retain_history: true,
                ..Default::default()
            }],
            ..Default::default()
        };
        assert!(
            wire.services[0].backend.is_none(),
            "proto default is absent"
        );
        let error = ServiceSnapshot::try_from(&wire).unwrap_err();
        assert!(error.contains("backend is required"), "{error}");
    }

    #[test]
    fn guard_backend_round_trips() {
        let wire = v1::ApplyServiceSnapshotRequest {
            revision: 1,
            services: vec![v1::ServiceConfig {
                id: "game".into(),
                transport: 1,
                protocol_id: "raw".into(),
                enabled: true,
                retain_history: true,
                backend: Some(v1::ServiceBackend {
                    kind: v1::BackendKind::Guard as i32,
                    inspection_mode: v1::InspectionMode::Observe as i32,
                    guard: Some(v1::GuardScope {
                        interfaces: vec!["lab0".into()],
                        local_addresses: vec!["192.0.2.10".into()],
                        service_ports: vec![8080],
                        on_unavailable: v1::UnavailablePolicy::Allow as i32,
                    }),
                }),
                ..Default::default()
            }],
            ..Default::default()
        };
        let decoded = ServiceSnapshot::try_from(&wire).unwrap();
        assert_eq!(
            decoded.services[0].backend_kind(),
            hydra_domain::BackendKind::Guard
        );
        assert_eq!(
            v1::ApplyServiceSnapshotRequest::from(&decoded),
            wire,
            "guard scope must survive the wire round trip"
        );
    }

    #[test]
    fn strict_response_is_refused_on_the_wire() {
        let wire = v1::ApplyServiceSnapshotRequest {
            revision: 1,
            services: vec![v1::ServiceConfig {
                id: "game".into(),
                transport: 1,
                protocol_id: "raw".into(),
                enabled: true,
                retain_history: true,
                backend: Some(v1::ServiceBackend {
                    kind: v1::BackendKind::Guard as i32,
                    inspection_mode: v1::InspectionMode::StrictResponse as i32,
                    guard: Some(v1::GuardScope {
                        interfaces: vec!["lab0".into()],
                        local_addresses: vec!["192.0.2.10".into()],
                        service_ports: vec![8080],
                        on_unavailable: v1::UnavailablePolicy::Allow as i32,
                    }),
                }),
                ..Default::default()
            }],
            ..Default::default()
        };
        let error = ServiceSnapshot::try_from(&wire).unwrap_err();
        assert!(error.contains("unavailable"), "unhelpful error: {error}");
    }
}

pub mod rules;
