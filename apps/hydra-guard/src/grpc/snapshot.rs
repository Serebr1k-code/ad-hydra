//! Snapshot validation shared by the control handler and tests.
//!
//! A Core snapshot is untrusted input even though it arrives over a protected
//! socket: it is revalidated against the domain model, then against Guard's
//! implemented capability, then translated into an attach plan. Nothing is
//! widened or downgraded.

use crate::config::scope::{ScopePlan, validate_scope};
use crate::enforcement::{AttachPlan, Mode};
use hydra_domain::ServiceSnapshot;
use hydra_wire::v1;
use std::collections::HashMap;

/// A snapshot that passed both the domain validator and Guard's capability gate.
///
/// It carries the validated `ScopePlan` only; the concrete `AttachPlan` (with a
/// resolved interface index) is built by `single_attach` once the supervisor has
/// resolved the interface, so validation never depends on a live interface.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ValidatedSnapshot {
    pub revision: u64,
    pub plan: ScopePlan,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Rejection {
    pub code: &'static str,
    pub message: String,
}

impl Rejection {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl std::fmt::Display for Rejection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

/// Convert a wire snapshot into the domain model, then run both validators.
///
/// `revision` must match the request revision; a mismatch is refused instead of
/// applying a snapshot under the wrong revision.
pub fn validate_request(
    request: &v1::ApplyServiceSnapshotRequest,
    inline_available: bool,
) -> Result<ValidatedSnapshot, Rejection> {
    if request.revision == 0 {
        return Err(Rejection::new(
            "invalid_revision",
            "snapshot revision must be at least 1",
        ));
    }
    // One conversion owns the wire→domain mapping and runs the domain
    // validator; Guard never re-implements service validation.
    let snapshot = ServiceSnapshot::try_from(request)
        .map_err(|error| Rejection::new("invalid_snapshot", error))?;
    // Guard-specific capability gate: refuse a mode/topology it cannot honour.
    // Modes other than OBSERVE/INLINE are refused with a typed code, so a
    // validated plan never silently downgrades a requested mode.
    let plan = validate_scope(&snapshot, inline_available)
        .map_err(|rejection| Rejection::new(rejection.code, rejection.message))?;
    Ok(ValidatedSnapshot {
        revision: snapshot.revision,
        plan,
    })
}

/// Validate a domain snapshot (for example the startup `[snapshot]` block).
///
/// A non-empty snapshot must carry a real revision; the same domain and
/// capability validators run as for a Core request.
pub fn validate_domain(
    snapshot: &ServiceSnapshot,
    inline_available: bool,
) -> Result<ValidatedSnapshot, Rejection> {
    if !snapshot.services.is_empty() && snapshot.revision == 0 {
        return Err(Rejection::new(
            "invalid_revision",
            "a configured snapshot must carry a revision of at least 1",
        ));
    }
    snapshot
        .validate()
        .map_err(|error| Rejection::new("invalid_snapshot", error))?;
    let plan = validate_scope(snapshot, inline_available)
        .map_err(|rejection| Rejection::new(rejection.code, rejection.message))?;
    Ok(ValidatedSnapshot {
        revision: snapshot.revision,
        plan,
    })
}

/// Build the single attach plan the first slice can hold.
///
/// Multiple services/interfaces are already refused by `validate_scope`; this
/// resolves the one service's interface to a kernel index (injected so the
/// caller owns the lookup) and produces the plan the kernel actually applies.
pub fn single_attach(
    validated: &ValidatedSnapshot,
    ifindices: &HashMap<String, u32>,
) -> Result<AttachPlan, Rejection> {
    let service = match validated.plan.services.as_slice() {
        [] => {
            return Err(Rejection::new(
                "empty_scope",
                "an attach plan requires at least one enabled service",
            ));
        }
        [service] => service,
        _ => {
            return Err(Rejection::new(
                "unsupported_scope",
                "the first Guard slice observes exactly one service on one interface",
            ));
        }
    };
    let ifindex = *ifindices.get(&service.interface).ok_or_else(|| {
        Rejection::new(
            "unknown_interface",
            format!(
                "interface {} does not resolve to a kernel index",
                service.interface
            ),
        )
    })?;
    Ok(AttachPlan {
        service_id: service.service_id.clone(),
        interface: service.interface.clone(),
        ifindex,
        local_address: service.local_address,
        ports: service.ports.clone(),
        transport: service.transport,
        mode: if service.inspection_mode == hydra_domain::InspectionMode::Inline {
            Mode::Inline
        } else {
            Mode::Observe
        },
    })
}

/// Canonical content fingerprint of an applied services plan (services, relay
/// and framing). It distinguishes an idempotent re-apply of the applied
/// revision from a different snapshot reusing that revision (the rule
/// snapshot's `revision_conflict` behaviour, applied to services).
///
/// Services are sorted by id and ports normalised so order never matters.
/// Relay services are normalised to the shape the last-known-good restore
/// reconstructs them with (`validate_scope` already fixes their mode to
/// observe; the fail policy is not part of relay enforcement) so the
/// fingerprint is identical across a restart.
pub fn services_fingerprint(plan: &ScopePlan) -> Result<Vec<u8>, String> {
    #[derive(serde::Serialize)]
    struct FingerprintRelay {
        host: String,
        port: u16,
        substitute: &'static str,
    }
    #[derive(serde::Serialize)]
    struct FingerprintService {
        service_id: String,
        transport: String,
        interface: String,
        local_address: String,
        ports: Vec<u16>,
        inspection_mode: String,
        on_unavailable: String,
        decoder: Option<hydra_domain::DecoderSpec>,
        relay: Option<FingerprintRelay>,
    }
    let mut services: Vec<FingerprintService> = plan
        .services
        .iter()
        .map(|service| {
            let relay = service.relay.as_ref().map(|relay| FingerprintRelay {
                host: relay.host.clone(),
                port: relay.port,
                substitute: match relay.substitute {
                    hydra_domain::RelaySubstitution::None => "none",
                    hydra_domain::RelaySubstitution::Responses => "responses",
                    hydra_domain::RelaySubstitution::Both => "both",
                },
            });
            let mut ports = service.ports.clone();
            ports.sort_unstable();
            ports.dedup();
            FingerprintService {
                service_id: service.service_id.clone(),
                transport: service.transport.as_str().into(),
                interface: service.interface.clone(),
                local_address: service.local_address.to_string(),
                ports,
                inspection_mode: if service.is_relay() {
                    hydra_domain::InspectionMode::Observe.as_str().into()
                } else {
                    service.inspection_mode.as_str().into()
                },
                on_unavailable: if service.is_relay() {
                    "allow".into()
                } else {
                    match service.on_unavailable {
                        hydra_domain::UnavailablePolicy::Allow => "allow",
                        hydra_domain::UnavailablePolicy::Deny => "deny",
                    }
                    .into()
                },
                decoder: service.decoder.clone(),
                relay,
            }
        })
        .collect();
    services.sort_by(|a, b| a.service_id.cmp(&b.service_id));
    serde_json::to_vec(&services).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn guard_service(port: u32) -> v1::ServiceConfig {
        v1::ServiceConfig {
            id: format!("svc-{port}"),
            transport: v1::Transport::Tcp as i32,
            enabled: true,
            protocol_id: "raw".into(),
            backend: Some(v1::ServiceBackend {
                kind: v1::BackendKind::Guard as i32,
                inspection_mode: v1::InspectionMode::Observe as i32,
                guard: Some(v1::GuardScope {
                    interfaces: vec!["lab0".into()],
                    local_addresses: vec!["10.213.77.1".into()],
                    service_ports: vec![port],
                    on_unavailable: v1::UnavailablePolicy::Allow as i32,
                }),
            }),
            ..Default::default()
        }
    }

    fn request(revision: u64, services: Vec<v1::ServiceConfig>) -> v1::ApplyServiceSnapshotRequest {
        v1::ApplyServiceSnapshotRequest {
            revision,
            services,
            ..Default::default()
        }
    }

    #[test]
    fn accepts_the_single_veth_observe_snapshot() {
        let validated = validate_request(&request(3, vec![guard_service(21080)]), false).unwrap();
        assert_eq!(validated.revision, 3);
        assert_eq!(validated.plan.services.len(), 1);
        let attach =
            single_attach(&validated, &HashMap::from([("lab0".to_string(), 7u32)])).unwrap();
        assert_eq!(attach.mode, Mode::Observe);
        assert_eq!(attach.ports, vec![21080]);
        assert_eq!(attach.interface, "lab0");
        assert_eq!(attach.ifindex, 7);
    }

    #[test]
    fn zero_revision_is_refused() {
        let error = validate_request(&request(0, vec![guard_service(21080)]), false).unwrap_err();
        assert_eq!(error.code, "invalid_revision");
    }

    #[test]
    fn unimplemented_mode_is_refused_not_downgraded() {
        let mut service = guard_service(21080);
        service.backend.as_mut().unwrap().inspection_mode =
            v1::InspectionMode::StrictResponse as i32;
        // The domain validator already refuses STRICT_RESPONSE because its
        // acceptance gates have not passed; Guard's own mode gate would also
        // refuse it. Either typed refusal is correct; a silent accept is not.
        let error = validate_request(&request(4, vec![service]), false).unwrap_err();
        assert!(
            matches!(error.code, "unsupported_mode" | "invalid_snapshot"),
            "{error:?}"
        );
        assert!(
            error.message.to_lowercase().contains("strict")
                || error.message.to_lowercase().contains("unavailable")
        );
    }

    #[test]
    fn unsupported_topology_is_refused_with_a_typed_code() {
        let mut service = guard_service(21080);
        service
            .backend
            .as_mut()
            .unwrap()
            .guard
            .as_mut()
            .unwrap()
            .local_addresses = vec!["127.0.0.1".into()];
        assert_eq!(
            validate_request(&request(5, vec![service]), false)
                .unwrap_err()
                .code,
            "unsupported_topology_loopback"
        );
    }

    #[test]
    fn an_unresolved_interface_is_refused_not_guessed() {
        let validated = validate_request(&request(7, vec![guard_service(21080)]), false).unwrap();
        assert_eq!(
            single_attach(&validated, &HashMap::new()).unwrap_err().code,
            "unknown_interface"
        );
    }

    /// A Core snapshot that declares `on_unavailable=deny` for an INLINE
    /// service must carry that policy through the wire→domain→plan conversion
    /// unchanged; `deny` outside INLINE is refused, never weakened to allow.
    #[test]
    fn the_unavailable_policy_survives_the_wire_conversion() {
        let deny_backend = |mode: v1::InspectionMode, policy: v1::UnavailablePolicy| {
            let mut service = guard_service(21080);
            let backend = service.backend.as_mut().unwrap();
            backend.inspection_mode = mode as i32;
            backend.guard.as_mut().unwrap().on_unavailable = policy as i32;
            service
        };
        // INLINE + deny: carried unchanged into the plan.
        let validated = validate_request(
            &request(
                8,
                vec![deny_backend(
                    v1::InspectionMode::Inline,
                    v1::UnavailablePolicy::Deny,
                )],
            ),
            true,
        )
        .unwrap();
        assert_eq!(
            validated.plan.services[0].on_unavailable,
            hydra_domain::UnavailablePolicy::Deny
        );
        // Deny outside INLINE: typed refusal, never a silent fail-open.
        let error = validate_request(
            &request(
                9,
                vec![deny_backend(
                    v1::InspectionMode::Observe,
                    v1::UnavailablePolicy::Deny,
                )],
            ),
            false,
        )
        .unwrap_err();
        assert_eq!(error.code, "unavailable_policy_unsupported", "{error:?}");
    }

    #[test]
    fn inline_mode_follows_inline_availability() {
        let mut service = guard_service(21080);
        if let Some(backend) = service.backend.as_mut() {
            backend.inspection_mode = v1::InspectionMode::Inline as i32;
        }
        // Unavailable: typed refusal, never a downgrade to observe.
        let error = validate_request(&request(3, vec![service.clone()]), false).unwrap_err();
        assert_eq!(error.code, "inline_unavailable");
        // Available: accepted, and the plan carries the inline mode.
        let validated = validate_request(&request(3, vec![service]), true).unwrap();
        assert_eq!(
            validated.plan.services[0].inspection_mode,
            hydra_domain::InspectionMode::Inline
        );
    }

    #[test]
    fn multiple_services_are_not_silently_taken_as_one() {
        let validated = validate_request(
            &request(6, vec![guard_service(21080), guard_service(21090)]),
            false,
        )
        .unwrap();
        assert_eq!(validated.plan.services.len(), 2);
        assert_eq!(
            single_attach(&validated, &HashMap::from([("lab0".to_string(), 7u32)]))
                .unwrap_err()
                .code,
            "unsupported_scope"
        );
    }
}
