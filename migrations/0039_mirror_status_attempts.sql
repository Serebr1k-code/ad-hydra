-- Identical consecutive apply rejections update ONE history row: this column
-- carries the attempt count and the row's `at_ms` stays the last-attempt time,
-- so a Guard whose mirror engine is unavailable by configuration never floods
-- the bounded apply history with one identical row per retry.
ALTER TABLE mirror_status_history ADD COLUMN attempts INTEGER NOT NULL DEFAULT 1;
