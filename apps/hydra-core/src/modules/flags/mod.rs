mod adapters;
mod browse;
mod forcad;
mod http;
mod imports;
mod manual;
mod repository;
mod script_config;
mod script_dispatch;
mod script_http;
mod submitter;
use crate::modules::{
    audit::{self, Actor},
    auth::{AuthState, now},
};
pub use adapters::{Checker, CheckerAdapter, CheckerReply};
pub use http::{FlagsApi, router};
use regex::Regex;
pub use repository::{Browse, Triage};
use std::sync::Arc;
#[derive(Clone, Default)]
pub struct Settings {
    pub pattern: Option<String>,
    pub auto_submit_captured: bool,
    pub checker: Option<Checker>,
    pub script_runtime: Option<crate::infrastructure::operations::HostRuntimeSettings>,
}
#[derive(Clone)]
pub struct Flags {
    pub auth: AuthState,
    settings: Arc<Settings>,
    farm_regex: Arc<std::sync::RwLock<Option<Regex>>>,
    script: Arc<std::sync::RwLock<Option<script_config::SubmitterConfig>>>,
    configuration: Arc<tokio::sync::Mutex<()>>,
    submission_slot: Arc<tokio::sync::Semaphore>,
    /// Shared throttle state for submitter view read audits.
    read_audit: Arc<std::sync::atomic::AtomicI64>,
}
/// Minimum seconds between two submitter read audit records.
const READ_AUDIT_THROTTLE_SECS: i64 = 60;
impl Flags {
    pub async fn open(auth: AuthState, settings: Settings) -> anyhow::Result<Self> {
        anyhow::ensure!(
            !settings.auto_submit_captured || settings.checker.is_some(),
            "automatic submission requires configured checker"
        );
        let settings_regex = Self::compile_system_pattern(settings.pattern.as_deref())?;
        if let Some(checker) = &settings.checker {
            checker.validate()?;
        }
        auth.db
            .migrate(7, include_str!("../../../../../migrations/0007_flags.sql"))
            .await?;
        auth.db
            .migrate(
                11,
                include_str!("../../../../../migrations/0011_flag_triage.sql"),
            )
            .await?;
        auth.db
            .migrate(
                17,
                include_str!("../../../../../migrations/0017_python_submitter.sql"),
            )
            .await?;
        auth.db
            .run(|db| {
                db.pragma_update(None, "secure_delete", true)?;
                Ok(())
            })
            .await?;
        auth.db
            .migrate(
                18,
                include_str!("../../../../../migrations/0018_flag_submission_controls.sql"),
            )
            .await?;
        auth.db
            .migrate(
                19,
                include_str!("../../../../../migrations/0019_submitter_io.sql"),
            )
            .await?;
        auth.db
            .migrate(
                27,
                include_str!("../../../../../migrations/0027_forcad_submitter.sql"),
            )
            .await?;
        auth.db
            .migrate(
                21,
                include_str!("../../../../../migrations/0021_farm_flag_counts.sql"),
            )
            .await?;
        auth.db.run(|db| {
            if repository::has_column(db,"farm_runs","service_id")? {
                db.execute("UPDATE flags SET service_id=(SELECT service_id FROM farm_runs WHERE id=flags.run_id) WHERE service_id IS NULL AND run_id IS NOT NULL",[])?;
            }
            Ok(())
        }).await?;
        auth.db
            .run(|db| {
                db.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")?;
                Ok(())
            })
            .await?;
        let script = auth.db.run(|db| script_config::load(db)).await?;
        // A saved configuration that no longer validates (for example after a
        // regex-crate version change) must not stop Core from starting: fall
        // back to the operator settings pattern and let the operator repair
        // the submitter configuration from the UI.
        let saved_regex = match script.as_ref().map(|s| s.validate()) {
            Some(Ok(regex)) => Some(regex),
            Some(Err(error)) => {
                tracing::warn!(
                    %error,
                    "saved submitter configuration is invalid; ignoring its flag pattern until it is repaired"
                );
                // The degradation must be reported in the audit trail, not
                // only in the process log: the operator has to be able to see
                // that the stored pattern was not applied.
                auth.db
                    .run(move |db| {
                        let tx = db.transaction()?;
                        audit::append(
                            &tx,
                            &Actor {
                                kind: "system".into(),
                                id: "submitter.config".into(),
                            },
                            "submitter.config_degraded",
                            "python-submitter",
                            &uuid::Uuid::new_v4().to_string(),
                            false,
                            now(),
                        )?;
                        tx.commit()?;
                        Ok(())
                    })
                    .await?;
                None
            }
            None => None,
        };
        let farm_regex = match settings_regex.as_ref() {
            // The system pattern (Settings → flag_pattern) is the ONE source
            // of truth for all of Hydra (2026-12-13): when it is configured
            // and valid, it wins and the saved submitter pattern is kept only
            // as submitter-form data. Without a valid system pattern the
            // saved submitter pattern remains the fallback, so an older
            // installation keeps extracting flags.
            Some(regex) => Some(regex.clone()),
            None => saved_regex,
        };
        Ok(Self {
            auth,
            settings: Arc::new(settings),
            farm_regex: Arc::new(std::sync::RwLock::new(farm_regex)),
            script: Arc::new(std::sync::RwLock::new(script)),
            configuration: Arc::new(tokio::sync::Mutex::new(())),
            submission_slot: Arc::new(tokio::sync::Semaphore::new(1)),
            read_audit: Arc::new(std::sync::atomic::AtomicI64::new(0)),
        })
    }
    /// Replace the live Farm/submission regex with the system pattern
    /// (DECISIONS065: Settings → flag_pattern is the one source of truth).
    /// The same bounded compile as startup applies; an invalid pattern never
    /// replaces a working one — the previous regex stays live and the error is
    /// returned to the caller. `None` clears the live pattern (extraction is
    /// then disabled until a pattern is configured again).
    pub fn replace_system_pattern(&self, pattern: Option<&str>) -> anyhow::Result<()> {
        let compiled = Self::compile_system_pattern(pattern)?;
        *self.farm_regex.write().unwrap_or_else(|e| e.into_inner()) = compiled;
        Ok(())
    }

