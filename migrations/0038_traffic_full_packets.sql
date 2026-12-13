-- Whole-packet capture (DECISIONS066, follow-up to 0025): the zstd traffic
-- tables previously refused any row above 65 792 compressed bytes, which capped
-- one stored message at the old 512-byte ABI preview. One row must now hold a
-- whole packet: the original payload bytes as `preview_hex` (2 chars per byte,
-- ~131 KiB for the largest datagram) plus the lossy text preview and metadata.
-- The Rust side caps one row's JSON at 512 KiB (MAX_ROW_BYTES), so the new
-- compressed CHECK is 512 KiB + 512 bytes of zstd frame overhead for an
-- incompressible row.
--
-- SQLite cannot alter a CHECK constraint, so each zstd table is rebuilt
-- transactionally with every row copied verbatim (they are all zstd frames
-- under the old CHECK), in the pattern of 0025. Every object that names the
-- table is dropped and recreated with byte-identical SQL from 0025: the view
-- must be dropped *before* the table rename, because SQLite's ALTER TABLE
-- RENAME re-parses every view and refuses to run while any view dangles on the
-- dropped name; the budget/favorites triggers on the table die with it and are
-- recreated verbatim. `favorites_initialize` is not tied to a view, but its
-- body reads all three views, so it dangles exactly the same way during a
-- rename and is dropped/recreated with them.

DROP TRIGGER IF EXISTS favorites_initialize;
DROP VIEW traffic_flows;
CREATE TABLE traffic_flows_zstd_new(seq INTEGER PRIMARY KEY AUTOINCREMENT,id TEXT UNIQUE NOT NULL,service_id TEXT NOT NULL,occurred_ms INTEGER NOT NULL,client_ip TEXT NOT NULL,data BLOB NOT NULL CHECK(length(data)<=524800));
INSERT INTO traffic_flows_zstd_new(seq,id,service_id,occurred_ms,client_ip,data) SELECT seq,id,service_id,occurred_ms,client_ip,data FROM traffic_flows_zstd;
DROP TABLE traffic_flows_zstd;
ALTER TABLE traffic_flows_zstd_new RENAME TO traffic_flows_zstd;
CREATE VIEW traffic_flows AS SELECT seq,id,service_id,occurred_ms,client_ip,hydra_text(data) AS data FROM traffic_flows_zstd;
CREATE TRIGGER traffic_flows_insert INSTEAD OF INSERT ON traffic_flows BEGIN INSERT OR IGNORE INTO traffic_flows_zstd(seq,id,service_id,occurred_ms,client_ip,data) VALUES(NEW.seq,NEW.id,NEW.service_id,NEW.occurred_ms,NEW.client_ip,hydra_zstd(NEW.data)); END;
CREATE TRIGGER traffic_flows_delete INSTEAD OF DELETE ON traffic_flows BEGIN DELETE FROM traffic_flows_zstd WHERE seq=OLD.seq; END;
CREATE TRIGGER traffic_flows_update INSTEAD OF UPDATE ON traffic_flows BEGIN UPDATE traffic_flows_zstd SET id=NEW.id,service_id=NEW.service_id,occurred_ms=NEW.occurred_ms,client_ip=NEW.client_ip,data=hydra_zstd(NEW.data) WHERE seq=OLD.seq; END;

