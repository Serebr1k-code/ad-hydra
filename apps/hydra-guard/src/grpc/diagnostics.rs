//! `GuardDiagnostics` implementation.
//!
//! Two bounded, explicit reads:
//!
//! * `GetCaptureBody` serves at most one `limit` page of the Guard-owned raw
//!   prefix. A missing/expired/evicted preview is a distinct gRPC status with a
//!   truthful reason, never an empty success.
//! * `GetFlowHistory` returns the retained flow metadata Guard actually holds.
//!   Guard does not reconstruct application messages, so no history segment is
//!   fabricated.
//!
//! Neither handler awaits a sink, logs payload bytes or accepts a filesystem
//! path.

use super::{DIAGNOSTICS_ENCODING_LIMIT, Rpc};
use crate::history::{ReadOutcome, UnavailableReason};
use hydra_wire::guard::guard_diagnostics_server::GuardDiagnostics;
use hydra_wire::v1::{
    GetCaptureBodyReply, GetCaptureBodyRequest, GetFlowHistoryReply, GetFlowHistoryRequest,
};
use tonic::{Request, Response, Status};

/// Maximum bytes one `GetCaptureBody` call may request. Kept below the
/// diagnostics encoding limit (`DIAGNOSTICS_ENCODING_LIMIT`, 64 KiB) so a full
/// page plus metadata always fits one response. Whole-packet prefixes are
/// stored by Guard, so a 64 KiB message is paged in 32 KiB chunks: paging
/// always works, never one oversized response.
pub const MAX_BODY_CHUNK: u32 = hydra_wire::DIAGNOSTICS_BODY_CHUNK;

#[tonic::async_trait]
impl GuardDiagnostics for Rpc {
    async fn get_capture_body(
        &self,
        request: Request<GetCaptureBodyRequest>,
    ) -> Result<Response<GetCaptureBodyReply>, Status> {
        let request = request.into_inner();
        super::control::check_provenance(request.actor.as_ref(), &request.request_id)?;
        if request.limit == 0 || request.limit > MAX_BODY_CHUNK {
            return Err(Status::invalid_argument("limit is out of range"));
        }
        if request.message_id.is_empty() || request.message_id.len() > 256 {
            return Err(Status::invalid_argument("invalid message id"));
        }
        let pipeline = self
            .pipeline
            .as_ref()
            .ok_or_else(|| Status::failed_precondition("guard capture is unavailable"))?;
        let now_ms = now_ms();
        let outcome = pipeline.read_sample(&request.message_id, now_ms);
        match outcome {
            ReadOutcome::Found {
                preview,
                truncated_by_request,
                flow_id,
                generation,
            } => {
                // The body belongs to the flow the caller names; a message id
                // from another flow is refused, not served.
                if !request.flow_id.is_empty() && request.flow_id != flow_id {
                    return Err(Status::not_found(
                        "message does not belong to the requested flow",
                    ));
                }
                // A present generation must match the stored one exactly; a
                // request for the original (larger) length is refused.
                if let Some(requested) = request.generation
                    && requested != generation
                {
                    return Err(Status::failed_precondition(format!(
                        "generation {requested} does not match the retained generation {generation}"
                    )));
                }
                // One page of the whole retained prefix: the store never cuts
                // the view to the page bound, so every page of a whole-packet
                // message is reachable and `eof` is truthful against the full
                // preview. `total_len` is the servable prefix length — the
                // same value `eof` is computed against — so a client can page
                // to the end without ever hitting a truncation boundary.
                let offset = request.offset as usize;
                if offset > preview.len() {
                    return Err(Status::out_of_range("offset is past the retained prefix"));
                }
                let end = (offset + request.limit as usize).min(preview.len());
                let page = &preview[offset..end];
                let eof = end >= preview.len();
                let reply = GetCaptureBodyReply {
                    data: page.to_vec(),
                    total_len: preview.len() as u64,
                    generation,
                    eof,
                    placement: "ram".into(),
                    state: if truncated_by_request {
                        "partial".into()
                    } else {
                        "final".into()
                    },
                    reason: String::new(),
                };
                let encoded = prost::Message::encoded_len(&reply);
                if encoded > DIAGNOSTICS_ENCODING_LIMIT {
                    return Err(Status::resource_exhausted(
                        "capture body response exceeds the guard diagnostics bound",
                    ));
                }
                Ok(Response::new(reply))
            }
            ReadOutcome::Unavailable(reason) => Err(unavailable(reason)),
        }
    }

