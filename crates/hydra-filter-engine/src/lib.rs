//! Pure bounded rule evaluation. Compile before publishing an immutable `Arc<CompiledSnapshot>`.
mod budget;
pub mod capability;
mod expression;
mod rate;
use expression::CompiledExpression;
pub use hydra_domain::{
    Action, BackendKind, Capability, Comparison, Evaluation, EvaluationContext, Expression,
    FieldValue, FilterType, InspectionDirection, InspectionFallback, InspectionMode,
    InspectionScope, Mode, Rule, RuleHit, RuleSnapshot,
};
use hydra_domain::{Service, Transport};
use std::{collections::HashSet, fmt};
pub const MAX_RULES: usize = 256;
pub const MAX_DEPTH: usize = 16;
pub const MAX_NODES: usize = 256;
pub const MAX_FIELD_BYTES: usize = 16 * 1024;
/// Runtime cap for evaluated field values. It exceeds every built-in decoder bound
/// (64 KiB read plus the raw overlap tail), so live rules see the whole window.
pub const MAX_EVALUATED_FIELD_BYTES: usize = 64 * 1024 + 4 * 1024;
pub const MAX_PATTERN_BYTES: usize = 1024;
pub const MAX_SNAPSHOT_NODES: usize = 512;
pub const MAX_SNAPSHOT_REGEXES: usize = 16;
pub const MAX_SNAPSHOT_EXPECTED_BYTES: usize = 256 * 1024;
pub const MAX_REGEX_COMPILED_BYTES: usize = 256 * 1024;
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompileError(pub String);
impl fmt::Display for CompileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for CompileError {}
fn invalid(message: &str) -> CompileError {
    CompileError(message.into())
}
#[derive(Debug)]
struct CompiledRule {
    rule: Rule,
    services: std::collections::HashMap<String, Transport>,
    expression: CompiledExpression,
    streaming_size: bool,
}
#[derive(Debug)]
pub struct CompiledSnapshot {
    pub revision: u64,
    rules: Vec<CompiledRule>,
    inline_services: HashSet<String>,
    windows: std::sync::Mutex<rate::Windows>,
}
impl CompiledSnapshot {
    /// Only a leading, unconditional packet drop can bypass userspace.
    /// Keep the compiler's order (including the ID tiebreaker); never walk
    /// past an allow, a rate counter, or an earlier diagnostic rule.
    pub fn ingress_drop_literal(&self, service_id: &str) -> Option<&[u8]> {
        let rule = &self
            .rules
            .iter()
            .find(|c| {
                c.rule.enabled
                    && c.services.contains_key(service_id)
                    && c.rule.filter_type == FilterType::Regex
            })?
            .rule;
        let spec = rule.inspection.as_ref()?;
        if rule.mode != Mode::Enforce
            || rule.action != Action::DropPacket
            || rule.expires_at_ms.is_some()
            || spec.scope != InspectionScope::PacketPayload
            || spec.direction == InspectionDirection::ServerToClient
        {
            return None;
        }
        let mut expr = &rule.expression;
        loop {
            match expr {
                Expression::Scoped {
                    direction: hydra_domain::RuleDirection::ClientToServer,
                    scoped,
                } => expr = scoped,
                Expression::All { all: children } | Expression::Any { any: children }
                    if children.len() == 1 =>
                {
                    expr = &children[0]
                }
                Expression::Predicate {
                    field,
                    op: Comparison::Contains,
                    value: FieldValue::Bytes(bytes),
                } if field == "raw.bytes" => return Some(bytes),
                _ => return None,
            }
        }
    }

    pub fn rule_ids(&self) -> impl Iterator<Item = &str> {
        self.rules.iter().map(|r| r.rule.id.as_str())
    }

    /// The inspection parameters of one compiled rule, for callers that must
    /// honour a spec's completeness contract themselves (packet INLINE).
    pub fn rule_inspection(&self, rule_id: &str) -> Option<hydra_domain::InspectionSpec> {
        self.rules
            .iter()
            .find(|c| c.rule.id == rule_id)
            .and_then(|c| c.rule.inspection.clone())
    }

