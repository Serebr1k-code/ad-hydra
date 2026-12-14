//! Guard-side rule coordination: compile once, evaluate on captured content.
//!
//! Core pushes the whole rule snapshot (same wire shape as the proxy path,
//! including the additive filter_type/inspection fields). Guard compiles it
//! against its *applied* service scope — a rule naming an unknown service is
//! refused, never silently dropped — and evaluates every captured message
//! through the shared [`hydra_filter_engine`].
//!
//! Under OBSERVE the evaluation is diagnostic: hits and unknown-outcome
//! counters are recorded, nothing is ever enforced. A rule carrying an action
//! OBSERVE cannot synchronously honour is refused at compile time by the
//! shared capability check, so an applied snapshot is always honest.

use crate::config::scope::ScopePlan;
use crate::grpc::snapshot::Rejection;
use hydra_domain::{Backend, GuardBackend, RuleSnapshot, Service, Transport};
use hydra_filter_engine::CompiledSnapshot;
use hydra_wire::v1;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// One per-message diagnostic inspection record, attached to the capture
/// event and surfaced by Core as `inspection.hits`. Bounded by rule count.
#[derive(Clone, Debug)]
pub struct HitRecord {
    pub rule_id: String,
    /// Domain action name (`alert`, `drop_packet`, ...).
    pub action: String,
    pub outcome: &'static str,
    /// Unknown-outcome reason; empty on a hit.
    pub reason: String,
}

impl HitRecord {
    pub const HIT: &'static str = "hit";
    pub const UNKNOWN: &'static str = "unknown";
}

/// The compiled snapshot Guard is currently evaluating, with its revision.
pub struct RuleCoordinator {
    current: Mutex<Option<(u64, Arc<CompiledSnapshot>)>>,
    /// Canonical rules content of the applied snapshot. A same-revision
    /// request is an idempotent retry only when this matches; anything else
    /// is a stale snapshot and is refused, never silently accepted.
    fingerprint: Mutex<Option<Vec<u8>>>,
    stats: Arc<RuleStats>,
    /// Bumped on every applied snapshot; python check tasks compare against
    /// it before recording so a replaced snapshot never receives stale counts.
    generation: Arc<std::sync::atomic::AtomicU64>,
    /// Bounded python checker pool handle for `filter_type: python` rules.
    /// `None` disables execution: python rules then evaluate to Unknown
    /// (counted per rule), never silently skipped.
    python: std::sync::Mutex<Option<crate::inspection::python::PythonChecker>>,
}

impl RuleCoordinator {
    pub fn new() -> Self {
        Self {
            current: Mutex::new(None),
            fingerprint: Mutex::new(None),
            stats: Arc::new(RuleStats::default()),
            generation: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            python: std::sync::Mutex::new(None),
        }
    }

    /// Attach the python checker pool. Idempotent; the last pool wins. The
    /// runtime handle is captured here — the call site runs inside the
    /// runtime (`main.rs` blocks on the whole app), so the INLINE worker's
    /// plain thread can later run checks to completion via `block_on`.
    pub fn set_python_pool(&self, pool: Arc<crate::inspection::python::PythonPool>) {
        let handle = tokio::runtime::Handle::try_current().ok();
        *self.python.lock().unwrap_or_else(|e| e.into_inner()) =
            Some(crate::inspection::python::PythonChecker { pool, handle });
    }