    /// The bounded startup compile of the system pattern, shared by startup,
    /// Settings saves and submitter re-configuration.
    fn compile_system_pattern(pattern: Option<&str>) -> anyhow::Result<Option<Regex>> {
        match pattern {
            None => Ok(None),
            Some(pattern) => {
                anyhow::ensure!(pattern.len() <= 4096, "flag pattern too large");
                let regex = regex::RegexBuilder::new(pattern)
                    .size_limit(1024 * 1024)
                    .dfa_size_limit(1024 * 1024)
                    .build()?;
                anyhow::ensure!(!regex.is_match(""), "flag regex must not match empty input");
                Ok(Some(regex))
            }
        }
    }

    /// Whether the system pattern (Settings) is configured, which makes it the
    /// single source of truth for Farm extraction and submission validation.
    fn system_pattern_configured(&self) -> bool {
        self.settings.pattern.is_some()
    }

    fn validate(&self, value: &str) -> anyhow::Result<()> {
        anyhow::ensure!(
            !value.is_empty() && value.len() <= 256 && !value.contains('\0'),
            "invalid flag length"
        );
        let regex = self.farm_regex.read().unwrap_or_else(|e| e.into_inner());
        Self::validate_with(regex.as_ref(), value)
    }
    fn validate_with(regex: Option<&Regex>, value: &str) -> anyhow::Result<()> {
        anyhow::ensure!(
            !value.is_empty() && value.len() <= 256 && !value.contains('\0'),
            "invalid flag length"
        );
        let re = regex.ok_or_else(|| anyhow::anyhow!("flag pattern not configured"))?;
        anyhow::ensure!(
            re.find(value)
                .is_some_and(|m| m.start() == 0 && m.end() == value.len()),
            "invalid flag"
        );
        Ok(())
    }
    pub(crate) fn extract_spans(
        &self,
        input: &[u8],
    ) -> anyhow::Result<Vec<(usize, usize, String)>> {
        self.extract_spans_from(input, 0)
    }
    pub(crate) fn extract_spans_from(
        &self,
        input: &[u8],
        start: usize,
    ) -> anyhow::Result<Vec<(usize, usize, String)>> {
        anyhow::ensure!(
            input.len() <= 65536 && start <= input.len(),
            "invalid scan window"
        );
        let regex = self.farm_regex.read().unwrap_or_else(|e| e.into_inner());
        let Some(regex) = regex.as_ref() else {
            return Ok(Vec::new());
        };
        let regex = regex::bytes::RegexBuilder::new(regex.as_str())
            .size_limit(1024 * 1024)
            .dfa_size_limit(1024 * 1024)
            .build()?;
        let mut result = Vec::new();
        let mut cursor = start;
        while cursor <= input.len() {
            let Some(m) = regex.find_at(input, cursor) else {
                break;
            };
            if !m.is_empty()
                && m.len() <= 256
                && let Ok(value) = std::str::from_utf8(m.as_bytes())
            {
                result.push((m.start(), m.end(), value.to_owned()));
            }
            cursor = if m.is_empty() { m.end() + 1 } else { m.end() };
        }
        Ok(result)
    }

