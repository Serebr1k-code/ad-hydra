//! INLINE activation lifecycle: lease acquisition, queue worker, teardown.
//!
//! One activation at a time. `update` deactivates the previous selector set
//! before installing the new one, so there is never a mixture of two plans.
//! The lease is an nft counter refreshed every 500 ms with a 3 s TTL: a
//! crashed Guard leaves a stale lease that a replacement steals only after
//! the TTL passes, so two live instances can never both hold the queue.
//!
//! The worker is deliberately single-threaded and bounded: two direction
//! queues, one loop, verdict submitted before the next recv. Under overload
//! the kernel queue bound (128 by default) back-pressures and packets are
//! lost at the queue with the `kernel_overflow` counter — an honest loss,
//! never an unbounded in-flight set.

use super::backend::{InlineBackend, InlineError, QueueFacts};
use super::ruleset::{self, SelectorPlan};
use super::{InlineEngine, InlineEngineConfig, InlineScope};
use crate::config::InlineConfig;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Lease TTL. Refresh cadence is a third of this.
pub const LEASE_TTL_SECS: u64 = 3;
pub const LEASE_REFRESH_MS: u64 = 500;

/// The activation lease storage. The production implementation stores the
/// expiry in the owned nft table's lease counter; tests inject a fake.
pub trait LeaseStore: Send + Sync {
    /// The stored lease expiry (unix seconds), if any.
    fn expiry(&self, instance: &str) -> Result<Option<u64>, InlineError>;
    /// Publish a new expiry and refresh sequence number atomically.
    fn write(&self, instance: &str, expiry: u64, refresh: u64) -> Result<(), InlineError>;
}

/// Production lease: the `lease` counter of the owned nft table.
pub struct NftLease;

impl LeaseStore for NftLease {
    fn expiry(&self, instance: &str) -> Result<Option<u64>, InlineError> {
        ruleset::lease_expiry(instance)
    }

    fn write(&self, instance: &str, expiry: u64, refresh: u64) -> Result<(), InlineError> {
        ruleset::write_lease_expiry(instance, expiry, refresh)
    }
}

struct InlineState {
    active: bool,
    queue_num: u16,
    /// The plan of the currently (or last successfully) activated selectors.
    /// Kept so a failed update can restore exactly the prior state.
    active_plan: Option<SelectorPlan>,
    /// The expiry we last wrote ourselves; a lease read back at exactly this
    /// value is our own live lease, never a foreign holder's.
    last_lease_expiry: Option<u64>,
    /// Explicit degraded status when a teardown or rollback failed and no
    /// honest live state can be claimed.
    degraded: Option<InlineError>,
    next_lease_refresh: Option<SystemTime>,
    refresh_count: u64,
}

/// Lifecycle handle shared with the RPC layer and the worker task.
pub struct InlineLifecycle {
    /// Lifecycle metadata (active flag, plan, lease bookkeeping).
    state: Mutex<InlineState>,
    /// The engine, in its own lock: the worker holds it across one packet's
    /// evaluation (which may block on a python checker deadline), so `update`
    /// on the control path is decoupled from packet-path waits for state
    /// reads and only ever waits for one bounded packet decision.
    engine: Mutex<Option<InlineEngine>>,
    shutdown: tokio_util::sync::CancellationToken,
    instance: String,
    queue_cfg: InlineConfig,
    backend_factory: Box<dyn Fn() -> Box<dyn InlineBackend> + Send + Sync>,
    lease: Arc<dyn LeaseStore>,
    /// Rule snapshot source. Attached by the app after construction (the
    /// coordinator is created with `Rpc`); an engine built before it is set
    /// fail-opens per packet with `unavailable_allow`, which the status
    /// counters make visible rather than silent.
    rules: std::sync::OnceLock<Arc<crate::inspection::rules::RuleCoordinator>>,
    /// Updates that were refused or failed; surfaced for honest status.
    pub failed_updates: AtomicU64,
    pub activations: AtomicU64,
}