    /// The configured action of one compiled rule, for callers that map a
    /// checker-decided match onto a verdict themselves (packet INLINE, where
    /// Python rules are never evaluated by the pure engine).
    pub fn rule_action(&self, rule_id: &str) -> Option<hydra_domain::Action> {
        self.rules
            .iter()
            .find(|c| c.rule.id == rule_id)
            .map(|c| c.rule.action.clone())
    }

    /// The IDs of enabled Python rules in this snapshot. The pure engine never
    /// evaluates them; the host runs them through a confined checker worker.
    pub fn python_rule_ids(&self) -> impl Iterator<Item = &str> + '_ {
        self.rules
            .iter()
            .filter(|c| c.rule.enabled && c.rule.filter_type == FilterType::Python)
            .map(|c| c.rule.id.as_str())
    }

    /// The ids of enabled Python rules in this snapshot that govern
    /// `service_id`. The pure engine never evaluates them; the host runs them
    /// through a confined checker worker.
    pub fn python_rule_ids_for(&self, service_id: &str, transport: &Transport) -> Vec<&str> {
        self.rules
            .iter()
            .filter(|c| {
                c.rule.enabled
                    && c.rule.filter_type == FilterType::Python
                    && c.services.contains_key(service_id)
                    && c.services.get(service_id).is_some_and(|t| *t == *transport)
            })
            .map(|c| c.rule.id.as_str())
            .collect()
    }

    /// The capture path must not execute an Inline checker a second time,
    /// competing with the queued packet for a bounded worker slot.
    pub fn diagnostic_python_ids(&self, context: &EvaluationContext<'_>) -> Vec<&str> {
        let inline = self.inline_services.contains(context.service_id);
        self.rules
            .iter()
            .filter(|c| {
                let r = &c.rule;
                r.enabled
                    && r.filter_type == FilterType::Python
                    && (!inline || r.mode != Mode::Enforce)
                    && c.services.get(context.service_id) == Some(&context.transport)
                    && r.expires_at_ms.is_none_or(|t| context.now_ms < t)
                    && r.inspection
                        .as_ref()
                        .is_none_or(|spec| inspection_spec_applies_to_packet(spec, context))
            })
            .map(|c| c.rule.id.as_str())
            .collect()
    }

    /// The ids of enabled **enforce** Python rules that govern one queued
    /// packet: the same gates as the regex packet path — service/transport,
    /// expiry, inspection scope and direction — plus `mode == Enforce`. A
    /// shadow rule must never reach a verdict, an expired rule must never
    /// enforce, and a stream-window scope cannot be decided from one packet's
    /// bytes. The telemetry path keeps the mode-agnostic
    /// [`Self::python_rule_ids_for`]; only this accessor may feed a verdict.
    pub fn python_rule_ids_for_packet(&self, context: &EvaluationContext<'_>) -> Vec<&str> {
        self.rules
            .iter()
            .filter(|c| {
                c.rule.enabled
                    && c.rule.mode == Mode::Enforce
                    && c.rule.filter_type == FilterType::Python
                    && c.services.get(context.service_id) == Some(&context.transport)
                    && !c.rule.expires_at_ms.is_some_and(|t| context.now_ms >= t)
            })
            .filter(|c| {
                c.rule
                    .inspection
                    .as_ref()
                    .is_none_or(|spec| inspection_spec_applies_to_packet(spec, context))
            })
            .map(|c| c.rule.id.as_str())
            .collect()
    }

    pub fn compile(snapshot: RuleSnapshot, services: &[Service]) -> Result<Self, CompileError> {
        if snapshot.rules.len() > MAX_RULES {
            return Err(invalid("rule count exceeds 256"));
        }
        budget::validate(&snapshot)?;
        let mut ids = HashSet::new();
        let mut rules = Vec::new();
        for rule in snapshot.rules {
            if rule.id.is_empty() || rule.id.len() > 128 || !ids.insert(rule.id.clone()) {
                return Err(invalid("invalid or duplicate rule id"));
            }
            if rule.backend != "userspace" || rule.name.len() > 256 || rule.description.len() > 4096
            {
                return Err(invalid("unsupported backend or oversized metadata"));
            }
            if let Action::RateLimit {
                key,
                requests,
                window_ms,
                on_exceed,
            } = &rule.action
                && (key.is_empty()
                    || key.len() > 128
                    || !(1..=1_000_000).contains(requests)
                    || !(50..=3_600_000).contains(window_ms)
                    || !matches!(
                        on_exceed.as_ref(),
                        Action::Block { .. }
                            | Action::DropConnection
                            | Action::DropDatagram
                            | Action::DropPacket
                    ))
            {
                return Err(invalid("invalid rate limit configuration"));
            }
            let enforcement = match &rule.action {
                Action::RateLimit { on_exceed, .. } => on_exceed.as_ref(),
                other => other,
            };
            if rule.additional_service_ids.len() >= 128 {
                return Err(invalid("filter service count exceeds 128"));
            }
            let mut scope = std::collections::HashMap::new();
            // One rule is applied by one data plane. A rule naming services of two different
            // backends could never be applied whole by either, so it would sit pending forever and
            // enforce nowhere. SPEC requires the unsupported combination to be rejected with a
            // structured error instead of being silently dropped by each plane.
            let mut rule_backend: Option<hydra_domain::BackendKind> = None;
            for id in rule.service_ids() {
                let service = services
                    .iter()
                    .find(|service| service.id == id)
                    .ok_or_else(|| invalid("unknown service"))?;
                match rule_backend {
                    None => rule_backend = Some(service.backend_kind()),
                    Some(kind) if kind != service.backend_kind() => {
                        return Err(invalid(&format!(
                            "filter {} spans services of two backends ({} and {}); one filter can \
                             only be applied by one data plane",
                            rule.id,
                            kind.as_str(),
                            service.backend_kind().as_str()
                        )));
                    }
                    Some(_) => {}
                }
                if scope.insert(id.to_owned(), service.transport).is_some() {
                    return Err(invalid("duplicate filter service"));
                }
                capability::validate(&rule, service)?;
                match enforcement {
                    Action::DropConnection if service.transport != Transport::Tcp => {
                        return Err(invalid("drop_connection requires TCP"));
                    }
                    Action::DropDatagram if service.transport != Transport::Udp => {
                        return Err(invalid("drop_datagram requires UDP"));
                    }
                    Action::Block { http_status }
                        if service.transport != Transport::Tcp
                            || service.protocol_id != "http"
                            || !(400..=599).contains(http_status) =>
                    {
                        return Err(invalid("block requires HTTP/TCP and status 400..599"));
                    }
                    Action::Tag { tag } if tag.is_empty() || tag.len() > 128 => {
                        return Err(invalid("tag must contain 1..128 bytes"));
                    }
                    _ => {}
                }
            }
            let mut expression = CompiledExpression::compile(&rule.expression, 1, &mut 0)?;
            if rule.inspection.is_some() {
                expression.bind_inspection_regex();
            }
            let streaming_size = references_size(&rule.expression);
            rules.push(CompiledRule {
                rule,
                services: scope,
                expression,
                streaming_size,
            });
        }
        rules.sort_by(|a, b| {
            b.rule
                .priority
                .cmp(&a.rule.priority)
                .then(a.rule.id.cmp(&b.rule.id))
        });
        Ok(Self {
            revision: snapshot.revision,
            rules,
            inline_services: services
                .iter()
                .filter(|s| s.inspection_mode() == Some(InspectionMode::Inline))
                .map(|s| s.id.clone())
                .collect(),
            windows: std::sync::Mutex::new(Default::default()),
        })
    }
    pub fn evaluate(&self, context: &EvaluationContext<'_>) -> Evaluation {
        self.evaluate_inner(context, false, false, None)
    }
    /// Rehearse only byte-limit rules before forwarding a transport read.
    pub fn evaluate_stream_sizes(&self, context: &EvaluationContext<'_>) -> Evaluation {
        self.evaluate_inner(context, true, false, None)
    }
    /// Evaluate the rules a *single queued packet* can honestly decide:
    /// inspection scopes `PacketPayload`, `Datagram` and legacy field
    /// semantics, filtered by the spec's direction. `StreamWindow` rules are
    /// excluded — their bytes come from the flow window, never from this
    /// packet — and a matching enforce rule with
    /// [`Action::DropPacket`] contributes both the hit and the packet action.
    pub fn evaluate_packet(&self, context: &EvaluationContext<'_>) -> Evaluation {
        self.evaluate_inner(context, false, true, None)
    }

    /// Evaluate only diagnostics belonging to this captured view. A derived
    /// rolling window must never produce a second packet-rule decision.
    pub fn evaluate_capture(&self, context: &EvaluationContext<'_>, window: bool) -> Evaluation {
        self.evaluate_inner(context, false, false, Some(window))
    }

    pub fn has_window_rules(&self) -> bool {
        self.rules.iter().any(|c| {
            c.rule.enabled
                && c.rule
                    .inspection
                    .as_ref()
                    .is_some_and(|s| s.scope == InspectionScope::StreamWindow)
        })
    }
    fn packet_applicable(&self, compiled: &CompiledRule, context: &EvaluationContext<'_>) -> bool {
        // A Python rule's content predicate is decided by an external checker
        // worker, never by the pure engine; the host decides where those
        // rules run. The Guard INLINE packet path is one such host: it holds
        // the queued packet, runs the checker, and applies Match or the
        // rule's `inspection.on_error` fallback (see
        // `hydra_guard::enforcement::inline`).
        if compiled.rule.filter_type == FilterType::Python {
            return false;
        }
        let Some(spec) = compiled.rule.inspection.as_ref() else {
            return true; // legacy field semantics are packet-decidable
        };
        inspection_spec_applies_to_packet(spec, context)
    }
    /// The strictest `on_incomplete` disposition among the enabled inline
    /// rules that govern one queued packet with an incomplete payload. The
    /// payload may be truncated by the copy range or GSO-offloaded, so no
    /// expression outcome over it is reliable: the spec's own completeness
    /// contract decides, or `None` (= allow) when no inline rule applies.
    ///
    /// Python rules participate like regex rules: their applicability is the
    /// same inspection-spec gating (scope and direction), only their content
    /// predicate is external — and the incomplete fallback never consults a
    /// predicate, it applies the rule's own `on_incomplete` disposition.
    pub fn packet_incomplete_fallback(&self, context: &EvaluationContext<'_>) -> bool {
        self.rules
            .iter()
            .filter(|c| {
                c.rule.enabled
                    && c.rule.mode == Mode::Enforce
                    && c.services.get(context.service_id) == Some(&context.transport)
                    && !c.rule.expires_at_ms.is_some_and(|t| context.now_ms >= t)
                    && c.rule
                        .inspection
                        .as_ref()
                        .is_none_or(|spec| inspection_spec_applies_to_packet(spec, context))
            })
            .any(|c| {
                c.rule
                    .inspection
                    .as_ref()
                    .is_some_and(|spec| spec.on_incomplete == InspectionFallback::Deny)
            })
    }
    fn evaluate_inner(
        &self,
        context: &EvaluationContext<'_>,
        size_only: bool,
        packet: bool,
        capture_window: Option<bool>,
    ) -> Evaluation {
        let mut result = Evaluation::default();
        for compiled in &self.rules {
            let r = &compiled.rule;
            if !r.enabled
                || compiled.services.get(context.service_id) != Some(&context.transport)
                || r.expires_at_ms.is_some_and(|t| context.now_ms >= t)
            {
                continue;
            }
            // Python rules are evaluated by an external checker worker; the
            // pure engine never regex-evaluates their content predicate.
            if r.filter_type == FilterType::Python {
                continue;
            }
            if let Some(window) = capture_window
                && let Some(spec) = r.inspection.as_ref()
            {
                if window != (spec.scope == InspectionScope::StreamWindow)
                    || !direction_applies(spec, context)
                {
                    continue;
                }
            } else if capture_window == Some(true) {
                continue;
            }
            if packet && !self.packet_applicable(compiled, context) {
                continue;
            }
            if size_only && !compiled.streaming_size {
                // An earlier explicit allow retains precedence over size limits.
                if r.mode == Mode::Enforce
                    && r.action == Action::Allow
                    && compiled.expression.matches(context.fields)
                {
                    result.action = Some(Action::Allow);
                    break;
                }
                continue;
            }
            let enforcement = match &r.action {
                Action::RateLimit { on_exceed, .. } => on_exceed.as_ref(),
                other => other,
            };
            if matches!(enforcement, Action::Block { .. }) && !context.safe_http {
                continue;
            }
            if compiled.expression.matches(context.fields) {
                let action = if let Action::RateLimit {
                    key,
                    requests,
                    window_ms,
                    on_exceed,
                } = &r.action
                {
                    let key = match context.fields.get(key) {
                        Some(FieldValue::String(v)) if v.len() <= 256 => v.clone(),
                        Some(FieldValue::Int(v)) => v.to_string(),
                        Some(FieldValue::Uint(v)) => v.to_string(),
                        _ => continue,
                    };
                    let bucket = format!("{}:{}{}", r.id.len(), r.id, context.service_id);
                    let exceeded = self
                        .windows
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .exceeds(&bucket, key, *requests, *window_ms, context.now_ms);
                    if exceeded.is_none() {
                        result.state_exhausted = true;
                    }
                    // On rate-state exhaustion a *new* key is not exceeded: the
                    // counters cannot support an enforcement decision over a
                    // key they never saw, so enforcing `on_exceed` would
                    // invent a verdict. The exhaustion is flagged
                    // (`state_exhausted`) and existing keys continue to be
                    // enforced normally.
                    if exceeded.unwrap_or(false) {
                        Some(on_exceed.as_ref().clone())
                    } else {
                        None
                    }
                } else {
                    Some(r.action.clone())
                };
                result.hits.push(RuleHit {
                    blocked: r.mode == Mode::Enforce
                        && matches!(
                            action,
                            Some(
                                Action::Block { .. }
                                    | Action::DropConnection
                                    | Action::DropDatagram
                                    | Action::DropPacket
                            )
                        ),
                    rule_id: r.id.clone(),
                    mode: r.mode,
                    action: r.action.clone(),
                });
                if r.mode == Mode::Enforce
                    && matches!(
                        action,
                        Some(
                            Action::Allow
                                | Action::Block { .. }
                                | Action::DropConnection
                                | Action::DropDatagram
                                | Action::DropPacket
                        )
                    )
                {
                    result.action = action;
                    break;
                }
            }
        }
        result
    }
}
/// Whether one inspection spec's scope and direction can be decided from a
/// single queued packet's fields. Shared by the regex packet path
/// (`packet_applicable`) and the python verdict path
/// (`python_rule_ids_for_packet`): both must apply the same packet-level
/// applicability, differing only in the python exclusion.
fn inspection_spec_applies_to_packet(
    spec: &hydra_domain::InspectionSpec,
    context: &EvaluationContext<'_>,
) -> bool {
    if matches!(spec.scope, InspectionScope::StreamWindow) {
        return false;
    }
    direction_applies(spec, context)
}

