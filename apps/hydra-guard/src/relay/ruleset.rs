//! The owned nftables redirect ruleset for relay services (`apps/hydra-guard/src/relay/ruleset.rs`).
//!
//! Relay is **nftables redirect only** (DECISIONS067, the operator ruling that
//! supersedes the port-taking mode of DECISIONS065): Guard never binds the
//! service port. For every relay service port Guard owns exactly one rule in a
//! table only it creates and removes, `hydra_relay_<instance>` — always a
//! separate table from the INLINE `hydra_inline_<instance>` — that DNAT-
//! redirects packets arriving for the service's interface + address + port to
//! a Guard listener on a high, unprivileged redirect port. The real service
//! keeps listening on its port; its external traffic is simply redirected.
//!
//! Hook and priority: the rule lives in a `nat` `prerouting` base chain at
//! priority [`REDIRECT_PREROUTING_PRIORITY`] (-150). That is strictly **before
//! `dstnat` (-100)** — the priority Docker's published ports (`docker -p`) and
//! any other destination NAT use — so relayed traffic is redirected before any
//! other destination NAT can claim it, and strictly **after conntrack (-200)**,
//! so the tuple is conntrack-visible and the flow's reply direction is de-NAT'd
//! by conntrack itself.
//!
//! Scoping: the rule matches exactly the service's interface (`iifname`), its
//! address (`ip/ip6 daddr`) and its port (`tcp/udp dport`). No wildcard rule
//! exists beyond that tuple. Locally generated traffic never traverses
//! `prerouting` (it traverses `output`), so Guard's own upstream connections
//! and replies cannot be redirected back into the listener: there is no
//! redirect loop by construction.
//!
//! Replies need no extra rule. For an accepted flow, conntrack recorded the
//! DNAT in the connection's reply direction, so every reply packet is
//! automatically reverse-translated to the client's original source/destination
//! tuple before routing — the client always converses with the service address
//! and port it originally targeted, never with the redirect port. This holds
//! for both TCP and UDP (conntrack handles UDP "connections" the same way) and
//! for both families.
//!
//! The whole document is a pure function of the plan: the same targets always
//! produce the same JSON batch, which is what the unit tests and the contract
//! checks assert. `nft -j -f -` execution itself is never duplicated — the
//! runner reuses the INLINE batch runner
//! (`crate::enforcement::inline::ruleset::run_batch`).

use crate::flows::Transport;
use serde_json::{Value, json};
use std::net::IpAddr;

/// The redirect rule of one relay service port, derived from the applied
/// [`RelaySpec`](super::RelaySpec) plan. `local` + `service_port` is the real
/// service's endpoint (which Guard never binds); `redirect_port` is the
/// Guard-owned listener port the traffic is redirected to.
pub fn rule_specs(specs: &[super::RelaySpec]) -> Vec<RelayRuleSpec> {
    specs
        .iter()
        .map(|spec| RelayRuleSpec {
            service_id: spec.service_id.clone(),
            interface: spec.interface.clone(),
            local: spec.listen.ip(),
            transport: spec.transport,
            service_port: spec.listen.port(),
            redirect_port: spec.redirect_port,
        })
        .collect()
}

/// The nft JSON schema this module emits.
pub const JSON_SCHEMA_VERSION: u32 = 1;

/// Priority of the owned `prerouting` nat chain: strictly after conntrack
/// (-200, so tuples and redirect are well-defined) and strictly before
/// `dstnat` (-100, so it precedes container-published ports and any other
/// destination NAT).
pub const REDIRECT_PREROUTING_PRIORITY: i32 = -150;

/// One relay service port's redirect rule input.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RelayRuleSpec {
    pub service_id: String,
    pub interface: String,
    pub local: IpAddr,
    pub transport: Transport,
    pub service_port: u16,
    pub redirect_port: u16,
}

/// `hydra_relay_<instance>`, sanitized to characters nft accepts.
/// The prefix every Guard-owned relay table carries (stale-table cleanup
/// never touches tables without it — in particular never `hydra_inline_*`).
pub const TABLE_PREFIX: &str = "hydra_relay_";

/// `hydra_relay_<instance>`, sanitized to characters nft accepts.
pub fn table_name(instance: &str) -> String {
    let sanitized: String = instance
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    format!("{TABLE_PREFIX}{sanitized}")
}