/// The production backend factory. Only available in builds with the
/// `inline` feature; without it, configuration validation refuses to enable
/// inline and no lifecycle is constructed.
fn real_backend(instance: &str, queue_cfg: &InlineConfig) -> Box<dyn InlineBackend> {
    #[cfg(feature = "inline")]
    {
        Box::new(super::backend::NfqBackend::new(instance, queue_cfg))
    }
    #[cfg(not(feature = "inline"))]
    {
        let _ = (instance, queue_cfg);
        unreachable!("inline lifecycle requires the inline feature")
    }
}

impl InlineLifecycle {
    pub fn new(instance: &str, queue_cfg: InlineConfig) -> Arc<Self> {
        let instance_owned = instance.to_owned();
        let factory_cfg = queue_cfg.clone();
        Self::with_factory(
            instance,
            queue_cfg,
            Box::new(move || real_backend(&instance_owned, &factory_cfg)),
        )
    }

    /// Injection point for tests: build the lifecycle around a chosen backend
    /// factory.
    pub fn with_factory(
        instance: &str,
        queue_cfg: InlineConfig,
        factory: Box<dyn Fn() -> Box<dyn InlineBackend> + Send + Sync>,
    ) -> Arc<Self> {
        Self::with_lease(instance, queue_cfg, factory, Arc::new(NftLease))
    }