fn direction_applies(spec: &hydra_domain::InspectionSpec, context: &EvaluationContext<'_>) -> bool {
    if matches!(spec.direction, InspectionDirection::Both) {
        return true;
    }
    let direction = match context.fields.get("direction") {
        Some(FieldValue::String(s)) if s == "client_to_server" => {
            Some(InspectionDirection::ClientToServer)
        }
        Some(FieldValue::String(s)) if s == "server_to_client" => {
            Some(InspectionDirection::ServerToClient)
        }
        _ => None,
    };
    match (spec.direction, direction) {
        (_, None) => true, // no direction known: the spec cannot exclude
        (InspectionDirection::ClientToServer, Some(d)) => d == InspectionDirection::ClientToServer,
        (InspectionDirection::ServerToClient, Some(d)) => d == InspectionDirection::ServerToClient,
        (InspectionDirection::Both, _) => true,
    }
}
fn references_size(expression: &Expression) -> bool {
    match expression {
        Expression::All { all } | Expression::Any { any: all } => all.iter().any(references_size),
        Expression::Scoped { scoped, .. } => references_size(scoped),
        Expression::Not { not } => references_size(not),
        Expression::Predicate { field, .. } => matches!(
            field.as_str(),
            "body.size" | "transfer.bytes" | "http.body_length"
        ),
    }
}
/// Backend abstraction deliberately independent of sockets, storage and control transport.
pub trait NetworkFilterBackend: Send + Sync {
    fn evaluate(&self, snapshot: &CompiledSnapshot, context: &EvaluationContext<'_>) -> Evaluation;
}
#[derive(Default)]
pub struct UserspaceBackend;
impl NetworkFilterBackend for UserspaceBackend {
    fn evaluate(&self, snapshot: &CompiledSnapshot, context: &EvaluationContext<'_>) -> Evaluation {
        snapshot.evaluate(context)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hydra_domain::{Backend, GuardBackend};
    use std::collections::BTreeMap;

    /// An inline-mode guard service named `svc` over TCP.
    fn inline_service() -> Service {
        Service {
            backend: Backend::Guard(GuardBackend {
                interfaces: vec!["lab0".into()],
                local_addresses: vec!["10.213.77.1".parse().unwrap()],
                service_ports: vec![21080],
                inspection_mode: Some(InspectionMode::Inline),
                on_unavailable: hydra_domain::UnavailablePolicy::Allow,
            }),
            id: "svc".into(),
            transport: Transport::Tcp,
            protocol_id: "raw".into(),
            enabled: true,
            retain_history: true,
            framing: None,
            relay: None,
        }
    }

    fn compile_one(rule: Rule) -> CompiledSnapshot {
        CompiledSnapshot::compile(
            RuleSnapshot {
                revision: 1,
                rules: vec![rule],
            },
            &[inline_service()],
        )
        .expect("rule compiles")
    }

    fn context(fields: &BTreeMap<String, FieldValue>) -> EvaluationContext<'_> {
        EvaluationContext {
            service_id: "svc",
            transport: Transport::Tcp,
            fields,
            now_ms: 0,
            safe_http: false,
        }
    }