DROP VIEW traffic_messages;
CREATE TABLE traffic_messages_zstd_new(seq INTEGER PRIMARY KEY AUTOINCREMENT,id TEXT UNIQUE NOT NULL,flow_id TEXT NOT NULL,service_id TEXT NOT NULL,occurred_ms INTEGER NOT NULL,data BLOB NOT NULL CHECK(length(data)<=524800));
INSERT INTO traffic_messages_zstd_new(seq,id,flow_id,service_id,occurred_ms,data) SELECT seq,id,flow_id,service_id,occurred_ms,data FROM traffic_messages_zstd;
DROP TABLE traffic_messages_zstd;
ALTER TABLE traffic_messages_zstd_new RENAME TO traffic_messages_zstd;
CREATE VIEW traffic_messages AS SELECT seq,id,flow_id,service_id,occurred_ms,hydra_text(data) AS data FROM traffic_messages_zstd;
CREATE TRIGGER traffic_messages_insert INSTEAD OF INSERT ON traffic_messages BEGIN INSERT OR IGNORE INTO traffic_messages_zstd(seq,id,flow_id,service_id,occurred_ms,data) VALUES(NEW.seq,NEW.id,NEW.flow_id,NEW.service_id,NEW.occurred_ms,hydra_zstd(NEW.data)); END;
CREATE TRIGGER traffic_messages_delete INSTEAD OF DELETE ON traffic_messages BEGIN DELETE FROM traffic_messages_zstd WHERE seq=OLD.seq; END;
CREATE TRIGGER traffic_messages_update INSTEAD OF UPDATE ON traffic_messages BEGIN UPDATE traffic_messages_zstd SET id=NEW.id,flow_id=NEW.flow_id,service_id=NEW.service_id,occurred_ms=NEW.occurred_ms,data=hydra_zstd(NEW.data) WHERE seq=OLD.seq; END;

DROP VIEW traffic_events;
CREATE TABLE traffic_events_zstd_new(seq INTEGER PRIMARY KEY AUTOINCREMENT,event_id TEXT UNIQUE NOT NULL,flow_id TEXT NOT NULL,kind TEXT NOT NULL,service_id TEXT NOT NULL,data BLOB NOT NULL CHECK(length(data)<=524800));
INSERT INTO traffic_events_zstd_new(seq,event_id,flow_id,kind,service_id,data) SELECT seq,event_id,flow_id,kind,service_id,data FROM traffic_events_zstd;
DROP TABLE traffic_events_zstd;
ALTER TABLE traffic_events_zstd_new RENAME TO traffic_events_zstd;
CREATE VIEW traffic_events AS SELECT seq,event_id,flow_id,kind,service_id,hydra_text(data) AS data FROM traffic_events_zstd;
CREATE TRIGGER traffic_events_insert INSTEAD OF INSERT ON traffic_events BEGIN INSERT OR IGNORE INTO traffic_events_zstd(seq,event_id,flow_id,kind,service_id,data) VALUES(NEW.seq,NEW.event_id,NEW.flow_id,NEW.kind,COALESCE(NEW.service_id,json_extract(NEW.data,'$.service_id'),''),hydra_zstd(NEW.data)); END;
CREATE TRIGGER traffic_events_delete INSTEAD OF DELETE ON traffic_events BEGIN DELETE FROM traffic_events_zstd WHERE seq=OLD.seq; END;
CREATE TRIGGER traffic_events_update INSTEAD OF UPDATE ON traffic_events BEGIN UPDATE traffic_events_zstd SET event_id=NEW.event_id,flow_id=NEW.flow_id,kind=NEW.kind,service_id=NEW.service_id,data=hydra_zstd(NEW.data) WHERE seq=OLD.seq; END;

-- Indexes (identical to 0025).
CREATE INDEX traffic_flow_service ON traffic_flows_zstd(service_id,seq);
CREATE INDEX traffic_flow_time ON traffic_flows_zstd(occurred_ms,seq);
CREATE INDEX traffic_flow_client ON traffic_flows_zstd(client_ip,seq);
CREATE INDEX traffic_flow_upstream ON traffic_flows_zstd(json_extract(hydra_text(data),'$.upstream.ip'),seq);
CREATE INDEX traffic_flow_transport ON traffic_flows_zstd(json_extract(hydra_text(data),'$.transport'),seq);
CREATE INDEX traffic_message_flow ON traffic_messages_zstd(flow_id,seq);
CREATE INDEX traffic_message_service ON traffic_messages_zstd(service_id,seq);
CREATE INDEX traffic_message_time ON traffic_messages_zstd(occurred_ms,seq);
CREATE INDEX traffic_message_direction ON traffic_messages_zstd(flow_id,json_extract(hydra_text(data),'$.direction'),seq);
CREATE INDEX traffic_rule_lookup ON traffic_events_zstd(flow_id,kind,json_extract(hydra_text(data),'$.rule_id'));
CREATE INDEX traffic_event_service ON traffic_events_zstd(service_id,seq);
CREATE INDEX traffic_event_flow ON traffic_events_zstd(flow_id,seq);