    /// Injection point for tests that also replace the lease store.
    pub fn with_lease(
        instance: &str,
        queue_cfg: InlineConfig,
        factory: Box<dyn Fn() -> Box<dyn InlineBackend> + Send + Sync>,
        lease: Arc<dyn LeaseStore>,
    ) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(InlineState {
                active: false,
                queue_num: queue_cfg.queue_start,
                active_plan: None,
                last_lease_expiry: None,
                degraded: None,
                next_lease_refresh: None,
                refresh_count: 0,
            }),
            engine: Mutex::new(None),
            shutdown: tokio_util::sync::CancellationToken::new(),
            instance: instance.to_owned(),
            queue_cfg,
            rules: std::sync::OnceLock::new(),
            backend_factory: factory,
            lease,
            failed_updates: AtomicU64::new(0),
            activations: AtomicU64::new(0),
        })
    }

    /// Attach the rule snapshot source. Idempotent; the first coordinator wins.
    pub fn set_rules(&self, rules: Arc<crate::inspection::rules::RuleCoordinator>) {
        let _ = self.rules.set(rules);
    }

    /// Apply a new set of INLINE scopes. Empty scopes deactivate. Returns the
    /// queue facts of the new activation, or a typed error.
    ///
    /// Commit-or-restore: the previous activation is only replaced after the
    /// new selector set is successfully installed. Every refusal happens in a
    /// preflight before any teardown; if the install fails, the previous plan
    /// is restored, and when even the restore fails the lifecycle reports an
    /// explicit degraded status instead of pretending the old state is live.
    pub fn update(&self, scopes: &[InlineScope]) -> Result<QueueFacts, InlineError> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        // Preflight 1: shape validation. No backend touch before this passes.
        if scopes.len() > 1 {
            self.failed_updates.fetch_add(1, Ordering::Relaxed);
            return Err(InlineError::new(
                "too_many_inline_scopes",
                format!(
                    "exactly one inline scope per activation is supported (reply-direction \
                     packets are attributed to the single scope by queue identity); got {}",
                    scopes.len()
                ),
            ));
        }
        if scopes.is_empty() {
            let _teardown = self.deactivate_locked(&mut state);
            return Ok(self.idle_facts());
        }
        // Preflight 2: lease steal check. A lease we wrote ourselves is ours
        // (the refresh rewrites the same expiry), anything else live is a
        // foreign holder.
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        match self.lease.expiry(&self.instance) {
            Ok(Some(expiry)) if expiry > now && Some(expiry) != state.last_lease_expiry => {
                self.failed_updates.fetch_add(1, Ordering::Relaxed);
                return Err(InlineError::new(
                    "lease_held",
                    format!("another activation holds the inline lease for {expiry} more s"),
                ));
            }
            Ok(_) => {}
            // A failing read here is not fatal on its own: the install below
            // performs the real permission and availability check.
            Err(error) => {
                tracing::debug!(%error, "inline lease read failed; continuing to install");
            }
        }

        // Preflight 3: install the new plan while the previous activation is
        // still intact. `apply_plan` replaces the single owned table, so there
        // is never a mixture of two live plans.
        let plan = SelectorPlan::build(scopes, state.queue_num, &self.instance);
        let mut engine = InlineEngine::new(
            (self.backend_factory)(),
            self.rules.get().cloned(),
            scopes.to_vec(),
            InlineEngineConfig::from_config(&self.queue_cfg),
        );
        if let Err(error) = engine.install(&plan) {
            self.failed_updates.fetch_add(1, Ordering::Relaxed);
            return Err(self.rollback_locked(&mut state, error));
        }
        // Publish our lease immediately: without it another instance could
        // activate until the first worker refresh (500 ms). A failure here is
        // not fatal — the worker refresh retries and deactivates if it keeps
        // failing — but it is logged, never silent.
        let expiry = now + LEASE_TTL_SECS;
        state.refresh_count += 1;
        match self
            .lease
            .write(&self.instance, expiry, state.refresh_count)
        {
            Ok(()) => state.last_lease_expiry = Some(expiry),
            Err(error) => tracing::warn!(%error, "initial inline lease write failed"),
        }

        // Commit: the new plan is already live — `apply_plan` replaced the
        // single owned table atomically during the install above. The
        // previous engine therefore releases ONLY its queue: outstanding
        // packets are drained as accepts and the sockets unbind. Removing
        // the table here (with the old engine's `remove_all` or with a bare
        // `remove_plan` when no previous engine exists) would delete the
        // table this very activation just installed, leaving the queue bound
        // with no selectors — the kernel would then queue every scoped
        // packet into a queue nobody owns and the lease refresh would tear
        // the half-alive activation down moments later.
        if let Some(mut previous) = self.engine.lock().unwrap_or_else(|e| e.into_inner()).take()
            && let Err(error) = previous.release_queue()
        {
            // The old engine's sockets close on drop, releasing any packet
            // the drain could not reach; the new activation stays fully live
            // and honest, so this is a logged note, not a degraded state.
            tracing::warn!(
                %error,
                "previous inline queue release failed; its sockets close on drop"
            );
        }
        *self.engine.lock().unwrap_or_else(|e| e.into_inner()) = Some(engine);
        state.active = true;
        state.active_plan = Some(plan);
        state.next_lease_refresh = Some(SystemTime::now());
        state.degraded = None;
        self.activations.fetch_add(1, Ordering::Relaxed);
        Ok(self.idle_facts_bound())
    }

    /// Restore the previous activation after a failed install. When the
    /// rollback itself fails, the lifecycle degrades explicitly: no engine is
    /// bound and no live facts are claimed.
    fn rollback_locked(&self, state: &mut InlineState, error: InlineError) -> InlineError {
        let Some(plan) = state.active_plan.clone() else {
            // Nothing was previously active: clear any leftovers and report.
            let _ = self.remove_table_best_effort();
            return error;
        };
        let mut engine = InlineEngine::new(
            (self.backend_factory)(),
            self.rules.get().cloned(),
            plan.scopes
                .iter()
                .map(|s| InlineScope {
                    service_id: s.service_id.clone(),
                    transport: s.transport,
                    local: s.local,
                    ports: s.ports.clone(),
                    on_unavailable: s.on_unavailable,
                })
                .collect(),
            InlineEngineConfig::from_config(&self.queue_cfg),
        );
        match engine.install(&plan) {
            Ok(_facts) => {
                *self.engine.lock().unwrap_or_else(|e| e.into_inner()) = Some(engine);
                tracing::warn!(
                    code = %error,
                    "inline install failed; the previous selector set was restored"
                );
                error
            }
            Err(restore_error) => {
                let _ = self.remove_table_best_effort();
                *self.engine.lock().unwrap_or_else(|e| e.into_inner()) = None;
                state.active = false;
                state.next_lease_refresh = None;
                state.degraded = Some(InlineError::new(
                    "restore_failed",
                    format!(
                        "inline install failed ({code}) and restoring the previous selectors \
                         failed too ({restore_error}); no queue is bound",
                        code = error.code,
                    ),
                ));
                tracing::warn!(
                    code = %restore_error,
                    install_error = %error,
                    "inline restore failed; degraded until the next successful update"
                );
                error
            }
        }
    }

    /// Idle (no activation) queue facts: honest unbound defaults.
    fn idle_facts(&self) -> QueueFacts {
        QueueFacts {
            queue_num: self.queue_cfg.queue_start,
            reply_queue_num: self.queue_cfg.queue_start.saturating_add(1),
            bound: false,
            queue_max_len: self.queue_cfg.queue_len_default,
            copy_range_bytes: self.queue_cfg.copy_range_bytes.min(u16::MAX as u32),
        }
    }

    /// Bound queue facts for a committed activation.
    fn idle_facts_bound(&self) -> QueueFacts {
        QueueFacts {
            bound: true,
            ..self.idle_facts()
        }
    }

    /// Best-effort removal of the owned table through a fresh backend
    /// handle. Used where no engine exists but the table may still: the
    /// backend's `remove_table` is unconditional, idempotent and routed
    /// through the same contract as every other backend interaction.
    fn remove_table_best_effort(&self) -> Result<(), InlineError> {
        let mut cleaner = (self.backend_factory)();
        cleaner.remove_table()
    }

    /// Tear the current engine down and clear it. Idempotent and best-effort:
    /// a failure is returned (the caller decides between degraded status and a
    /// logged note) and the postcondition "no owned table" is attempted on
    /// every call. The engine is always cleared: a failed teardown is never
    /// lazily rebound.
    fn teardown_engine_locked(&self, state: &mut InlineState) -> Result<(), InlineError> {
        state.active = false;
        state.next_lease_refresh = None;
        let engine = self.engine.lock().unwrap_or_else(|e| e.into_inner()).take();
        let result = match engine {
            Some(mut engine) => engine.remove_all(),
            None => self.remove_table_best_effort(),
        };
        if let Err(error) = &result {
            tracing::warn!(%error, "inline teardown failed; retrying remove is safe");
            let _ = self.remove_table_best_effort();
        }
        result
    }

    /// Tear the activation down. Idempotent and best-effort: a teardown
    /// failure is recorded as an explicit degraded status.
    fn deactivate_locked(&self, state: &mut InlineState) -> Result<(), InlineError> {
        let result = self.teardown_engine_locked(state);
        if let Err(error) = &result {
            state.degraded = Some(error.clone());
        }
        result
    }

    /// Best-effort shutdown of a live activation.
    pub fn deactivate(&self) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let _ = self.deactivate_locked(&mut state);
    }

    /// One lease-refresh step: when a refresh is due, rewrite the lease; on a
    /// write failure deactivate. Separated from the worker loop so tests can
    /// drive a single tick deterministically.
    fn lease_refresh_tick(&self) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let due = state
            .next_lease_refresh
            .is_some_and(|next| SystemTime::now() >= next);
        if !due {
            return;
        }
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        state.refresh_count += 1;
        let refresh = state.refresh_count;
        let expiry = now + LEASE_TTL_SECS;
        match self.lease.write(&self.instance, expiry, refresh) {
            Ok(()) => {
                state.last_lease_expiry = Some(expiry);
                state.next_lease_refresh =
                    Some(SystemTime::now() + Duration::from_millis(LEASE_REFRESH_MS));
            }
            Err(error) => {
                tracing::warn!(%error, "inline lease refresh failed; deactivating");
                let _ = self.deactivate_locked(&mut state);
            }
        }
    }

    /// Worker loop: recv, decide, submit, refresh the lease. Runs until the
    /// shutdown token fires or the activation is torn down by `update`.
    /// Errors are logged with counters, never propagated as a crash: the
    /// fail-open contract belongs to the engine, and a dead worker would
    /// leave the kernel queue full instead.
    ///
    /// Lock discipline: the lease-refresh phase holds only the state lock, the
    /// packet phase holds only the engine lock, so a control-path `update`
    /// never waits behind lease bookkeeping and a bounded packet decision
    /// never blocks lease refresh indefinitely.
    pub fn run_worker(&self) {
        loop {
            if self.shutdown.is_cancelled() {
                self.deactivate();
                return;
            }
            // Lease refresh phase.
            self.lease_refresh_tick();
            // Packet phase: recv, decide, submit.
            let wait = {
                let engine = self.engine.lock().unwrap_or_else(|e| e.into_inner());
                let mut engine = engine;
                match engine.as_mut() {
                    Some(engine) => match engine.recv() {
                        Ok(Some(packet)) => {
                            engine.process_packet(packet);
                            None
                        }
                        Ok(None) => Some(Duration::from_millis(2)),
                        Err(error) => {
                            if error.code == "queue_overflow" {
                                // The kernel dropped queued packets before
                                // userspace saw them: a real, unrecoverable
                                // loss, surfaced in status counters.
                                engine
                                    .counters()
                                    .kernel_overflow
                                    .fetch_add(1, Ordering::Relaxed);
                            }
                            tracing::debug!(%error, "inline recv error");
                            Some(Duration::from_millis(20))
                        }
                    },
                    None => Some(Duration::from_millis(50)),
                }
            };
            if let Some(wait) = wait {
                std::thread::sleep(wait);
                if self.shutdown.is_cancelled() {
                    self.deactivate();
                    return;
                }
            }
        }
    }

    /// Cancel the worker and tear down. Called from app shutdown.
    pub fn shutdown(&self) {
        self.shutdown.cancel();
    }

    /// Counters of the current engine, if one is active.
    pub fn counters(&self) -> Option<std::collections::BTreeMap<&'static str, u64>> {
        let engine = self.engine.lock().unwrap_or_else(|e| e.into_inner());
        engine.as_ref().map(|engine| engine.counters().snapshot())
    }

    /// The queue facts of the current activation, if one is bound. No engine
    /// means no facts: a torn-down or degraded lifecycle never claims a bound
    /// queue.
    pub fn facts(&self) -> Option<QueueFacts> {
        let engine = self.engine.lock().unwrap_or_else(|e| e.into_inner());
        engine.as_ref().map(|_engine| QueueFacts {
            queue_num: self.queue_cfg.queue_start,
            reply_queue_num: self.queue_cfg.queue_start.saturating_add(1),
            bound: true,
            queue_max_len: self.queue_cfg.queue_len_default,
            copy_range_bytes: self.queue_cfg.copy_range_bytes.min(u16::MAX as u32),
        })
    }

    /// Whether an activation is live right now: an engine is bound and the
    /// lifecycle may honestly claim INLINE state. `supported_inspection_modes`
    /// advertises INLINE only on this, never on mere compile-time presence.
    pub fn is_live(&self) -> bool {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.active
            && state.degraded.is_none()
            && self
                .engine
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .is_some()
    }

    /// The explicit degraded status, if the lifecycle is currently unable to
    /// claim honest live state (failed teardown or failed rollback).
    pub fn degraded(&self) -> Option<InlineError> {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .degraded
            .clone()
    }
}