    fn fields_with(entries: &[(&str, FieldValue)]) -> BTreeMap<String, FieldValue> {
        entries
            .iter()
            .map(|(k, v)| ((*k).to_owned(), v.clone()))
            .collect()
    }

    /// `packet.size` is packet-local metadata: it needs no stream
    /// reconstruction, and a bound over it decides from one packet's fields.
    #[test]
    fn packet_size_is_packet_local_and_decides() {
        let expression = Expression::Predicate {
            field: "packet.size".into(),
            op: Comparison::Lt,
            value: FieldValue::Uint(100),
        };
        let rule = Rule {
            id: "size".into(),
            service_id: "svc".into(),
            additional_service_ids: vec![],
            name: "size".into(),
            description: String::new(),
            enabled: true,
            mode: Mode::Enforce,
            priority: 1,
            expression,
            action: Action::DropPacket,
            backend: "userspace".into(),
            expires_at_ms: None,
            filter_type: Default::default(),
            inspection: None,
        };
        let snapshot = compile_one(rule);
        let small = fields_with(&[("packet.size", FieldValue::Uint(44))]);
        let big = fields_with(&[("packet.size", FieldValue::Uint(1500))]);
        let missing = fields_with(&[("raw.bytes", FieldValue::Bytes(b"x".to_vec()))]);
        assert_eq!(
            snapshot.evaluate_packet(&context(&small)).action,
            Some(Action::DropPacket)
        );
        assert_eq!(snapshot.evaluate_packet(&context(&big)).action, None);
        // A missing field is an unknown, never a definitive negative that
        // would drop or allow on invented data.
        assert_eq!(snapshot.evaluate_packet(&context(&missing)).action, None);
    }

