use super::{
    Flags,
    script_config::{SubmitterBatch, SubmitterBatchPage, SubmitterConfig, SubmitterView},
};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
};
pub(super) struct Error(StatusCode, &'static str, String);
impl From<anyhow::Error> for Error {
    fn from(value: anyhow::Error) -> Self {
        let text = value.to_string();
        // Storage pressure and stale revisions are not client mistakes: they
        // get their own status and a redacted message instead of leaking
        // internal error text as a 400 body.
        if text.contains("submitter revision conflict") {
            return Self(
                StatusCode::CONFLICT,
                "submitter_revision_conflict",
                "Submitter configuration changed; reload and retry".into(),
            );
        }
        const UNAVAILABLE_MARKERS: [&str; 5] = [
            "database busy",
            "lock poisoned",
            "password hashing busy",
            "timed out",
            "did not persist",
        ];
        if UNAVAILABLE_MARKERS
            .iter()
            .any(|marker| text.contains(marker))
        {
            return Self(
                StatusCode::SERVICE_UNAVAILABLE,
                "submitter_unavailable",
                "Submitter temporarily unavailable".into(),
            );
        }
        Self(StatusCode::BAD_REQUEST, "submitter_request_failed", text)
    }
}
impl IntoResponse for Error {
    fn into_response(self) -> Response {
        (
            self.0,
            Json(serde_json::json!({"error":{"code":self.1,"message":self.2}})),
        )
            .into_response()
    }
}
#[utoipa::path(get,path="/api/v1/submitter",operation_id="submitter_config",responses((status=200,body=SubmitterView),(status=401)),tag="flags")]
pub(super) async fn view(
    State(f): State<Flags>,
    h: HeaderMap,
) -> Result<Json<SubmitterView>, Error> {
    let actor = super::http::actor(&f, &h, false)
        .await
        .map_err(|e| Error(e.0, e.1, "authentication required".into()))?;
    Ok(Json(f.submitter_view(actor).await?))
}
#[utoipa::path(put,path="/api/v1/submitter",operation_id="submitter_configure",request_body=SubmitterConfig,responses((status=200,body=SubmitterView),(status=400),(status=401)),tag="flags")]
pub(super) async fn configure(
    State(f): State<Flags>,
    h: HeaderMap,
    Json(config): Json<SubmitterConfig>,
) -> Result<Json<SubmitterView>, Error> {
    let actor = super::http::actor(&f, &h, true)
        .await
        .map_err(|e| Error(e.0, e.1, "authentication/origin validation failed".into()))?;
    f.configure_submitter(actor.clone(), config).await?;
    Ok(Json(f.submitter_view(actor).await?))
}
#[utoipa::path(post,path="/api/v1/submitter/run",operation_id="submitter_run",request_body=super::manual::RunInput,responses((status=202,body=super::manual::RunRequest),(status=400),(status=401)),tag="flags")]
pub(super) async fn run(
    State(f): State<Flags>,
    h: HeaderMap,
    Json(input): Json<super::manual::RunInput>,
) -> Result<(StatusCode, Json<super::manual::RunRequest>), Error> {
    let actor = super::http::actor(&f, &h, true)
        .await
        .map_err(|e| Error(e.0, e.1, "authentication/origin validation failed".into()))?;
    Ok((
        StatusCode::ACCEPTED,
        Json(f.request_manual_run(actor, input.count).await?),
    ))
}
#[derive(serde::Deserialize, utoipa::IntoParams)]
pub(super) struct BatchQuery {
    #[serde(default = "default_limit")]
    limit: u32,
    #[serde(default)]
    offset: u32,
}
fn default_limit() -> u32 {
    20
}
#[utoipa::path(get,path="/api/v1/submitter/batches",operation_id="submitter_batches",params(BatchQuery),responses((status=200,body=SubmitterBatchPage),(status=400),(status=401)),tag="flags")]
pub(super) async fn batches(
    State(f): State<Flags>,
    h: HeaderMap,
    Query(query): Query<BatchQuery>,
) -> Result<Json<SubmitterBatchPage>, Error> {
    let actor = super::http::actor(&f, &h, false)
        .await
        .map_err(|e| Error(e.0, e.1, "authentication required".into()))?;
    Ok(Json(
        f.submitter_batches(actor, query.limit, query.offset)
            .await?,
    ))
}
#[utoipa::path(get,path="/api/v1/submitter/batches/{id}",operation_id="submitter_batch",params(("id"=String,Path,description="Batch UUID")),responses((status=200,body=SubmitterBatch),(status=400),(status=401),(status=404)),tag="flags")]
pub(super) async fn batch_detail(
    State(f): State<Flags>,
    h: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<SubmitterBatch>, Error> {
    let actor = super::http::actor(&f, &h, false)
        .await
        .map_err(|e| Error(e.0, e.1, "authentication required".into()))?;
    let batch = f.submitter_batch(actor, id).await?.ok_or_else(|| {
        Error(
            StatusCode::NOT_FOUND,
            "submitter_request_failed",
            "submitter batch not found".into(),
        )
    })?;
    Ok(Json(batch))
}
pub(super) fn router(flags: Flags) -> Router {
    Router::new()
        .route("/api/v1/submitter", get(view).put(configure))
        .route("/api/v1/submitter/run", post(run))
        .route("/api/v1/submitter/batches", get(batches))
        .route("/api/v1/submitter/batches/{id}", get(batch_detail))
        .layer(DefaultBodyLimit::max(4 * 1024 * 1024 + 65536))
        .with_state(flags)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Infrastructure failures must not leak internal details as 400 bodies:
    /// storage pressure is a 503, a stale revision is a 409, and both carry
    /// redacted messages.
    #[test]
    fn infra_errors_are_redacted_and_conflicts_are_409() {
        for text in [
            "database busy",
            "database lock poisoned",
            "password hashing busy",
        ] {
            let error: Error = anyhow::anyhow!("{text}").into();
            assert_eq!(error.0, StatusCode::SERVICE_UNAVAILABLE, "{text}");
            assert_eq!(error.1, "submitter_unavailable");
            assert!(
                !error
                    .2
                    .to_lowercase()
                    .contains(text.split(' ').next().unwrap()),
                "message must be redacted: {}",
                error.2
            );
        }
        let conflict: Error =
            anyhow::anyhow!("submitter revision conflict; reload configuration").into();
        assert_eq!(conflict.0, StatusCode::CONFLICT);
        assert_eq!(conflict.1, "submitter_revision_conflict");
        assert!(
            !conflict.2.contains("revision conflict; reload"),
            "{}",
            conflict.2
        );
    }
}