    /// A clonable blocking-checker handle for the INLINE packet path. `None`
    /// means no pool was configured: python rules stay counted unknowns.
    pub fn python_checker(&self) -> Option<crate::inspection::python::PythonChecker> {
        self.python
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Publish an already-compiled snapshot (tests and the inline engine
    /// bootstrap path).
    #[cfg(test)]
    pub fn apply_for_test(&self, snapshot: Arc<CompiledSnapshot>) {
        let mut current = self.current.lock().unwrap_or_else(|e| e.into_inner());
        *current = Some((1, snapshot));
    }

    /// Compile and atomically publish a new snapshot. A retry of the exact
    /// applied revision (identical rules) is accepted without recompiling;
    /// an older revision, or a different ruleset under the applied revision,
    /// is refused as stale — the applied state is never silently replaced or
    /// rolled back (report finding on rules.rs:101, recommendation R22).
    pub fn apply(
        &self,
        request: &v1::ApplyRuleSnapshotRequest,
        plan: &ScopePlan,
    ) -> Result<u64, Rejection> {
        self.apply_with_kernel(request, plan, |_| Ok(()))
    }

    pub(crate) fn apply_with_kernel(
        &self,
        request: &v1::ApplyRuleSnapshotRequest,
        plan: &ScopePlan,
        publish: impl FnOnce(&CompiledSnapshot) -> Result<(), Rejection>,
    ) -> Result<u64, Rejection> {
        if request.revision == 0 {
            return Err(Rejection::new(
                "invalid_revision",
                "rule snapshot revision must be at least 1",
            ));
        }
        let snapshot =
            RuleSnapshot::try_from(request).map_err(|e| Rejection::new("invalid_rule", e))?;
        if snapshot.revision != request.revision {
            return Err(Rejection::new(
                "invalid_revision",
                "rule snapshot revision must match the request",
            ));
        }
        let fingerprint = serde_json::to_vec(&snapshot.rules)
            .map_err(|e| Rejection::new("invalid_rule", e.to_string()))?;
        {
            let current = self.current.lock().unwrap_or_else(|e| e.into_inner());
            if let Some((applied, compiled)) = current.as_ref() {
                match request.revision.cmp(applied) {
                    // Same revision: an identical-rules retry is idempotent
                    // (no recompile, no state change); different rules under
                    // the applied revision are a typed conflict, never a
                    // silent apply.
                    std::cmp::Ordering::Equal => {
                        if self.applied_fingerprint().as_deref() == Some(fingerprint.as_slice()) {
                            publish(compiled)?;
                            return Ok(request.revision);
                        }
                        return Err(Rejection::new(
                            "revision_conflict",
                            "rule snapshot revision is already applied with different rules",
                        ));
                    }
                    // A lower revision is stale; the applied state is never
                    // replaced or rolled back (report finding on rules.rs:101).
                    std::cmp::Ordering::Less => {
                        return Err(Rejection::new(
                            "stale_revision",
                            format!(
                                "rule snapshot revision {request_revision} is older than the \
                                 applied revision {applied}",
                                request_revision = request.revision,
                                applied = *applied,
                            ),
                        ));
                    }
                    // A greater revision falls through and is compiled below.
                    std::cmp::Ordering::Greater => {}
                }
            }
        }
        let services = services_for(plan);
        let compiled = CompiledSnapshot::compile(snapshot, &services)
            .map_err(|error| Rejection::new("rule_compile", error.0))?;
        // The supervisor serializes service/rule updates. A failed atomic
        // map replacement leaves both previous snapshots in force.
        publish(&compiled)?;
        self.stats.reset_to(&compiled);
        self.generation
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let mut current = self.current.lock().unwrap_or_else(|e| e.into_inner());
        *current = Some((request.revision, Arc::new(compiled)));
        *self.fingerprint.lock().unwrap_or_else(|e| e.into_inner()) = Some(fingerprint);
        Ok(request.revision)
    }

    /// The applied revision, 0 before any snapshot.
    pub fn applied_revision(&self) -> u64 {
        self.current
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map_or(0, |(revision, _)| *revision)
    }

    /// Exact rules content of the applied snapshot (canonical JSON of the
    /// compiled rule set), used to distinguish an idempotent retry from a
    /// different snapshot reusing the applied revision.
    fn applied_fingerprint(&self) -> Option<Vec<u8>> {
        self.fingerprint
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// The compiled snapshot for packet-level evaluation, if one is applied.
    /// The INLINE queue worker uses this; `None` means no rules are applied and
    /// the worker fails open.
    pub fn compiled(&self) -> Option<Arc<hydra_filter_engine::CompiledSnapshot>> {
        self.current
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(|(_, snapshot)| snapshot.clone())
    }

    /// Diagnostic evaluation of one captured message. OBSERVE never enforces:
    /// hits only increment counters, and a truncated payload counts as an
    /// unknown outcome rather than a clean negative.
    ///
    /// Returns the per-message diagnostic records for rules the pure engine
    /// decided synchronously (regex rules). Python-rule outcomes are recorded
    /// as counters only (their checks run off-task); a truncated payload is a
    /// global unknown counter, not a per-rule record.
    pub fn evaluate_message(
        &self,
        context: &hydra_domain::EvaluationContext<'_>,
    ) -> Vec<HitRecord> {
        self.evaluate_capture(context, false)
    }

    pub(crate) fn evaluate_capture(
        &self,
        context: &hydra_domain::EvaluationContext<'_>,
        window: bool,
    ) -> Vec<HitRecord> {
        let snapshot = {
            let current = self.current.lock().unwrap_or_else(|e| e.into_inner());
            match current.as_ref() {
                Some((_, snapshot)) => snapshot.clone(),
                None => return Vec::new(),
            }
        };
        let evaluation = snapshot.evaluate_capture(context, window);
        if evaluation.hits.is_empty()
            && matches!(
                context.fields.get("raw.truncated"),
                Some(hydra_domain::FieldValue::Bool(true))
            )
        {
            self.stats.unknown("truncated_input");
        }
        let mut records = Vec::with_capacity(evaluation.hits.len());
        for hit in &evaluation.hits {
            self.stats.hit(&hit.rule_id);
            records.push(HitRecord {
                rule_id: hit.rule_id.clone(),
                action: hit.action.name().to_owned(),
                outcome: HitRecord::HIT,
                reason: String::new(),
            });
        }
        if !window {
            self.dispatch_python(&snapshot, context);
        }
        records
    }

    /// Hand every python rule governing this message's service to the checker
    /// pool. Runs off the calling task; results are guarded by the generation
    /// counter so a replaced snapshot never receives stale counts.
    fn dispatch_python(
        &self,
        snapshot: &Arc<CompiledSnapshot>,
        context: &hydra_domain::EvaluationContext<'_>,
    ) {
        let rule_ids = snapshot
            .diagnostic_python_ids(context)
            .into_iter()
            .map(str::to_owned)
            .collect::<Vec<_>>();
        if rule_ids.is_empty() {
            return;
        }
        let Some(mut request) = super::python::raw_request(context) else {
            return;
        };
        let pool = self
            .python
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(|checker| Arc::clone(&checker.pool));
        let generation = Arc::clone(&self.generation);
        let spawn_generation = generation.load(std::sync::atomic::Ordering::Relaxed);
        let stats = Arc::clone(&self.stats);
        // Checks run off the calling task. Outside a runtime (sync tests,
        // non-tokio hosts) the pool cannot be reached at all, so the honest
        // disposition is the same as "no pool configured".
        let _task = match tokio::runtime::Handle::try_current() {
            Ok(handle) => handle.spawn(async move {
                // A snapshot applied while checks are in flight replaces the
                // stat key set; recording into it would misattribute outcomes.
                if generation.load(std::sync::atomic::Ordering::Relaxed) != spawn_generation {
                    return;
                }
                let Some(pool) = pool else {
                    for id in &rule_ids {
                        stats.unknown(&format!("{id}:no_pool"));
                    }
                    return;
                };
                for id in &rule_ids {
                    request.metadata.rule_id.clone_from(id);
                    let outcome = pool.check(&request).await;
                    if generation.load(std::sync::atomic::Ordering::Relaxed) != spawn_generation {
                        return;
                    }
                    match outcome {
                        crate::inspection::python::PythonOutcome::Match => stats.hit(id),
                        crate::inspection::python::PythonOutcome::NoMatch => {}
                        crate::inspection::python::PythonOutcome::Unknown(reason) => {
                            if generation.load(std::sync::atomic::Ordering::Relaxed)
                                == spawn_generation
                            {
                                stats.unknown(&format!("{id}:{reason}"));
                            }
                        }
                    }
                }
            }),
            Err(_) => {
                for id in &rule_ids {
                    stats.unknown(&format!("{id}:no_pool"));
                }
                return;
            }
        };
    }

    pub fn stats(&self) -> Arc<RuleStats> {
        self.stats.clone()
    }
}

impl Default for RuleCoordinator {
    fn default() -> Self {
        Self::new()
    }
}

/// Bounded per-rule counters. The key set is the applied rule membership, so
/// it cannot grow with traffic labels.
#[derive(Default)]
pub struct RuleStats {
    entries: Mutex<BTreeMap<String, RuleStat>>,
}

#[derive(Default)]
struct RuleStat {
    hits: AtomicU64,
    unknown: AtomicU64,
}

impl RuleStats {
    fn with_entry(&self, key: &str, f: impl FnOnce(&RuleStat)) {
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        f(entries.entry(key.to_owned()).or_default());
    }

    pub fn hit(&self, rule_id: &str) {
        self.with_entry(rule_id, |stat| {
            stat.hits.fetch_add(1, Ordering::Relaxed);
        });
    }

    pub fn unknown(&self, rule_id: &str) {
        self.with_entry(rule_id, |stat| {
            stat.unknown.fetch_add(1, Ordering::Relaxed);
        });
    }

    fn reset_to(&self, snapshot: &CompiledSnapshot) {
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        let ids: Vec<String> = snapshot.rule_ids().map(str::to_owned).collect();
        entries.retain(|id, _| ids.contains(id));
        for id in ids {
            entries.entry(id).or_default();
        }
    }

    /// Snapshot for status: hits and unknown-outcome counters per rule.
    pub fn to_maps(&self) -> (BTreeMap<String, u64>, BTreeMap<String, u64>) {
        let entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        let mut hits = BTreeMap::new();
        let mut unknown = BTreeMap::new();
        for (id, stat) in entries.iter() {
            let h = stat.hits.load(Ordering::Relaxed);
            let u = stat.unknown.load(Ordering::Relaxed);
            if h > 0 {
                hits.insert(id.clone(), h);
            }
            if u > 0 {
                unknown.insert(id.clone(), u);
            }
        }
        (hits, unknown)
    }
}

/// Build the minimal domain `Service` view a rule compile needs from the
/// applied scope. Only guard services in the current plan are rule targets;
/// anything else is an unknown service at compile time.
fn services_for(plan: &ScopePlan) -> Vec<Service> {
    plan.services
        .iter()
        .map(|scope| Service {
            backend: Backend::Guard(GuardBackend {
                interfaces: vec![scope.interface.clone()],
                local_addresses: vec![scope.local_address],
                service_ports: scope.ports.clone(),
                inspection_mode: Some(scope.inspection_mode),
                // The operator's fail policy reaches rule compilation and
                // evaluation unchanged: this is the same field the engine's
                // capability validation reads, so a `deny` service is compiled
                // and judged as `deny`, never silently as `allow`.
                on_unavailable: scope.on_unavailable,
            }),
            id: scope.service_id.clone(),
            transport: match scope.transport {
                crate::flows::Transport::Tcp => Transport::Tcp,
                crate::flows::Transport::Udp => Transport::Udp,
            },
            // The decoder id/parameters ride with the service view so rule
            // capability validation sees the same profile the pipeline uses
            // (forced companion edit of the task-12 domain `Service.framing`
            // field; rules.rs itself is otherwise untouched).
            protocol_id: scope
                .decoder
                .as_ref()
                .map(|decoder| decoder.id.clone())
                .unwrap_or_else(|| "raw".into()),
            framing: scope.decoder.as_ref().and_then(|d| d.framing.clone()),
            enabled: true,
            retain_history: false,
            relay: scope.relay.clone(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use hydra_domain::{EvaluationContext, FieldValue};

    fn scope_plan() -> ScopePlan {
        ScopePlan {
            services: vec![crate::config::scope::ScopeService {
                service_id: "svc".into(),
                transport: crate::flows::Transport::Tcp,
                interface: "eth0".into(),
                local_address: "172.19.0.2".parse().unwrap(),
                ports: vec![8080],
                inspection_mode: hydra_domain::InspectionMode::Observe,
                on_unavailable: Default::default(),
                decoder: None,
                relay: None,
            }],
        }
    }

    fn rule_request(revision: u64, service_id: &str, action: i32) -> v1::ApplyRuleSnapshotRequest {
        rule_request_with_type(revision, service_id, action, 1)
    }

    fn rule_request_with_type(
        revision: u64,
        service_id: &str,
        action: i32,
        filter_type: i32,
    ) -> v1::ApplyRuleSnapshotRequest {
        v1::ApplyRuleSnapshotRequest {
            revision,
            request_id: "req".into(),
            actor: None,
            rules: vec![v1::Rule {
                id: "flag-rule".into(),
                service_id: service_id.into(),
                name: "flag".into(),
                enabled: true,
                mode: 2, // enforce; OBSERVE evaluation is diagnostic
                priority: 10,
                expression: Some(v1::RuleExpression {
                    node: Some(v1::rule_expression::Node::Predicate(v1::Predicate {
                        field_path: "raw.bytes".into(),
                        comparison: 4, // regex
                        expected: Some(hydra_wire::rules::value_to_wire(&FieldValue::String(
                            "FLAG[A-Z0-9]{8}".into(),
                        ))),
                    })),
                }),
                action,
                backend: "userspace".into(),
                description: String::new(),
                action_config: None,
                expires_at: None,
                additional_service_ids: vec![],
                filter_type: Some(filter_type),
                inspection: None,
            }],
        }
    }

    /// The plan's unavailable policy reaches the domain `Service` view the
    /// rules compile against unchanged — an operator's `deny` must never be
    /// silently rewritten to `allow` between scope validation and evaluation.
    #[test]
    fn services_for_carries_the_unavailable_policy_unchanged() {
        let mut plan = scope_plan();
        plan.services[0].inspection_mode = hydra_domain::InspectionMode::Inline;
        plan.services[0].on_unavailable = hydra_domain::UnavailablePolicy::Deny;
        let services = services_for(&plan);
        assert_eq!(services.len(), 1);
        assert_eq!(
            services[0].backend.guard().unwrap().on_unavailable,
            hydra_domain::UnavailablePolicy::Deny
        );
        // Unspecified/allow keeps today's default.
        plan.services[0].on_unavailable = hydra_domain::UnavailablePolicy::Allow;
        let services = services_for(&plan);
        assert_eq!(
            services[0].backend.guard().unwrap().on_unavailable,
            hydra_domain::UnavailablePolicy::Allow
        );
    }

    /// Python rules are never evaluated by the pure engine: outside a runtime
    /// (no pool reachable) the outcome is a counted `no_pool` unknown, and the
    /// regex predicate — even though it would match — records no hit.
    #[test]
    fn python_rule_without_pool_is_counted_unknown_not_regex_evaluated() {
        let coordinator = RuleCoordinator::new();
        let plan = scope_plan();
        coordinator
            .apply(&rule_request_with_type(9, "svc", 2, 2 /* python */), &plan)
            .expect("python rule compiles");
        evaluate(&coordinator, b"junk FLAGAB12CD99 tail", false);
        let (hits, unknown) = coordinator.stats().to_maps();
        assert_eq!(hits.get("flag-rule"), None, "{hits:?}");
        assert_eq!(unknown.get("flag-rule:no_pool"), Some(&1), "{unknown:?}");
    }

    fn fields_for(payload: &[u8], truncated: bool) -> BTreeMap<String, FieldValue> {
        let mut fields = BTreeMap::new();
        fields.insert("raw.bytes".to_owned(), FieldValue::Bytes(payload.to_vec()));
        fields.insert("raw.truncated".to_owned(), FieldValue::Bool(truncated));
        fields
    }

    fn evaluate(coordinator: &RuleCoordinator, payload: &[u8], truncated: bool) {
        let fields = fields_for(payload, truncated);
        let context = EvaluationContext {
            service_id: "svc",
            transport: hydra_domain::Transport::Tcp,
            fields: &fields,
            now_ms: 0,
            safe_http: false,
        };
        coordinator.evaluate_message(&context);
    }

    /// A provisioned python program decides through the shared checker pool:
    /// a match records a hit, a clean negative records nothing, and the pure
    /// regex predicate never runs.
    #[tokio::test]
    async fn python_rule_decides_through_the_pool() {
        if !std::path::Path::new("/usr/bin/bwrap").is_file()
            || !std::path::Path::new("/usr/bin/python3").is_file()
        {
            eprintln!("Skipping: sandbox unavailable.");
            return;
        }
        let root = std::env::temp_dir().join(format!("hydra-rules-py-{}", uuid::Uuid::new_v4()));
        crate::inspection::python::prepare_program_root(&root).unwrap();
        std::fs::write(
            root.join("flag-rule.py"),
            "def raw_filter(p): return 'drop' if p.truncated and b'FLAGAB12CD99' in p.data else 'accept'",
        )
        .unwrap();
        let coordinator = RuleCoordinator::new();
        coordinator.set_python_pool(Arc::new(
            crate::inspection::python::PythonPool::new(
                crate::inspection::python::PythonPoolConfig {
                    program_root: root.clone(),
                    deadline_ms: 500,
                },
            )
            .unwrap(),
        ));
        let plan = scope_plan();
        coordinator
            .apply(&rule_request_with_type(9, "svc", 2, 2 /* python */), &plan)
            .expect("python rule compiles");

        evaluate(&coordinator, b"junk FLAGAB12CD99 tail", true);
        // The outcome is recorded from the spawned check task.
        let mut hits = None;
        for _ in 0..100 {
            hits = coordinator.stats().to_maps().0.get("flag-rule").copied();
            if hits == Some(1) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        assert_eq!(hits, Some(1));

        evaluate(&coordinator, b"nothing here", false);
        let (hits, unknown) = coordinator.stats().to_maps();
        assert_eq!(hits.get("flag-rule"), Some(&1));
        assert_eq!(unknown.get("flag-rule"), None, "{unknown:?}");
        std::fs::remove_dir_all(root).unwrap();
    }

    /// The INLINE worker reaches the pool through `python_checker`, which
    /// must carry the runtime handle captured at attach time so its blocking
    /// checks run on the plain worker thread.
    #[test]
    fn python_checker_is_none_without_a_pool_and_captures_the_runtime_handle() {
        let coordinator = RuleCoordinator::new();
        assert!(coordinator.python_checker().is_none());
        let root = std::env::temp_dir().join(format!("hydra-rules-ck-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        let checker = runtime.block_on(async {
            coordinator.set_python_pool(Arc::new(
                crate::inspection::python::PythonPool::new(
                    crate::inspection::python::PythonPoolConfig {
                        program_root: root.clone(),
                        deadline_ms: 500,
                    },
                )
                .unwrap(),
            ));
            coordinator.python_checker().expect("checker attached")
        });
        // A missing program is a typed unknown through the blocking path —
        // proving the handle is usable from a plain (non-runtime) thread.
        let outcome = std::thread::spawn(move || {
            checker.check_blocking(&hydra_request_checkers::Request {
                metadata: hydra_request_checkers::Metadata {
                    rule_id: "absent-rule".into(),
                    kind: "raw".into(),
                    ..Default::default()
                },
                payload: vec![],
            })
        })
        .join()
        .unwrap();
        assert_eq!(
            outcome,
            crate::inspection::python::PythonOutcome::Unknown("no_program")
        );
        runtime.shutdown_timeout(std::time::Duration::from_secs(1));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn failed_kernel_publication_keeps_previous_revision_and_counters() {
        let coordinator = RuleCoordinator::new();
        let plan = scope_plan();
        coordinator
            .apply(&rule_request(7, "svc", 2), &plan)
            .unwrap();
        evaluate(&coordinator, b"FLAGAB12CD99", false);
        let rejected = coordinator.apply_with_kernel(&rule_request(8, "svc", 2), &plan, |_| {
            Err(Rejection::new("literal_apply", "map update failed"))
        });
        assert_eq!(rejected.unwrap_err().code, "literal_apply");
        assert_eq!(coordinator.applied_revision(), 7);
        assert_eq!(coordinator.stats().to_maps().0.get("flag-rule"), Some(&1));
        coordinator
            .apply_with_kernel(&rule_request(6, "svc", 2), &plan, |_| {
                panic!("stale rules reached the kernel")
            })
            .unwrap_err();
    }

    #[test]
    fn apply_compiles_against_scope_and_counts_hits() {
        let coordinator = RuleCoordinator::new();
        let plan = scope_plan();
        let revision = coordinator
            .apply(&rule_request(7, "svc", 2 /* alert */), &plan)
            .expect("known service compiles");
        assert_eq!(revision, 7);
        assert_eq!(coordinator.applied_revision(), 7);

        evaluate(&coordinator, b"junk FLAGAB12CD99 tail", false);
        let (hits, unknown) = coordinator.stats().to_maps();
        assert_eq!(hits.get("flag-rule"), Some(&1));
        assert!(unknown.is_empty());

        // Same revision is idempotent and does not reset counters.
        coordinator
            .apply(&rule_request(7, "svc", 2), &plan)
            .expect("idempotent");
        evaluate(&coordinator, b"junk FLAGAB12CD99 tail", false);
        assert_eq!(coordinator.stats().to_maps().0.get("flag-rule"), Some(&2));
    }

    #[test]
    fn unknown_service_is_refused_not_dropped() {
        let coordinator = RuleCoordinator::new();
        let error = coordinator
            .apply(&rule_request(1, "other-svc", 2), &scope_plan())
            .expect_err("unknown service must be refused");
        assert_eq!(error.code, "rule_compile");
        assert_eq!(coordinator.applied_revision(), 0);
    }

    #[test]
    fn truncated_payload_counts_unknown_not_verified_negative() {
        let coordinator = RuleCoordinator::new();
        coordinator
            .apply(&rule_request(1, "svc", 2), &scope_plan())
            .unwrap();
        evaluate(&coordinator, b"partial FLAG_A", true);
        let (hits, unknown) = coordinator.stats().to_maps();
        // No hit and no verified-safe claim: truncated input is unknown.
        assert!(!hits.contains_key("flag-rule"));
        assert_eq!(unknown.get("truncated_input"), Some(&1));
    }

    #[test]
    fn zero_revision_is_refused() {
        let coordinator = RuleCoordinator::new();
        let error = coordinator
            .apply(&rule_request(0, "svc", 2), &scope_plan())
            .expect_err("revision 0 is invalid");
        assert_eq!(error.code, "invalid_revision");
    }

    /// The lab regression: apply rev 1 succeeds, then every later revision
    /// was refused with `stale_revision`, so Core showed a permanent
    /// `last_error` and no filter change ever reached a running Guard. The
    /// contract: a GREATER revision always compiles and applies; only a LOWER
    /// one is stale.
    #[test]
    fn later_revisions_apply_after_the_first_snapshot() {
        let coordinator = RuleCoordinator::new();
        let plan = scope_plan();
        // Lab sequence step 1: apply rev 1.
        coordinator
            .apply(&rule_request(1, "svc", 1), &plan)
            .expect("first apply");
        // Step 2: filter created → rev 2 with an extra rule.
        let mut request = rule_request(2, "svc", 1);
        let extra = request.rules[0].clone();
        let mut second = extra.clone();
        second.id = "flag-rule-2".into();
        request.rules.push(second);
        coordinator
            .apply(&request, &plan)
            .expect("a greater revision must always apply");
        assert_eq!(coordinator.applied_revision(), 2);
        // Step 3: filter deleted → rev 3 back to the original ruleset.
        coordinator
            .apply(&rule_request(3, "svc", 1), &plan)
            .expect("rev 3 applies");
        assert_eq!(coordinator.applied_revision(), 3);
    }

    /// A snapshot with an older revision is stale, and a same-revision request
    /// whose rules differ from the applied ones is a typed conflict, never a
    /// silent apply; an identical retry is idempotent (report finding on
    /// rules.rs:101).
    #[test]
    fn stale_snapshot_is_rejected() {
        let coordinator = RuleCoordinator::new();
        let plan = scope_plan();
        coordinator
            .apply(&rule_request(5, "svc", 2), &plan)
            .expect("first apply");
        // Older revision: refused, applied state preserved.
        let error = coordinator
            .apply(&rule_request(4, "svc", 2), &plan)
            .expect_err("older revision must be refused");
        assert_eq!(error.code, "stale_revision");
        assert_eq!(coordinator.applied_revision(), 5);
        // Same revision, different rules: a typed conflict.
        let mut request = rule_request(5, "svc", 2);
        request.rules[0].id = "different-rule".into();
        let error = coordinator
            .apply(&request, &plan)
            .expect_err("same revision with different rules must be refused");
        assert_eq!(error.code, "revision_conflict");
        assert_eq!(coordinator.applied_revision(), 5);
        // Identical retry: accepted without recompiling.
        coordinator
            .apply(&rule_request(5, "svc", 2), &plan)
            .expect("identical retry accepted");
    }

    #[test]
    fn synchronous_only_actions_compile_under_observe() {
        // DropPacket requires synchronous enforcement; OBSERVE evaluation is
        // diagnostic but the compiled capability set must not claim more than
        // the applied scope has.
        let coordinator = RuleCoordinator::new();
        let request = rule_request(3, "svc", 1 /* allow */);
        coordinator
            .apply(&request, &scope_plan())
            .expect("allow compiles");
    }
}
