-- Service-scoped search seeks by timestamp and sequence. Keep the existing
-- (service_id,seq) indexes for the stream list's sequence-only pagination.
CREATE INDEX traffic_message_service_time ON traffic_messages_zstd(service_id,occurred_ms,seq);
CREATE INDEX traffic_flow_service_time ON traffic_flows_zstd(service_id,occurred_ms,seq);