/// The full nft batch that installs the redirect plan, as the document
/// `nft -j -f -` consumes. Deterministic; one rule per target.
pub fn plan_batch(instance: &str, targets: &[RelayRuleSpec]) -> Value {
    let table = table_name(instance);
    let mut targets: Vec<&RelayRuleSpec> = targets.iter().collect();
    targets.sort_by(|a, b| {
        (
            &a.service_id,
            &a.interface,
            &a.local,
            a.transport.as_str(),
            a.service_port,
        )
            .cmp(&(
                &b.service_id,
                &b.interface,
                &b.local,
                b.transport.as_str(),
                b.service_port,
            ))
    });
    let mut operations = vec![
        json!({"metainfo": {"json_schema_version": JSON_SCHEMA_VERSION}}),
        json!({"add": {"table": {"family": "inet", "name": table}}}),
        json!({
            "add": {
                "chain": {
                    "family": "inet",
                    "table": table,
                    "name": "prerouting",
                    "type": "nat",
                    "hook": "prerouting",
                    "prio": REDIRECT_PREROUTING_PRIORITY,
                }
            }
        }),
    ];
    for target in targets {
        let (family, transport) = match target.local {
            IpAddr::V4(_) => ("ip", target.transport.as_str()),
            IpAddr::V6(_) => ("ip6", target.transport.as_str()),
        };
        operations.push(json!({
            "add": {
                "rule": {
                    "family": "inet",
                    "table": table,
                    "chain": "prerouting",
                    "comment": format!("hydra relay {}", target.service_id),
                    "expr": [
                        json!({
                            "match": {
                                "op": "==",
                                "left": {"meta": {"key": "iifname"}},
                                "right": target.interface,
                            }
                        }),
                        json!({
                            "match": {
                                "op": "==",
                                "left": {"payload": {"protocol": family, "field": "daddr"}},
                                "right": target.local.to_string(),
                            }
                        }),
                        json!({
                            "match": {
                                "op": "==",
                                "left": {"payload": {"protocol": transport, "field": "dport"}},
                                "right": target.service_port,
                            }
                        }),
                        json!({"redirect": {"port": target.redirect_port}}),
                    ],
                }
            }
        }));
    }
    json!({"nftables": operations})
}

