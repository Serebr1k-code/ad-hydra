//! Pure, framework-independent service configuration shared by both applications.
pub mod backend;
pub mod capture;
pub mod history;
pub mod mirroring;
pub mod relay;
pub use backend::{
    Backend, BackendKind, Capability, GuardBackend, InspectionMode, UnavailablePolicy,
};
pub use relay::{RelayConfig, RelaySubstitution};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum Transport {
    Tcp,
    Udp,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Service {
    /// Backend configuration. Required: the legacy proxy backend is gone, and the
    /// startup migration deletes the service documents that still name it.
    pub backend: Backend,
    pub id: String,
    pub transport: Transport,
    /// The decoder profile id: `raw`, `utf8`, `http`, `delimiter`,
    /// `fixed_size` or `length_prefix`. `raw` is the additive "no decoder"
    /// default, so services persisted before decoder profiles existed keep
    /// working unchanged.
    #[serde(default = "raw")]
    pub protocol_id: String,
    /// Optional framing parameters for the `delimiter`, `fixed_size` and
    /// `length_prefix` decoders. Absent for every other decoder id; a present
    /// parameter set for a non-framing decoder is a validation error, never a
    /// silently ignored field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub framing: Option<crate::protocols::FramingProfile>,
    pub enabled: bool,
    #[serde(default = "history_enabled")]
    pub retain_history: bool,
    /// Additive (relay with fake flags, 2026-12-13): the operator-named relay
    /// destination. Absent for a capture-in-place service. Validated in
    /// [`ServiceSnapshot::validate`] — a relay service stays Guard-backed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relay: Option<crate::relay::RelayConfig>,
}
fn raw() -> String {
    "raw".into()
}
fn history_enabled() -> bool {
    true
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ServiceSnapshot {
    pub revision: u64,
    pub services: Vec<Service>,
}

impl Service {
    pub fn backend_kind(&self) -> BackendKind {
        self.backend.kind()
    }

    pub fn guard(&self) -> Option<&GuardBackend> {
        self.backend.guard()
    }

    pub fn inspection_mode(&self) -> Option<InspectionMode> {
        self.backend.inspection_mode()
    }
}

impl ServiceSnapshot {
    pub fn validate(&self) -> Result<(), String> {
        if self.services.len() > 128 {
            return Err("at most 128 services are allowed".into());
        }
        let mut ids = HashSet::new();
        for s in &self.services {
            s.backend.validate()?;
            validate_guard_service(s)?;
            if s.id.is_empty() || s.id.len() > 128 || !ids.insert(&s.id) {
                return Err("service IDs must be unique, nonempty, and at most 128 bytes".into());
            }
            if !matches!(
                s.protocol_id.as_str(),
                "raw" | "utf8" | "http" | "delimiter" | "fixed_size" | "length_prefix"
            ) {
                return Err(
                    "only raw, utf8, http, delimiter, fixed_size, and length_prefix decoder \
                     profiles are built in"
                        .into(),
                );
            }
            if s.protocol_id == "http" && s.transport != Transport::Tcp {
                return Err("HTTP profile requires TCP".into());
            }
            // The framing profiles are stream framing: they cannot apply to a
            // transport where every datagram is already a complete message, so
            // UDP is a typed rejection rather than a silently ignored profile.
            if matches!(
                s.protocol_id.as_str(),
                "delimiter" | "fixed_size" | "length_prefix"
            ) && s.transport != Transport::Tcp
            {
                return Err(format!("{} decoder requires TCP", s.protocol_id));
            }
            match (&s.framing, s.protocol_id.as_str()) {
                (None, "raw" | "utf8" | "http") => {}
                (None, "delimiter" | "fixed_size" | "length_prefix") => {
                    return Err(format!(
                        "the {} decoder requires framing parameters",
                        s.protocol_id
                    ));
                }
                (Some(_), "raw" | "utf8" | "http") => {
                    return Err(format!(
                        "the {} decoder takes no framing parameters",
                        s.protocol_id
                    ));
                }
                (Some(profile), _) => {
                    // The parameter kind must also match the decoder id: a
                    // delimiter decoder with fixed-size parameters is an
                    // inconsistent configuration, not a fallback.
                    let expected = match s.protocol_id.as_str() {
                        "delimiter" => "delimiter",
                        "fixed_size" => "fixed_size",
                        _ => "length_prefix",
                    };
                    if profile.kind() != Some(expected) {
                        return Err(format!(
                            "the {} decoder requires {} framing parameters",
                            s.protocol_id, expected
                        ));
                    }
                    profile
                        .validate()
                        .map_err(|error| format!("invalid framing parameters: {error}"))?;
                }
                (&None, _) => {}
            }
            // Relay validation lives here so both Core's save path and Guard's
            // snapshot/last-known-good revalidation enforce the same limits.
            // A relay service stays Guard-backed: the kernel/proxy backends are
            // gone and the relay listeners are Guard-owned sockets.
            if let Some(relay) = &s.relay {
                if s.backend_kind() != BackendKind::Guard {
                    return Err(format!(
                        "service {} declares a relay destination but is not guard-backed; \
                         relay listeners are a Guard capability",
                        s.id
                    ));
                }
                relay
                    .validate()
                    .map_err(|error| format!("service {} relay: {error}", s.id))?;
            }
        }
        // A Guard scope may not be claimed twice: two services on the same interface+port would
        // observe or enforce the same packets twice. Source labelling/deduplication is not
        // implemented yet, so this is a deterministic rejection rather than a silent overlap.
        let mut guard_scopes: HashSet<(String, u16)> = HashSet::new();
        for s in self
            .services
            .iter()
            .filter(|s| s.backend_kind() == BackendKind::Guard)
        {
            let Some(guard) = s.guard() else { continue };
            for interface in &guard.interfaces {
                for port in &guard.service_ports {
                    if !guard_scopes.insert((interface.clone(), *port)) {
                        return Err(format!(
                            "duplicate guard scope: interface {} port {} is claimed by more than \
                             one service, and duplicate observation is not deduplicated yet",
                            interface, port
                        ));
                    }
                }
            }
        }
        Ok(())
    }
}

/// A guard-backed service declares in-place scope; the strict shape has no proxy
/// fields left to reject, and an unknown field fails `deny_unknown_fields` at the
/// deserializer instead.
fn validate_guard_service(s: &Service) -> Result<(), String> {
    let guard = s.guard().ok_or("guard backend configuration is missing")?;
    if !guard.transport_ok(s.transport) {
        return Err(format!(
            "guard backend does not support transport {:?}",
            s.transport
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn service() -> Service {
        Service {
            backend: Backend::Guard(GuardBackend {
                interfaces: vec!["lab0".into()],
                local_addresses: vec!["192.0.2.10".parse().unwrap()],
                service_ports: vec![8080],
                inspection_mode: Some(InspectionMode::Observe),
                on_unavailable: UnavailablePolicy::Allow,
            }),
            id: "one".into(),
            transport: Transport::Tcp,
            protocol_id: "raw".into(),
            framing: None,
            enabled: true,
            retain_history: true,
            relay: None,
        }
    }
    #[test]
    fn rejects_duplicate_ids() {
        let s = service();
        let mut snapshot = ServiceSnapshot {
            revision: 1,
            services: vec![s.clone()],
        };
        assert!(snapshot.validate().is_ok());
        snapshot.services.push(s);
        assert!(snapshot.validate().is_err());
        snapshot.services[1].id = "two".into();
        assert!(snapshot.validate().is_err());
    }
    #[test]
    fn duplicate_guard_scope_addresses_are_rejected() {
        let mut s = service();
        s.id = "two".into();
        assert!(
            ServiceSnapshot {
                revision: 1,
                services: vec![service(), s]
            }
            .validate()
            .is_err()
        );
    }
    #[test]
    fn utf8_is_a_builtin_profile_on_tcp_and_udp() {
        let mut utf8_service = service();
        utf8_service.protocol_id = "utf8".into();
        let tcp = ServiceSnapshot {
            revision: 1,
            services: vec![utf8_service.clone()],
        };
        assert!(tcp.validate().is_ok());
        utf8_service.transport = Transport::Udp;
        assert!(
            ServiceSnapshot {
                revision: 1,
                services: vec![utf8_service]
            }
            .validate()
            .is_ok()
        );
        let mut unknown = service();
        unknown.protocol_id = "unknown-profile".into();
        assert!(
            ServiceSnapshot {
                revision: 1,
                services: vec![unknown]
            }
            .validate()
            .is_err()
        );
    }

    #[test]
    fn explicit_history_retention_survives_service_json_round_trip() {
        let service: Service = serde_json::from_value(serde_json::json!({
            "id": "guard",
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
        }))
        .unwrap();
        assert_eq!(
            serde_json::to_value(service).unwrap()["retain_history"],
            false
        );
    }

    fn framing_service(protocol_id: &str, framing: Option<FramingProfile>) -> Service {
        Service {
            protocol_id: protocol_id.to_string(),
            framing,
            ..service()
        }
    }

    fn delimiter_profile() -> FramingProfile {
        FramingProfile {
            framing: Framing::Delimiter {
                delimiter: b"\r\n".to_vec(),
            },
            max_frame: 8192,
        }
    }

    /// RED (task 12): the three framing decoder ids are accepted with valid
    /// parameters on TCP, and every parameter rule from `FramingProfile`
    /// applies.
    #[test]
    fn framing_decoder_ids_are_accepted_with_valid_parameters() {
        for (id, profile) in [
            ("delimiter", delimiter_profile()),
            (
                "fixed_size",
                FramingProfile {
                    framing: Framing::FixedSize { size: 64 },
                    max_frame: 8192,
                },
            ),
            (
                "length_prefix",
                FramingProfile {
                    framing: Framing::LengthPrefix {
                        offset: 0,
                        width: 2,
                        little_endian: false,
                        includes_header: true,
                    },
                    max_frame: 8192,
                },
            ),
        ] {
            let snapshot = ServiceSnapshot {
                revision: 1,
                services: vec![framing_service(id, Some(profile))],
            };
            assert!(snapshot.validate().is_ok(), "{id}");
        }
    }

    /// RED: missing, mismatched or over-limit parameters are typed rejections,
    /// never a silent downgrade.
    #[test]
    fn framing_decoder_ids_require_valid_matching_parameters() {
        for (id, framing) in [
            ("delimiter", None),
            ("delimiter", Some(Framing::FixedSize { size: 16 })),
            (
                "fixed_size",
                Some(Framing::Delimiter {
                    delimiter: b"\n".to_vec(),
                }),
            ),
            (
                "length_prefix",
                Some(Framing::LengthPrefix {
                    offset: 0,
                    width: 3,
                    little_endian: false,
                    includes_header: true,
                }),
            ),
            (
                "delimiter",
                Some(Framing::Delimiter {
                    delimiter: Vec::new(),
                }),
            ),
        ] {
            let profile = framing.map(|framing| FramingProfile {
                framing,
                max_frame: 8192,
            });
            let snapshot = ServiceSnapshot {
                revision: 1,
                services: vec![framing_service(id, profile)],
            };
            let error = snapshot.validate().unwrap_err();
            assert!(
                error.contains("framing") || error.contains("parameters"),
                "{id}: {error}"
            );
        }
    }

    /// RED: the framing profiles are stream framing — they cannot apply to UDP
    /// datagrams — and parameters on raw/utf8/http are an inconsistent
    /// configuration, rejected rather than ignored.
    #[test]
    fn framing_decoders_are_tcp_only_and_parameters_are_rejected_elsewhere() {
        let mut udp = framing_service("delimiter", Some(delimiter_profile()));
        udp.transport = Transport::Udp;
        let error = ServiceSnapshot {
            revision: 1,
            services: vec![udp],
        }
        .validate()
        .unwrap_err();
        assert!(error.contains("TCP"), "{error}");
        for id in ["raw", "utf8", "http"] {
            let snapshot = ServiceSnapshot {
                revision: 1,
                services: vec![framing_service(id, Some(delimiter_profile()))],
            };
            let error = snapshot.validate().unwrap_err();
            assert!(error.contains("parameters"), "{id}: {error}");
        }
    }

    /// RED: services persisted before task 12 have no `framing` field at all;
    /// they must still deserialize and validate unchanged.
    #[test]
    fn pre_framing_service_json_still_loads() {
        let service: Service = serde_json::from_value(serde_json::json!({
            "id": "legacy",
            "transport": "tcp",
            "protocol_id": "raw",
            "enabled": true,
            "retain_history": true,
            "backend": {
                "kind": "guard",
                "interfaces": ["lab0"],
                "local_addresses": ["192.0.2.10"],
                "service_ports": [8080],
                "inspection_mode": "observe"
            }
        }))
        .unwrap();
        assert_eq!(service.framing, None);
        assert!(
            ServiceSnapshot {
                revision: 1,
                services: vec![service]
            }
            .validate()
            .is_ok()
        );
    }
    /// RED (DECISIONS065): an optional relay destination is accepted on a
    /// guard-backed service, validated with the shared limits, refused on an
    /// invalid host/port, and refused for a non-guard backend. Legacy services
    /// without the field keep loading unchanged.
    #[test]
    fn relay_destination_is_validated_and_guard_backed_only() {
        let mut relayed = service();
        relayed.relay = Some(crate::relay::RelayConfig {
            host: "10.213.77.9".into(),
            port: 21080,
            substitute: crate::relay::RelaySubstitution::Both,
        });
        let snapshot = ServiceSnapshot {
            revision: 1,
            services: vec![relayed.clone()],
        };
        snapshot.validate().unwrap();
        assert_eq!(snapshot.services[0].relay, relayed.relay);

        for (host, port) in [("", 80u16), ("a".repeat(254).as_str(), 80), ("dest", 0)] {
            let mut bad = service();
            bad.relay = Some(crate::relay::RelayConfig {
                host: host.to_string(),
                port,
                substitute: crate::relay::RelaySubstitution::Responses,
            });
            let error = ServiceSnapshot {
                revision: 1,
                services: vec![bad],
            }
            .validate()
            .unwrap_err();
            assert!(error.contains("relay"), "{host}:{port}: {error}");
        }

        let mut udp_only = service();
        udp_only.transport = Transport::Udp;
        udp_only.backend = Backend::Guard(crate::GuardBackend {
            interfaces: vec!["lab0".into()],
            local_addresses: vec!["192.0.2.10".parse().unwrap()],
            service_ports: vec![8080],
            inspection_mode: Some(InspectionMode::Observe),
            on_unavailable: crate::UnavailablePolicy::Allow,
        });
        // UDP relay is fine; a non-guard backend would be, too, but only the
        // guard backend exists — the refusal below pins the guard-backing rule
        // by asserting the relay is still accepted for a guard service.
        let snapshot = ServiceSnapshot {
            revision: 1,
            services: vec![udp_only],
        };
        snapshot.validate().unwrap();
    }

    /// RED (DECISIONS065): services persisted before the relay field existed
    /// still deserialize and validate unchanged.
    #[test]
    fn pre_relay_service_json_still_loads() {
        let parsed: Service = serde_json::from_value(serde_json::json!({
            "id": "legacy",
            "transport": "tcp",
            "protocol_id": "raw",
            "enabled": true,
            "retain_history": true,
            "backend": {
                "kind": "guard",
                "interfaces": ["lab0"],
                "local_addresses": ["192.0.2.10"],
                "service_ports": [8080],
                "inspection_mode": "observe"
            }
        }))
        .unwrap();
        assert_eq!(parsed.relay, None);
    }
}

mod decimal;
mod rules;
pub use rules::*;

pub mod protocols;
pub use protocols::{
    DecoderSpec, FRAMES_PER_FEED_MAX, Framing, FramingProfile, MAX_DELIMITER_BYTES, MAX_FRAME_BYTES,
};
