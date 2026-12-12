-- Task 14: flagged-stream protection (Core-only; display and retention).
-- A mark is NOT a finding: it never creates a row in `flags`, `flag_events` or
-- `submissions`, and it never triggers an automatic submission. It only drives
-- the viewer badge and the head/tail retention protection. Additive only.
CREATE TABLE IF NOT EXISTS traffic_flag_marks (
  flow_id TEXT PRIMARY KEY,
  service_id TEXT NOT NULL,
  marked_ms INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS traffic_flag_marks_service ON traffic_flag_marks(service_id);