/// The batch that removes the owned table entirely (cascades the chain and
/// every rule). Removing a table that does not exist is reported as success by
/// the runner (the postcondition — no owned table — holds either way).
pub fn remove_batch(instance: &str) -> Value {
    json!({"nftables": [
        {"delete": {"table": {"family": "inet", "name": table_name(instance)}}}
    ]})
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(
        interface: &str,
        local: &str,
        transport: Transport,
        service_port: u16,
    ) -> RelayRuleSpec {
        RelayRuleSpec {
            service_id: "game".into(),
            interface: interface.into(),
            local: local.parse().unwrap(),
            transport,
            service_port,
            redirect_port: 61001,
        }
    }

    /// RED (DECISIONS067): the IPv4 TCP rule is one prerouting nat rule matching
    /// the service's interface, address and port, redirecting to the Guard
    /// listener port, in a chain at priority -150 (before dstnat).
    #[test]
    fn ipv4_tcp_batch_matches_the_documented_rule_text() {
        let batch = plan_batch(
            "inst1",
            &[target("lab0", "10.213.77.1", Transport::Tcp, 21080)],
        );
        let ops = batch.get("nftables").and_then(Value::as_array).unwrap();
        assert_eq!(ops.len(), 4, "metainfo, table, chain, one rule");
        assert_eq!(
            ops[1]["add"]["table"],
            json!({"family": "inet", "name": "hydra_relay_inst1"})
        );
        let chain = &ops[2]["add"]["chain"];
        assert_eq!(chain["type"], json!("nat"));
        assert_eq!(chain["hook"], json!("prerouting"));
        assert_eq!(chain["prio"], json!(-150));
        assert_eq!(chain["table"], json!("hydra_relay_inst1"));
        let rule = &ops[3]["add"]["rule"];
        assert_eq!(rule["table"], json!("hydra_relay_inst1"));
        assert_eq!(rule["chain"], json!("prerouting"));
        assert_eq!(rule["comment"], json!("hydra relay game"));
        let expr = rule["expr"].as_array().unwrap();
        assert_eq!(
            expr[0],
            json!({"match": {"op": "==", "left": {"meta": {"key": "iifname"}}, "right": "lab0"}})
        );
        assert_eq!(
            expr[1],
            json!({"match": {"op": "==", "left": {"payload": {"protocol": "ip", "field": "daddr"}}, "right": "10.213.77.1"}})
        );
        assert_eq!(
            expr[2],
            json!({"match": {"op": "==", "left": {"payload": {"protocol": "tcp", "field": "dport"}}, "right": 21080u16}})
        );
        assert_eq!(expr[3], json!({"redirect": {"port": 61001u16}}));
        assert_eq!(
            expr.len(),
            4,
            "no extra match: never locally generated traffic, no wildcard"
        );
    }

    /// RED: the IPv6 UDP variant uses `ip6`/`udp` selectors and stays one rule.
    #[test]
    fn ipv6_udp_batch_uses_ip6_and_udp_selectors() {
        let batch = plan_batch("inst1", &[target("lab0", "fd00::10", Transport::Udp, 5353)]);
        let ops = batch.get("nftables").and_then(Value::as_array).unwrap();
        let rule = &ops[3]["add"]["rule"];
        let expr = rule["expr"].as_array().unwrap();
        assert_eq!(
            expr[1],
            json!({"match": {"op": "==", "left": {"payload": {"protocol": "ip6", "field": "daddr"}}, "right": "fd00::10"}})
        );
        assert_eq!(
            expr[2],
            json!({"match": {"op": "==", "left": {"payload": {"protocol": "udp", "field": "dport"}}, "right": 5353u16}})
        );
        assert_eq!(expr[3], json!({"redirect": {"port": 61001u16}}));
    }

    /// RED: one rule per service port; ports of one service are separate rules.
    #[test]
    fn every_service_port_gets_its_own_rule() {
        let mut a = target("lab0", "10.213.77.1", Transport::Tcp, 21080);
        a.service_port = 80;
        let mut b = target("lab0", "10.213.77.1", Transport::Tcp, 21080);
        b.service_port = 443;
        b.redirect_port = 61002;
        let batch = plan_batch("inst1", &[a, b]);
        let ops = batch.get("nftables").and_then(Value::as_array).unwrap();
        assert_eq!(ops.len(), 5, "metainfo, table, chain, two rules");
        assert_eq!(
            ops[3]["add"]["rule"]["expr"][2]["match"]["right"],
            json!(80u16)
        );
        assert_eq!(
            ops[3]["add"]["rule"]["expr"][3]["redirect"]["port"],
            json!(61001u16)
        );
        assert_eq!(
            ops[4]["add"]["rule"]["expr"][2]["match"]["right"],
            json!(443u16)
        );
        assert_eq!(
            ops[4]["add"]["rule"]["expr"][3]["redirect"]["port"],
            json!(61002u16)
        );
    }

    /// RED: the batch is deterministic — the same targets always produce the
    /// same document, independent of input order.
    #[test]
    fn the_batch_is_deterministic_regardless_of_target_order() {
        let mut a = target("lab0", "10.213.77.1", Transport::Tcp, 21080);
        a.service_id = "alpha".into();
        let mut b = target("lab0", "10.213.77.1", Transport::Tcp, 21080);
        b.service_id = "beta".into();
        let forward = plan_batch("inst1", &[a.clone(), b.clone()]);
        let reversed = plan_batch("inst1", &[b, a]);
        assert_eq!(forward, reversed);
    }

    /// RED: remove is a single delete of the owned table (cascades everything).
    #[test]
    fn remove_batch_deletes_only_the_owned_table() {
        let batch = remove_batch("inst1");
        let ops = batch.get("nftables").and_then(Value::as_array).unwrap();
        assert_eq!(ops.len(), 1);
        assert_eq!(
            ops[0]["delete"]["table"],
            json!({"family": "inet", "name": "hydra_relay_inst1"})
        );
    }

    /// RED: the instance name is sanitized into characters nft accepts, and the
    /// relay table is always distinguishable from the inline table.
    #[test]
    fn table_name_is_sanitized_and_separate_from_inline() {
        assert_eq!(table_name("inst-1_a"), "hydra_relay_inst-1_a");
        assert_eq!(table_name("bad/name"), "hydra_relay_bad_name");
        assert_ne!(
            table_name("inst1"),
            crate::enforcement::inline::ruleset::table_name("inst1")
        );
    }
}