/// Spawn the blocking worker for a lifecycle handle.
pub fn spawn_worker(lifecycle: Arc<InlineLifecycle>) -> tokio::task::JoinHandle<()> {
    tokio::task::spawn_blocking(move || lifecycle.run_worker())
}

#[cfg(test)]
mod tests {
    //! Task 3 regressions: a rejected update preserves the active state, a
    //! failed install restores the previous plan or degrades explicitly, a
    //! failed teardown is degraded and never lazily rebound, and a failed
    //! verdict submission is owned without duplicate submissions.
    use super::super::backend::fake::FakeBackend;
    use super::super::{InlineEngine, InlineScope};
    use super::*;
    use crate::config::InlineConfig;
    use std::sync::Mutex as StdMutex;

    fn inline_scope(service_id: &str) -> InlineScope {
        InlineScope {
            service_id: service_id.to_owned(),
            transport: crate::flows::Transport::Tcp,
            local: "10.213.77.1".parse().unwrap(),
            ports: vec![21080],
            on_unavailable: Default::default(),
        }
    }

    fn facts() -> super::super::backend::QueueFacts {
        super::super::backend::QueueFacts {
            queue_num: 100,
            reply_queue_num: 101,
            bound: true,
            queue_max_len: 128,
            copy_range_bytes: 4096,
        }
    }

