//! Read-only rule evaluation on stored messages. Never submit packets, call
//! checkers, change live hit counts or mark a filter as approved for enforcement.
use super::http::FilterInput;
use crate::modules::{
    audit, auth,
    services::{
        self, Control,
        http::{Error, actor, request},
    },
    traffic::preview::{self, Stream},
};
use axum::{Json, extract::State, http::HeaderMap};
use hydra_domain::{Action, EvaluationContext, FilterType, InspectionScope, RuleSnapshot, Service};
use hydra_filter_engine::CompiledSnapshot;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PreviewInput {
    /// Supply exactly one draft or saved filter ID.
    filter: Option<FilterInput>,
    filter_id: Option<String>,
    #[schema(min_items = 1, max_items = 50)]
    flow_ids: Vec<String>,
}

#[derive(Serialize, ToSchema)]
pub struct PreviewResponse {
    results: Vec<StreamResult>,
}

#[derive(Serialize, ToSchema)]
pub struct StreamResult {
    flow_id: String,
    /// complete, partial, active or not_retained. Only complete permits a definitive negative.
    state: &'static str,
    matched: bool,
    would_block: bool,
    matched_messages: u32,
}

#[utoipa::path(post,path="/api/v1/filters/preview",request_body=PreviewInput,
    responses((status=200,body=PreviewResponse),(status=400),(status=401)),tag="filters")]
pub async fn preview_filter(
    State(control): State<Control>,
    headers: HeaderMap,
    Json(input): Json<PreviewInput>,
) -> Result<Json<PreviewResponse>, Error> {
    let user = actor(&control, &headers).await?;
    let trace = request();
    let ids = input.flow_ids;
    if !(1..=50).contains(&ids.len())
        || ids.iter().any(|id| id.is_empty() || id.len() > 128)
        || ids.iter().collect::<std::collections::HashSet<_>>().len() != ids.len()
    {
        return Err(anyhow::anyhow!("Choose 1 to 50 distinct streams. (F01)").into());
    }
    static SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);
    let permit = SLOTS
        .try_acquire()
        .map_err(|_| anyhow::anyhow!("Preview busy. Try again. (F03)"))?;
    let (rule, services, streams) = control
        .db
        .run(move |db| {
            let tx = db.transaction()?;
            let desired = services::load(&tx)?;
            let mut rule = match (input.filter, input.filter_id) {
                (Some(draft), None) => draft
                    .into_rule("draft".into())
                    .map_err(anyhow::Error::msg)?,
                (None, Some(id)) => desired
                    .rules
                    .rules
                    .into_iter()
                    .find(|r| r.id == id)
                    .ok_or_else(|| anyhow::anyhow!("Filter no longer exists. (F04)"))?,
                _ => anyhow::bail!("Choose one saved filter or draft. (F05)"),
            };
            anyhow::ensure!(
                rule.filter_type != FilterType::Python,
                "Python checks require a live checker. (F06)"
            );
            anyhow::ensure!(
                !matches!(rule.action, Action::RateLimit { .. }),
                "Stored traffic has no live rate counters. (F07)"
            );
            anyhow::ensure!(
                !rule
                    .inspection
                    .as_ref()
                    .is_some_and(|s| s.scope == InspectionScope::StreamWindow),
                "Rolling windows are not retained. Choose packet payload for a preview. (F08)"
            );
            anyhow::ensure!(
                rule.expires_at_ms
                    .is_none_or(|t| t > auth::now() as u64 * 1000),
                "This filter has expired. (F09)"
            );
            rule.enabled = true;
            let streams = preview::retained(&tx, ids, &rule)?;
            audit::append(
                &tx,
                &user,
                "filter.preview",
                &rule.id,
                &trace,
                true,
                auth::now(),
            )?;
            tx.commit()?;
            Ok((rule, desired.services, streams))
        })
        .await?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let snapshot = CompiledSnapshot::compile(
            RuleSnapshot {
                revision: services.revision,
                rules: vec![rule],
            },
            &services.services,
        )?;
        let results = streams
            .into_iter()
            .map(|stream| check(&snapshot, &services.services, stream))
            .collect::<anyhow::Result<_>>()?;
        Ok::<_, anyhow::Error>(Json(PreviewResponse { results }))
    })
    .await
    .map_err(|_| anyhow::anyhow!("Preview interrupted. (F10)"))?
    .map_err(Error::from)
}

fn check(
    snapshot: &CompiledSnapshot,
    services: &[Service],
    stream: Stream,
) -> anyhow::Result<StreamResult> {
    let mut result = StreamResult {
        flow_id: stream.id,
        state: stream.state,
        matched: false,
        would_block: false,
        matched_messages: 0,
    };
    if stream.messages.is_empty() {
        return Ok(result);
    }
    let service = services
        .iter()
        .find(|s| s.id == stream.service)
        .ok_or_else(|| anyhow::anyhow!("Service unavailable. (F11)"))?;
    let mut inspected = false;
    for raw in stream.messages {
        let row: serde_json::Value = serde_json::from_str(&raw)?;
        if row["reason"] == "stream_window" {
            continue;
        }
        if row["coverage_state"] != "complete_for_scope"
            || row["capture_incomplete"] == true
            || row["fields_truncated"] == true
            || row["coverage_records_truncated"].as_u64().unwrap_or(0) > 0
            || row["coverage_truncated_bytes"].as_u64().unwrap_or(0) > 0
        {
            result.state = "partial";
        }
        let Some(fields) = preview::fields(&row) else {
            result.state = "partial";
            continue;
        };
        inspected = true;
        let evaluation = snapshot.evaluate_capture(
            &EvaluationContext {
                service_id: &stream.service,
                transport: service.transport,
                fields: &fields,
                now_ms: auth::now() as u64 * 1000,
                safe_http: false,
            },
            false,
        );
        if evaluation.indeterminate {
            result.state = "partial";
        }
        if let Some(hit) = evaluation.hits.first() {
            result.matched = true;
            result.matched_messages += 1;
            result.would_block |= hit.blocked;
        }
    }
    if !inspected {
        result.state = "not_retained";
    }
    Ok(result)
}
