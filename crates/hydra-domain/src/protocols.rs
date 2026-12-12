//! Declarative, bounded framing configuration. Length counts include or exclude the header.
use serde::{Deserialize, Serialize};

/// Hard cap for one decoded frame. A frame never buffers beyond this and a
/// declared length beyond it is rejected instead of grown into.
pub const MAX_FRAME_BYTES: usize = 8192;
/// Longest accepted delimiter, 1..=64 bytes.
pub const MAX_DELIMITER_BYTES: usize = 64;
/// Most frames one feed may emit; further frames are dropped and counted.
pub const FRAMES_PER_FEED_MAX: usize = 32;
/// Decoder ids that stream framing applies to.
pub const FRAMING_DECODERS: [&str; 3] = ["delimiter", "fixed_size", "length_prefix"];

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Framing {
    Raw,
    Delimiter {
        delimiter: Vec<u8>,
    },
    FixedSize {
        size: usize,
    },
    LengthPrefix {
        offset: usize,
        width: usize,
        little_endian: bool,
        includes_header: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FramingProfile {
    pub framing: Framing,
    pub max_frame: usize,
}
impl FramingProfile {
    /// The decoder id this profile configures, `None` for the raw pass-through.
    pub fn kind(&self) -> Option<&'static str> {
        match self.framing {
            Framing::Raw => None,
            Framing::Delimiter { .. } => Some("delimiter"),
            Framing::FixedSize { .. } => Some("fixed_size"),
            Framing::LengthPrefix { .. } => Some("length_prefix"),
        }
    }

    pub fn validate(&self) -> Result<(), &'static str> {
        if !(1..=8192).contains(&self.max_frame) {
            return Err("max_frame must be 1..8192");
        }
        match &self.framing {
            Framing::Delimiter { delimiter }
                if delimiter.is_empty()
                    || delimiter.len() > 64
                    || delimiter.len() > self.max_frame =>
            {
                Err("delimiter must contain 1..64 bytes and fit max_frame")
            }
            Framing::FixedSize { size } if *size == 0 || *size > self.max_frame => {
                Err("fixed size must fit max_frame")
            }
            Framing::LengthPrefix { offset, width, .. }
                if ![1, 2, 4, 8].contains(width)
                    || offset
                        .checked_add(*width)
                        .is_none_or(|n| n > self.max_frame) =>
            {
                Err("invalid length header")
            }
            _ => Ok(()),
        }
    }
}

/// The decoder configuration one service carries into a data plane: the
/// decoder id (`raw`, `utf8`, `http`, `delimiter`, `fixed_size` or
/// `length_prefix`) plus the framing parameters the framing ids require.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecoderSpec {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub framing: Option<FramingProfile>,
}

impl DecoderSpec {
    /// Extract the decoder a service declares. Reuses the snapshot's own
    /// validation contract; a validated service always produces a valid spec.
    pub fn from_service(service: &crate::Service) -> Self {
        Self {
            id: service.protocol_id.clone(),
            framing: service.framing.clone(),
        }
    }

    /// Validate id/parameter consistency and every framing limit. Used again by
    /// the persisted-state restore path, so a tampered state file is refused
    /// rather than applied.
    pub fn validate(&self) -> Result<(), String> {
        match self.id.as_str() {
            "raw" | "utf8" | "http" => {
                if self.framing.is_some() {
                    return Err(format!(
                        "the {} decoder takes no framing parameters",
                        self.id
                    ));
                }
                Ok(())
            }
            id if FRAMING_DECODERS.contains(&id) => {
                let profile = self
                    .framing
                    .as_ref()
                    .ok_or_else(|| format!("the {id} decoder requires framing parameters"))?;
                if profile.kind() != Some(id) {
                    return Err(format!("the {id} decoder requires {id} framing parameters"));
                }
                profile
                    .validate()
                    .map_err(|error| format!("invalid framing parameters: {error}"))
            }
            other => Err(format!(
                "only raw, utf8, http, delimiter, fixed_size, and length_prefix decoder \
                 profiles are built in (got {other:?})"
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Service, Transport};

    fn service(protocol_id: &str, framing: Option<FramingProfile>) -> Service {
        Service {
            backend: crate::Backend::Guard(crate::GuardBackend {
                interfaces: vec!["lab0".into()],
                local_addresses: vec!["192.0.2.10".parse().unwrap()],
                service_ports: vec![8080],
                inspection_mode: Some(crate::InspectionMode::Observe),
                on_unavailable: crate::UnavailablePolicy::Allow,
            }),
            id: "svc".into(),
            transport: Transport::Tcp,
            protocol_id: protocol_id.into(),
            framing,
            enabled: true,
            retain_history: true,
            relay: None,
        }
    }

    fn delimiter() -> FramingProfile {
        FramingProfile {
            framing: Framing::Delimiter {
                delimiter: b"\r\n".to_vec(),
            },
            max_frame: 8192,
        }
    }

    #[test]
    fn specs_validate_against_the_same_contract_as_snapshots() {
        assert!(
            DecoderSpec::from_service(&service("raw", None))
                .validate()
                .is_ok()
        );
        assert!(
            DecoderSpec::from_service(&service("delimiter", Some(delimiter())))
                .validate()
                .is_ok()
        );
        // The TCP gate lives in the snapshot validator; a spec on its own has
        // no transport, so the id/parameter contract is what it checks.
        assert!(
            DecoderSpec {
                id: "fixed_size".into(),
                framing: None,
            }
            .validate()
            .is_err()
        );
        assert!(
            DecoderSpec {
                id: "unknown".into(),
                framing: None,
            }
            .validate()
            .is_err()
        );
    }

    #[test]
    fn spec_serialization_round_trips_and_defaults_to_no_framing() {
        let spec = DecoderSpec::from_service(&service("delimiter", Some(delimiter())));
        let back: DecoderSpec =
            serde_json::from_value(serde_json::to_value(&spec).unwrap()).unwrap();
        assert_eq!(back, spec);
        let raw: DecoderSpec = serde_json::from_value(serde_json::json!({"id": "raw"})).unwrap();
        assert_eq!(raw.framing, None);
    }
}