    fn inline_config() -> InlineConfig {
        InlineConfig {
            enabled: true,
            ..InlineConfig::default()
        }
    }

    /// Lease store fake: expiry/rewrite without nft.
    #[derive(Default)]
    struct FakeLease {
        held_until: StdMutex<Option<u64>>,
        writes: StdMutex<Vec<(u64, u64)>>,
    }

    impl LeaseStore for FakeLease {
        fn expiry(&self, _instance: &str) -> Result<Option<u64>, InlineError> {
            Ok(*self.held_until.lock().unwrap())
        }
        fn write(&self, _instance: &str, expiry: u64, refresh: u64) -> Result<(), InlineError> {
            self.writes.lock().unwrap().push((expiry, refresh));
            *self.held_until.lock().unwrap() = Some(expiry);
            Ok(())
        }
    }

    fn lifecycle(backend: &FakeBackend, lease: Arc<dyn LeaseStore>) -> Arc<InlineLifecycle> {
        InlineLifecycle::with_lease(
            "inst1",
            inline_config(),
            Box::new({
                let backend = backend.clone();
                move || Box::new(backend.clone()) as Box<dyn InlineBackend>
            }),
            lease,
        )
    }

    fn now() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs()
    }

    /// A successful update commits the new plan and must NOT remove the
    /// owned table afterwards: the previous engine releases only its queue,
    /// and when no previous engine exists nothing is removed at all. The
    /// committed activation survives facts/counters reads, a lease refresh
    /// tick and a later refused update.
    #[test]
    fn committed_update_never_removes_the_owned_table() {
        let backend = FakeBackend::with_facts(facts());
        let lease: Arc<dyn LeaseStore> = Arc::new(FakeLease::default());
        let lc = lifecycle(&backend, lease);
        lc.update(&[inline_scope("a")]).expect("first activation");
        lc.update(&[inline_scope("b")]).expect("second activation");

        // Reads never remove anything.
        assert!(lc.facts().expect("activation is live").bound);
        assert!(lc.counters().is_some());

        // A lease refresh tick keeps the activation alive.
        lc.state.lock().unwrap().next_lease_refresh =
            Some(SystemTime::now() - Duration::from_millis(1));
        lc.lease_refresh_tick();
        assert!(lc.facts().expect("refresh kept the activation").bound);

        // A refused (failed) update never removes the plan either.
        let error = lc
            .update(&[inline_scope("a"), inline_scope("b")])
            .expect_err("two scopes are refused");
        assert_eq!(error.code, "too_many_inline_scopes");

        let state = backend.state.lock().unwrap();
        let last = state.installed_plans.last().expect("plan survived");
        assert_eq!(last.scopes[0].service_id, "b", "the new plan is live");
        assert_eq!(state.removed, 0, "the owned table was never removed");
        drop(state);
        assert!(lc.facts().expect("still live after refusals").bound);
        assert_eq!(lc.activations.load(Ordering::Relaxed), 2);
        assert_eq!(lc.failed_updates.load(Ordering::Relaxed), 1);
        assert_eq!(lc.degraded(), None);
    }

    /// A failed verdict submission is counted exactly once and never tears
    /// the activation down: the queue stays bound and the lifecycle claims
    /// live facts.
    #[test]
    fn failed_verdict_counts_once_and_activation_stays_alive() {
        let backend = FakeBackend::with_facts(facts());
        let lease: Arc<dyn LeaseStore> = Arc::new(FakeLease::default());
        let lc = lifecycle(&backend, lease);
        lc.update(&[inline_scope("a")]).expect("activation");

        backend.state.lock().unwrap().fail_verdicts = 1;
        let verdict = {
            let mut engine = lc.engine.lock().unwrap_or_else(|e| e.into_inner());
            engine.as_mut().expect("activation engine").process_packet(
                super::super::queue::QueuedPacket {
                    ticket: 7,
                    queue_num: 100,
                    skb: Vec::new(),
                    original_len: 0,
                    gso: false,
                },
            )
        };
        assert_eq!(verdict, super::super::backend::InlineVerdict::Accept);

        let snapshot = lc.counters().expect("live counters");
        assert_eq!(snapshot["verdict_errors"], 1, "counted exactly once");
        assert_eq!(snapshot["submitted"], 0);
        assert!(
            lc.facts()
                .expect("activation survived the verdict failure")
                .bound,
            "a failed verdict must never deactivate the activation"
        );
        assert_eq!(lc.degraded(), None);
        assert_eq!(backend.state.lock().unwrap().removed, 0);
    }

    /// An explicit empty-scope update is the only update path that removes
    /// the owned table: the activation ends honestly with no bound queue.
    #[test]
    fn empty_scope_update_is_the_only_update_that_removes() {
        let backend = FakeBackend::with_facts(facts());
        let lease: Arc<dyn LeaseStore> = Arc::new(FakeLease::default());
        let lc = lifecycle(&backend, lease);
        lc.update(&[inline_scope("a")]).expect("activation");

        let result = lc.update(&[]).expect("empty update deactivates");
        assert!(!result.bound);
        assert!(lc.facts().is_none());
        assert_eq!(lc.counters(), None);
        let state = backend.state.lock().unwrap();
        assert_eq!(state.removed, 1, "the owned table was removed exactly once");
        assert!(state.installed_plans.is_empty());
        drop(state);
        assert_eq!(lc.activations.load(Ordering::Relaxed), 1);
        assert_eq!(lc.degraded(), None);
    }

    /// Validation and lease refusals happen before any teardown: the previous
    /// activation, its plan and its revision survive untouched.
    #[test]
    fn rejected_update_preserves_active_state() {
        let backend = FakeBackend::with_facts(facts());
        let lease = Arc::new(FakeLease::default());
        let lc = lifecycle(&backend, lease.clone());
        lc.update(&[inline_scope("a")]).expect("first activation");

        // Validation refusal.
        let error = lc
            .update(&[inline_scope("a"), inline_scope("b")])
            .expect_err("two scopes are refused");
        assert_eq!(error.code, "too_many_inline_scopes");

        // Lease refusal (a foreign holder inside the TTL).
        *lease.held_until.lock().unwrap() = Some(now() + 60);
        let error = lc.update(&[inline_scope("a")]).expect_err("lease held");
        assert_eq!(error.code, "lease_held");

        // The prior activation is still live and unchanged.
        assert!(lc.facts().expect("activation survived").bound);
        let state = backend.state.lock().unwrap();
        assert_eq!(state.installed_plans.len(), 1);
        assert_eq!(state.installed_plans[0].scopes[0].service_id, "a");
        drop(state);
        assert_eq!(lc.activations.load(Ordering::Relaxed), 1);
        assert_eq!(lc.failed_updates.load(Ordering::Relaxed), 2);
        assert_eq!(lc.degraded(), None);
    }

    /// A failed install after a valid activation restores the previous plan
    /// (commit-or-restore); the refused revision is never published.
    #[test]
    fn failed_install_restores_prior_plan() {
        let backend = FakeBackend::with_facts(facts());
        let lease: Arc<dyn LeaseStore> = Arc::new(FakeLease::default());
        let lc = lifecycle(&backend, lease);
        lc.update(&[inline_scope("a")]).expect("first activation");

        backend.state.lock().unwrap().fail_installs = 1;
        let error = lc
            .update(&[inline_scope("b")])
            .expect_err("injected install failure");
        assert_eq!(error.code, "install_failed");

        // Prior plan restored and still the live activation.
        let state = backend.state.lock().unwrap();
        let last = state.installed_plans.last().unwrap();
        assert_eq!(last.scopes[0].service_id, "a", "prior plan was restored");
        drop(state);
        assert!(lc.facts().expect("prior activation is live again").bound);
        assert_eq!(lc.activations.load(Ordering::Relaxed), 1);
        assert_eq!(lc.failed_updates.load(Ordering::Relaxed), 1);
        assert_eq!(lc.degraded(), None);
    }

    /// When the rollback itself fails, the lifecycle reports an explicit
    /// degraded status instead of pretending the old activation is live, and
    /// the next successful update rebinds fresh (no lazy reuse of a dead
    /// engine).
    #[test]
    fn failed_install_with_failed_restore_degrades_explicitly() {
        let backend = FakeBackend::with_facts(facts());
        let lease: Arc<dyn LeaseStore> = Arc::new(FakeLease::default());
        let lc = lifecycle(&backend, lease);
        lc.update(&[inline_scope("a")]).expect("first activation");

        backend.state.lock().unwrap().fail_installs = 2;
        let error = lc
            .update(&[inline_scope("b")])
            .expect_err("install and restore both fail");
        assert_eq!(error.code, "install_failed");
        assert_eq!(
            lc.degraded().map(|d| d.code),
            Some("restore_failed"),
            "rollback failure must be an explicit degraded status"
        );
        assert!(
            lc.facts().is_none(),
            "no live facts may be claimed while no engine is bound"
        );
        assert_eq!(lc.counters(), None);

        // A later successful update rebinds from scratch.
        backend.state.lock().unwrap().fail_installs = 0;
        lc.update(&[inline_scope("a")]).expect("fresh activation");
        assert_eq!(lc.degraded(), None);
        assert!(lc.facts().expect("fresh bind").bound);
    }

    /// A teardown failure is an explicit degraded status, the dead engine is
    /// cleared (never lazily rebound), and deactivation remains idempotent.
    #[test]
    fn teardown_failure_degrades_and_never_lazily_rebinds() {
        let backend = FakeBackend::with_facts(facts());
        let lease: Arc<dyn LeaseStore> = Arc::new(FakeLease::default());
        let lc = lifecycle(&backend, lease);
        lc.update(&[inline_scope("a")]).expect("activation");

        backend.state.lock().unwrap().unavailable = true;
        lc.deactivate();
        assert!(
            lc.degraded().is_some(),
            "failed teardown must surface as degraded, not silent"
        );
        assert!(
            lc.facts().is_none(),
            "dead engine must not be kept for lazy rebind"
        );
        assert_eq!(lc.counters(), None);

        // Recovery: once the backend works again the lifecycle is clean.
        backend.state.lock().unwrap().unavailable = false;
        lc.update(&[inline_scope("a")]).expect("reactivation");
        assert_eq!(lc.degraded(), None);
    }

    /// A verdict submission failure is owned by the engine (counted, ticket
    /// dropped) and never retried or duplicated: the successful later ticket
    /// appears exactly once.
    #[test]
    fn failed_verdict_is_owned_without_duplicate_submission() {
        let backend = FakeBackend::new();
        let mut engine = InlineEngine::new(
            Box::new(backend.clone()),
            None,
            vec![inline_scope("svc")],
            super::super::InlineEngineConfig::from_config(&inline_config()),
        );
        backend.state.lock().unwrap().fail_verdicts = 1;
        let verdict = engine.process_packet(super::super::queue::QueuedPacket {
            ticket: 1,
            queue_num: 100,
            skb: Vec::new(),
            original_len: 0,
            gso: false,
        });
        assert_eq!(verdict, super::super::backend::InlineVerdict::Accept);
        let snapshot = engine.counters().snapshot();
        assert_eq!(snapshot["verdict_errors"], 1);
        assert_eq!(snapshot["submitted"], 0);

        engine.process_packet(super::super::queue::QueuedPacket {
            ticket: 2,
            queue_num: 100,
            skb: Vec::new(),
            original_len: 0,
            gso: false,
        });
        let verdicts = backend.state.lock().unwrap().verdicts.clone();
        assert_eq!(
            verdicts,
            vec![(2, super::super::backend::InlineVerdict::Accept)],
            "ticket 1 was dropped exactly once, ticket 2 submitted exactly once"
        );
    }
}