    async fn get_flow_history(
        &self,
        request: Request<GetFlowHistoryRequest>,
    ) -> Result<Response<GetFlowHistoryReply>, Status> {
        let request = request.into_inner();
        // Diagnostic reads require actor provenance. The current wire
        // contract does not yet carry actor/request_id fields on
        // `GetFlowHistoryRequest`, so every read is provenance-free and
        // refused here — ahead of flow-id validation and any data access —
        // until the contract gains those fields (integrator-owned change).
        require_provenance(&request)?;
        if request.flow_id.is_empty() || request.flow_id.len() > 256 {
            return Err(Status::invalid_argument("invalid flow id"));
        }
        let pipeline = self
            .pipeline
            .as_ref()
            .ok_or_else(|| Status::failed_precondition("guard capture is unavailable"))?;
        let stats = pipeline.history_stats();
        if stats.entries == 0 {
            // No retained preview for this Guard process at all: a truthful
            // "not found" is better than an empty reply that looks successful.
            return Err(Status::not_found("flow history is not retained"));
        }
        // Flow and message metadata live in Core's SQLite. Guard serves only the
        // raw prefix; the retained-message set is bounded and not exposed as a
        // reconstructable history.
        Err(Status::unimplemented(
            "guard retains raw previews only; flow history is served by Core",
        ))
    }
}

/// Provenance gate for `GetFlowHistory`. Every current request is
/// provenance-free because the wire message has no actor/request_id fields
/// yet; the refusal is typed and identical to the missing-actor refusal of
/// `check_provenance` so the contract change maps straight onto it.
#[allow(clippy::result_large_err)] // the status is the entire refusal path
fn require_provenance(request: &GetFlowHistoryRequest) -> Result<(), Status> {
    let _ = request;
    Err(Status::failed_precondition(
        "actor provenance is required for diagnostic reads",
    ))
}

fn unavailable(reason: UnavailableReason) -> Status {
    match reason {
        UnavailableReason::NotFound => Status::not_found(reason.as_str()),
        UnavailableReason::Expired => Status::not_found(reason.as_str()),
        UnavailableReason::Evicted => Status::not_found(reason.as_str()),
        UnavailableReason::QuotaRejected => Status::resource_exhausted(reason.as_str()),
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis().min(u64::MAX as u128) as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn unavailable_reasons_map_to_truthful_statuses() {
        assert_eq!(
            unavailable(UnavailableReason::NotFound).code(),
            tonic::Code::NotFound
        );
        assert_eq!(
            unavailable(UnavailableReason::QuotaRejected).code(),
            tonic::Code::ResourceExhausted
        );
        assert!(
            unavailable(UnavailableReason::Expired)
                .message()
                .contains("expired")
        );
    }

    /// A diagnostic read without actor provenance is refused before anything
    /// else is evaluated — even before the "capture unavailable"
    /// precondition. The capture-body handler has this gate; `GetFlowHistory`
    /// must have it too.
    #[tokio::test]
    async fn flow_history_requires_actor_provenance() {
        let rpc = Rpc {
            state: Arc::new(crate::state::State::new(
                "guard-instance",
                Box::new(crate::capture::kernel::UnavailableKernel::new()),
            )),
            shutdown: tokio_util::sync::CancellationToken::new(),
            telemetry: Arc::new(tokio::sync::Semaphore::new(1)),
            relay: None,
            spool: None,
            spool_path: None,
            pipeline: None,
            mirror: None,
            live: None,
            supervisor: None,
            rules: None,
            inline: None,
            inline_enabled: false,
        };
        let request = Request::new(GetFlowHistoryRequest {
            flow_id: "flow".into(),
        });
        let error = GuardDiagnostics::get_flow_history(&rpc, request)
            .await
            .expect_err("an unauthenticated read must be refused");
        assert_eq!(
            error.code(),
            tonic::Code::FailedPrecondition,
            "missing provenance must be the first refusal, got {error:?}"
        );
        assert!(error.message().contains("provenance"));
    }
}
