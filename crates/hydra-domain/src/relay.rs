//! Relay destination types (pure domain).
//!
//! The operator can choose, per service, that Guard listens on the service's
//! interface+port and forwards to this destination, optionally replacing flag
//! matches with fake values. These types are pure configuration shared by Core
//! and Guard; every limit is validated by [`crate::ServiceSnapshot::validate`],
//! never trusted from the wire.

use serde::{Deserialize, Serialize};

/// Maximum bytes of a relay destination host name (DNS name length).
pub const MAX_RELAY_HOST_BYTES: usize = 253;

/// Where relayed bytes go and whether flag matches are replaced.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
#[derive(Default)]
pub struct RelayConfig {
    pub host: String,
    pub port: u16,
    /// Which directions get fake-flag substitution. `Responses` is the
    /// documented default (`destination -> client`).
    #[serde(default)]
    pub substitute: RelaySubstitution,
}

impl RelayConfig {
    /// Typed validation shared by the snapshot validator and Guard's
    /// last-known-good revalidation.
    pub fn validate(&self) -> Result<(), String> {
        if self.host.is_empty() || self.host.len() > MAX_RELAY_HOST_BYTES {
            return Err(format!(
                "relay host must be 1..={} bytes",
                MAX_RELAY_HOST_BYTES
            ));
        }
        if self.host.contains(|c: char| c.is_whitespace() || c == '/') {
            return Err("relay host must not contain whitespace or '/'".into());
        }
        if self.port == 0 {
            return Err("relay port must be 1..=65535".into());
        }
        Ok(())
    }
}

/// Directions in which the flag pattern is replaced by fake values.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RelaySubstitution {
    /// Replace nothing; bytes pass through unchanged.
    None,
    /// Replace in responses only (destination -> client). The default.
    #[default]
    Responses,
    /// Replace in both directions.
    Both,
}

impl RelaySubstitution {
    /// Whether the client -> destination direction is substituted.
    pub fn substitutes_requests(self) -> bool {
        matches!(self, RelaySubstitution::Both)
    }

    /// Whether the destination -> client direction is substituted.
    pub fn substitutes_responses(self) -> bool {
        !matches!(self, RelaySubstitution::None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_valid_relay_config_validates() {
        let config = RelayConfig {
            host: "10.213.77.9".into(),
            port: 21080,
            substitute: RelaySubstitution::Responses,
        };
        assert_eq!(config.validate(), Ok(()));
    }

    #[test]
    fn an_empty_or_oversized_or_slashed_host_is_refused() {
        for host in ["", "a".repeat(254).as_str(), "bad/host", "two hosts"] {
            let config = RelayConfig {
                host: host.to_owned(),
                ..RelayConfig::default()
            };
            assert!(config.validate().is_err(), "{host}");
        }
        let exactly_253 = RelayConfig {
            host: "a".repeat(253),
            port: 1,
            substitute: RelaySubstitution::None,
        };
        assert_eq!(exactly_253.validate(), Ok(()));
    }

    #[test]
    fn port_zero_is_refused() {
        let config = RelayConfig {
            host: "dest".into(),
            port: 0,
            substitute: RelaySubstitution::None,
        };
        assert!(config.validate().is_err());
    }

    #[test]
    fn substitution_defaults_to_responses_and_directions_are_explicit() {
        let config: RelayConfig = serde_json::from_value(serde_json::json!({
            "host": "dest", "port": 8080
        }))
        .unwrap();
        assert_eq!(config.substitute, RelaySubstitution::Responses);
        assert!(config.substitute.substitutes_responses());
        assert!(!config.substitute.substitutes_requests());
        assert!(!RelaySubstitution::None.substitutes_responses());
        assert!(RelaySubstitution::Both.substitutes_requests());
    }

    #[test]
    fn snake_case_substitution_values_round_trip() {
        for (value, expected) in [
            ("none", RelaySubstitution::None),
            ("responses", RelaySubstitution::Responses),
            ("both", RelaySubstitution::Both),
        ] {
            let config: RelayConfig = serde_json::from_value(serde_json::json!({
                "host": "dest", "port": 8080, "substitute": value
            }))
            .unwrap();
            assert_eq!(config.substitute, expected, "{value}");
            let encoded = serde_json::to_value(config).unwrap();
            assert_eq!(encoded["substitute"], value);
        }
    }
}