    pub fn extract(&self, input: &[u8]) -> anyhow::Result<Vec<String>> {
        anyhow::ensure!(input.len() <= 65536, "scan input too large");
        let regex = self.farm_regex.read().unwrap_or_else(|e| e.into_inner());
        let Some(regex) = regex.as_ref() else {
            return Ok(Vec::new());
        };
        // Byte matching avoids replacement/normalization of malformed surrounding output.
        let regex = regex::bytes::RegexBuilder::new(regex.as_str())
            .size_limit(1024 * 1024)
            .dfa_size_limit(1024 * 1024)
            .build()?;
        Ok(regex
            .find_iter(input)
            .filter(|m| !m.is_empty() && m.len() <= 256)
            .take(256)
            .filter_map(|m| std::str::from_utf8(m.as_bytes()).ok().map(str::to_owned))
            .collect())
    }

    pub async fn record_captured(
        &self,
        value: String,
        target_id: String,
        run_id: Option<String>,
        actor: Actor,
        request_id: String,
    ) -> anyhow::Result<String> {
        self.validate(&value)?;
        let auto = true;
        self.insert(
            value,
            "captured".into(),
            Some(target_id),
            run_id,
            actor,
            request_id,
            None,
            auto,
        )
        .await
    }

    pub async fn record_farm_captured(
        &self,
        value: String,
        target_id: String,
        run_id: String,
        initiated_by: String,
    ) -> anyhow::Result<String> {
        let run = run_id.clone();
        let target = target_id.clone();
        let initiated = initiated_by.clone();
        self.auth
            .db
            .run(move |db| {
                let (targets, owner): (String, String) = db.query_row(
                    "SELECT target_ids,initiated_by FROM farm_runs WHERE id=?1",
                    [run],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )?;
                let targets: Vec<String> = serde_json::from_str(&targets)?;
                anyhow::ensure!(
                    targets.contains(&target) && owner == initiated,
                    "run provenance mismatch"
                );
                Ok(())
            })
            .await?;
        self.record_captured(
            value,
            target_id,
            Some(run_id),
            Actor {
                kind: "system".into(),
                id: initiated_by,
            },
            uuid::Uuid::new_v4().to_string(),
        )
        .await
    }
}
#[cfg(test)]
mod tests;

#[cfg(test)]
mod script_tests;