-- Budget and favorites triggers (identical to 0025).
CREATE TRIGGER traffic_flows_zstd_budget_insert AFTER INSERT ON traffic_flows_zstd BEGIN UPDATE traffic_budget SET bytes=bytes+length(NEW.data) WHERE id=1;INSERT INTO traffic_service_budget VALUES(NEW.service_id,length(NEW.data)) ON CONFLICT(service_id) DO UPDATE SET bytes=bytes+excluded.bytes; END;
CREATE TRIGGER traffic_flows_zstd_favorites_insert AFTER INSERT ON traffic_flows_zstd BEGIN UPDATE traffic_favorites SET bytes=bytes+length(CAST(hydra_text(NEW.data) AS BLOB)) WHERE flow_id=NEW.id; END;
CREATE TRIGGER traffic_flows_zstd_budget_delete AFTER DELETE ON traffic_flows_zstd BEGIN UPDATE traffic_budget SET bytes=bytes-length(OLD.data) WHERE id=1;UPDATE traffic_service_budget SET bytes=bytes-length(OLD.data) WHERE service_id=OLD.service_id; END;
CREATE TRIGGER traffic_flows_zstd_favorites_delete AFTER DELETE ON traffic_flows_zstd BEGIN UPDATE traffic_favorites SET bytes=bytes-length(CAST(hydra_text(OLD.data) AS BLOB)) WHERE flow_id=OLD.id; END;
CREATE TRIGGER traffic_flows_zstd_budget_update AFTER UPDATE ON traffic_flows_zstd BEGIN UPDATE traffic_budget SET bytes=bytes-length(OLD.data) WHERE id=1;UPDATE traffic_service_budget SET bytes=bytes-length(OLD.data) WHERE service_id=OLD.service_id;UPDATE traffic_budget SET bytes=bytes+length(NEW.data) WHERE id=1;INSERT INTO traffic_service_budget VALUES(NEW.service_id,length(NEW.data)) ON CONFLICT(service_id) DO UPDATE SET bytes=bytes+excluded.bytes; END;
CREATE TRIGGER traffic_flows_zstd_favorites_update AFTER UPDATE ON traffic_flows_zstd BEGIN UPDATE traffic_favorites SET bytes=bytes-length(CAST(hydra_text(OLD.data) AS BLOB)) WHERE flow_id=OLD.id;UPDATE traffic_favorites SET bytes=bytes+length(CAST(hydra_text(NEW.data) AS BLOB)) WHERE flow_id=NEW.id; END;
CREATE TRIGGER traffic_messages_zstd_budget_insert AFTER INSERT ON traffic_messages_zstd BEGIN UPDATE traffic_budget SET bytes=bytes+length(NEW.data) WHERE id=1;INSERT INTO traffic_service_budget VALUES(NEW.service_id,length(NEW.data)) ON CONFLICT(service_id) DO UPDATE SET bytes=bytes+excluded.bytes; END;
CREATE TRIGGER traffic_messages_zstd_favorites_insert AFTER INSERT ON traffic_messages_zstd BEGIN UPDATE traffic_favorites SET bytes=bytes+length(CAST(hydra_text(NEW.data) AS BLOB)),message_count=message_count+1 WHERE flow_id=NEW.flow_id; END;
CREATE TRIGGER traffic_messages_zstd_budget_delete AFTER DELETE ON traffic_messages_zstd BEGIN UPDATE traffic_budget SET bytes=bytes-length(OLD.data) WHERE id=1;UPDATE traffic_service_budget SET bytes=bytes-length(OLD.data) WHERE service_id=OLD.service_id; END;
CREATE TRIGGER traffic_messages_zstd_favorites_delete AFTER DELETE ON traffic_messages_zstd BEGIN UPDATE traffic_favorites SET bytes=bytes-length(CAST(hydra_text(OLD.data) AS BLOB)),message_count=message_count-1 WHERE flow_id=OLD.flow_id; END;
CREATE TRIGGER traffic_messages_zstd_budget_update AFTER UPDATE ON traffic_messages_zstd BEGIN UPDATE traffic_budget SET bytes=bytes-length(OLD.data) WHERE id=1;UPDATE traffic_service_budget SET bytes=bytes-length(OLD.data) WHERE service_id=OLD.service_id;UPDATE traffic_budget SET bytes=bytes+length(NEW.data) WHERE id=1;INSERT INTO traffic_service_budget VALUES(NEW.service_id,length(NEW.data)) ON CONFLICT(service_id) DO UPDATE SET bytes=bytes+excluded.bytes; END;
CREATE TRIGGER traffic_messages_zstd_favorites_update AFTER UPDATE ON traffic_messages_zstd BEGIN UPDATE traffic_favorites SET bytes=bytes-length(CAST(hydra_text(OLD.data) AS BLOB)) WHERE flow_id=OLD.flow_id;UPDATE traffic_favorites SET bytes=bytes+length(CAST(hydra_text(NEW.data) AS BLOB)) WHERE flow_id=NEW.flow_id; END;
CREATE TRIGGER traffic_events_zstd_budget_insert AFTER INSERT ON traffic_events_zstd BEGIN UPDATE traffic_budget SET bytes=bytes+length(NEW.data) WHERE id=1;INSERT INTO traffic_service_budget VALUES(NEW.service_id,length(NEW.data)) ON CONFLICT(service_id) DO UPDATE SET bytes=bytes+excluded.bytes; END;
CREATE TRIGGER traffic_events_zstd_favorites_insert AFTER INSERT ON traffic_events_zstd BEGIN UPDATE traffic_favorites SET bytes=bytes+length(CAST(hydra_text(NEW.data) AS BLOB)) WHERE flow_id=NEW.flow_id; END;
CREATE TRIGGER traffic_events_zstd_budget_delete AFTER DELETE ON traffic_events_zstd BEGIN UPDATE traffic_budget SET bytes=bytes-length(OLD.data) WHERE id=1;UPDATE traffic_service_budget SET bytes=bytes-length(OLD.data) WHERE service_id=OLD.service_id; END;
CREATE TRIGGER traffic_events_zstd_favorites_delete AFTER DELETE ON traffic_events_zstd BEGIN UPDATE traffic_favorites SET bytes=bytes-length(CAST(hydra_text(OLD.data) AS BLOB)) WHERE flow_id=OLD.flow_id; END;
CREATE TRIGGER traffic_events_zstd_budget_update AFTER UPDATE ON traffic_events_zstd BEGIN UPDATE traffic_budget SET bytes=bytes-length(OLD.data) WHERE id=1;UPDATE traffic_service_budget SET bytes=bytes-length(OLD.data) WHERE service_id=OLD.service_id;UPDATE traffic_budget SET bytes=bytes+length(NEW.data) WHERE id=1;INSERT INTO traffic_service_budget VALUES(NEW.service_id,length(NEW.data)) ON CONFLICT(service_id) DO UPDATE SET bytes=bytes+excluded.bytes; END;
CREATE TRIGGER traffic_events_zstd_favorites_update AFTER UPDATE ON traffic_events_zstd BEGIN UPDATE traffic_favorites SET bytes=bytes-length(CAST(hydra_text(OLD.data) AS BLOB)) WHERE flow_id=OLD.flow_id;UPDATE traffic_favorites SET bytes=bytes+length(CAST(hydra_text(NEW.data) AS BLOB)) WHERE flow_id=NEW.flow_id; END;
CREATE TRIGGER favorites_initialize AFTER INSERT ON traffic_favorites BEGIN UPDATE traffic_favorites SET has_flag=EXISTS(SELECT 1 FROM flag_events WHERE flow_id=NEW.flow_id),bytes=COALESCE((SELECT sum(length(CAST(data AS BLOB))) FROM traffic_events WHERE flow_id=NEW.flow_id),0)+COALESCE((SELECT sum(length(CAST(data AS BLOB))) FROM traffic_messages WHERE flow_id=NEW.flow_id),0)+COALESCE((SELECT length(CAST(data AS BLOB)) FROM traffic_flows WHERE id=NEW.flow_id),0),message_count=(SELECT count(*) FROM traffic_messages WHERE flow_id=NEW.flow_id) WHERE flow_id=NEW.flow_id; END;