    /// On rate-state cardinality exhaustion a new key is *not* exceeded: the
    /// rule must not enforce a decision the counters cannot support, and the
    /// exhaustion must be flagged (report recommendation on rate.rs).
    #[test]
    fn rate_cardinality_exhaustion_counts_not_exceeded_and_flags_state() {
        let rule = Rule {
            id: "rate".into(),
            service_id: "svc".into(),
            additional_service_ids: vec![],
            name: "rate".into(),
            description: String::new(),
            enabled: true,
            mode: Mode::Enforce,
            priority: 1,
            expression: Expression::Predicate {
                field: "direction".into(),
                op: Comparison::Eq,
                value: FieldValue::String("client_to_server".into()),
            },
            action: Action::RateLimit {
                key: "network.src_ip".into(),
                requests: 1,
                window_ms: 50_000,
                on_exceed: Box::new(Action::DropPacket),
            },
            backend: "userspace".into(),
            expires_at_ms: None,
            filter_type: Default::default(),
            inspection: None,
        };
        let snapshot = compile_one(rule);
        for n in 0..1024u32 {
            let fields = fields_with(&[
                ("direction", FieldValue::String("client_to_server".into())),
                ("network.src_ip", FieldValue::String(n.to_string())),
            ]);
            let evaluation = snapshot.evaluate_packet(&context(&fields));
            assert!(
                evaluation.action.is_none() && !evaluation.state_exhausted,
                "key {n} must be a normal non-exceeded evaluation: {evaluation:?}"
            );
        }
        let fields = fields_with(&[
            ("direction", FieldValue::String("client_to_server".into())),
            ("network.src_ip", FieldValue::String("new-key".into())),
        ]);
        let evaluation = snapshot.evaluate_packet(&context(&fields));
        assert!(
            evaluation.state_exhausted,
            "exhaustion must be surfaced: {evaluation:?}"
        );
        assert_eq!(
            evaluation.action, None,
            "an exhausted counter must not invent an enforcement decision"
        );
    }

    /// The incomplete-payload fallback must consult python rules like regex
    /// rules: their `on_incomplete` disposition applies in the packet's own
    /// direction only (report finding on packet_incomplete_fallback).
    #[test]
    fn incomplete_fallback_applies_direction_gated_python_rules() {
        let rule = Rule {
            id: "py-c2s".into(),
            service_id: "svc".into(),
            additional_service_ids: vec![],
            name: "py".into(),
            description: String::new(),
            enabled: true,
            mode: Mode::Enforce,
            priority: 1,
            expression: Expression::Predicate {
                field: "raw.bytes".into(),
                op: Comparison::Contains,
                value: FieldValue::Bytes(b"x".to_vec()),
            },
            action: Action::DropPacket,
            backend: "userspace".into(),
            expires_at_ms: None,
            filter_type: FilterType::Python,
            inspection: Some(hydra_domain::InspectionSpec {
                version: 1,
                scope: InspectionScope::PacketPayload,
                direction: InspectionDirection::ClientToServer,
                on_incomplete: InspectionFallback::Deny,
                on_error: InspectionFallback::Allow,
                window_bytes: None,
            }),
        };
        let snapshot = compile_one(rule);
        let c2s = fields_with(&[("direction", FieldValue::String("client_to_server".into()))]);
        let s2c = fields_with(&[("direction", FieldValue::String("server_to_client".into()))]);
        assert!(
            snapshot.packet_incomplete_fallback(&context(&c2s)),
            "applicable python rule's on_incomplete deny must hold"
        );
        assert!(
            !snapshot.packet_incomplete_fallback(&context(&s2c)),
            "a direction-excluded python rule must not deny the reply"
        );
    }
}
